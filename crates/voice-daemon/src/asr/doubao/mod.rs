//! Native Rust Doubao IME streaming ASR engine.
//!
//! Connects directly over `wss://` (via `rustls` + `ring`) using Protobuf frames
//! and system `libopus.so.0` (via `libloading`). Zero dependency on Python or
//! external `vinput` scripts/directories.

pub mod crypto;
pub mod identity;
pub mod opus;
pub mod proto;
pub mod protocol;
pub mod ws;

use self::identity::{default_identity_path, ensure_identity, DeviceIdentity};
use self::opus::{is_opus_available, OpusEncoder, OPUS_FRAME_SAMPLES};
use self::proto::WsResponse;
use self::protocol::{
    encode_audio_frame, encode_control, encode_start_session, encode_start_task, ws_headers,
    ws_url, TranscriptAccumulator, DEFAULT_OPUS_BITRATE, DEFAULT_WS_ENDPOINT,
};
use self::ws::{WsClient, WsMessage};
use crate::asr::{
    AsrEngine, AsrError, EngineCapabilities, FinalResult, PartialUpdate, SessionOptions,
    SessionStartInfo, DEFAULT_SAMPLE_RATE,
};
use crate::protocol::FinalMetrics;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TEARDOWN_JOIN_BUDGET: Duration = Duration::from_millis(250);

/// Configuration for the built-in [`DoubaoEngine`].
#[derive(Debug, Clone)]
pub struct DoubaoConfig {
    /// WebSocket endpoint URL (`wss://...`).
    pub endpoint: String,
    /// Path where the runtime device identity JSON is cached (`0600`).
    pub identity_path: PathBuf,
    /// Optional explicit path to `libopus.so.0`.
    pub libopus_path: Option<String>,
    /// Opus encoder bitrate in bps (default: 32 kbps).
    pub opus_bitrate: i32,
    /// Maximum wait for TLS + WebSocket handshake.
    pub connect_timeout: Duration,
    /// Maximum wait for `SessionFinished` after sending `FinishSession`.
    pub finish_timeout: Duration,
}

impl Default for DoubaoConfig {
    fn default() -> Self {
        let endpoint = std::env::var("LYNX_VOICE_DOUBAO_ENDPOINT")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_WS_ENDPOINT.to_owned());
        let libopus_path = std::env::var("LYNX_VOICE_LIBOPUS_PATH")
            .ok()
            .filter(|v| !v.trim().is_empty());
        Self {
            endpoint,
            identity_path: default_identity_path(),
            libopus_path,
            opus_bitrate: DEFAULT_OPUS_BITRATE,
            connect_timeout: Duration::from_millis(4_000),
            finish_timeout: Duration::from_millis(6_000),
        }
    }
}

enum SessionCmd {
    Audio(Vec<i16>),
    Finish,
    Cancel,
}

enum SessionEvent {
    IdentityReady(DeviceIdentity),
    Partial(String),
    Final { text: String, end_to_final_ms: f64 },
    Error(AsrError),
}

struct DoneGuard(Arc<AtomicBool>);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct ActiveSession {
    cmd_tx: mpsc::Sender<SessionCmd>,
    ev_rx: mpsc::Receiver<SessionEvent>,
    worker: Option<JoinHandle<()>>,
    done: Arc<AtomicBool>,
    started_at: Instant,
    cold_start_ms: f64,
    allow_twopass: bool,
    audio_samples: usize,
    sample_rate: u32,
    first_partial_ms: Option<f64>,
    last_partial: String,
    final_text: Option<String>,
    fatal_error: Option<AsrError>,
}

fn join_bounded(handle: Option<JoinHandle<()>>, done: &AtomicBool, budget: Duration) {
    let Some(handle) = handle else {
        return;
    };
    let deadline = Instant::now() + budget;
    while !done.load(Ordering::Acquire) {
        if Instant::now() >= deadline {
            // Worker is still blocked in OS DNS/TLS/HTTP I/O; let it exit on its own timeout
            // instead of wedging the daemon's single session worker thread.
            drop(handle);
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = handle.join();
}

impl ActiveSession {
    fn teardown(&mut self) {
        let _ = self.cmd_tx.send(SessionCmd::Cancel);
        join_bounded(self.worker.take(), &self.done, TEARDOWN_JOIN_BUDGET);
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        self.teardown();
    }
}

/// Built-in streaming Doubao IME engine.
///
/// `start_session()` spawns a dedicated session thread and returns immediately
/// (`<1ms`) so the UI pill pops up without waiting on DNS/TLS handshakes.
pub struct DoubaoEngine {
    cfg: DoubaoConfig,
    cached_identity: Option<DeviceIdentity>,
    active: Option<ActiveSession>,
}

impl DoubaoEngine {
    pub fn new(cfg: DoubaoConfig) -> Self {
        Self {
            cfg,
            cached_identity: None,
            active: None,
        }
    }

    pub fn config(&self) -> &DoubaoConfig {
        &self.cfg
    }

    fn drain_events(&mut self) -> Vec<PartialUpdate> {
        let mut updates = Vec::new();
        let Some(session) = self.active.as_mut() else {
            return updates;
        };
        while let Ok(ev) = session.ev_rx.try_recv() {
            match ev {
                SessionEvent::IdentityReady(id) => {
                    if id.is_registered() {
                        self.cached_identity = Some(id);
                    }
                }
                SessionEvent::Partial(text) => {
                    if !text.is_empty() && text != session.last_partial {
                        if session.first_partial_ms.is_none() {
                            session.first_partial_ms =
                                Some(session.started_at.elapsed().as_secs_f64() * 1000.0);
                        }
                        session.last_partial = text.clone();
                        updates.push(PartialUpdate { pass: 1, text });
                    }
                }
                SessionEvent::Final { text, .. } => {
                    if !text.is_empty() {
                        session.final_text = Some(text);
                    }
                }
                SessionEvent::Error(err) => {
                    session.fatal_error = Some(err);
                }
            }
        }
        updates
    }
}

impl AsrEngine for DoubaoEngine {
    fn name(&self) -> &'static str {
        "doubao"
    }

    fn display_name(&self) -> &'static str {
        "豆包"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["cloud", "doubaoime"]
    }

    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            streaming_partials: true,
            twopass: true,
            hotwords: false,
            offline: false,
        }
    }

    fn is_available(&self) -> bool {
        is_opus_available(self.cfg.libopus_path.as_deref())
    }

    fn is_resident(&self) -> bool {
        self.cached_identity.is_some()
    }

    fn warmup(&mut self) -> Result<Duration, AsrError> {
        let t0 = Instant::now();
        if !self.is_available() {
            return Err(AsrError::new(
                "opus_missing",
                "system libopus.so.0 not found",
            ));
        }
        let identity = ensure_identity(&self.cfg.identity_path)
            .map_err(|e| AsrError::new("identity_error", e))?;
        self.cached_identity = Some(identity);
        Ok(t0.elapsed())
    }

    fn start_session(
        &mut self,
        _session_id: &str,
        opts: &SessionOptions,
    ) -> Result<SessionStartInfo, AsrError> {
        if opts.sample_rate != DEFAULT_SAMPLE_RATE {
            return Err(AsrError::new(
                "unsupported_sample_rate",
                format!(
                    "doubao requires {DEFAULT_SAMPLE_RATE}Hz PCM, got {}Hz",
                    opts.sample_rate
                ),
            ));
        }
        if let Some(mut prev) = self.active.take() {
            prev.teardown();
        }
        let t0 = Instant::now();
        let cfg = self.cfg.clone();
        let cached = self.cached_identity.clone();
        let allow_twopass = opts.allow_twopass;
        let sample_rate = opts.sample_rate;
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let done_worker = Arc::clone(&done);

        let worker = std::thread::Builder::new()
            .name("doubao-session".to_owned())
            .spawn(move || {
                let _guard = DoneGuard(done_worker);
                run_session_worker(cfg, cached, allow_twopass, cmd_rx, ev_tx);
            })
            .map_err(|e| AsrError::new("cloud_thread_failed", e.to_string()))?;

        let cold_start_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let reused_resident = self.cached_identity.is_some();
        self.active = Some(ActiveSession {
            cmd_tx,
            ev_rx,
            worker: Some(worker),
            done,
            started_at: t0,
            cold_start_ms,
            allow_twopass,
            audio_samples: 0,
            sample_rate,
            first_partial_ms: None,
            last_partial: String::new(),
            final_text: None,
            fatal_error: None,
        });

        Ok(SessionStartInfo {
            engine: "doubao",
            cold_start_ms,
            reused_resident,
        })
    }

    fn push_pcm(&mut self, samples: &[i16]) -> Result<Vec<PartialUpdate>, AsrError> {
        let updates = self.drain_events();
        let Some(session) = self.active.as_mut() else {
            return Err(AsrError::new("no_session", "doubao session not started"));
        };
        if let Some(err) = session.fatal_error.take() {
            return Err(err);
        }
        if !samples.is_empty() {
            session.audio_samples += samples.len();
            if session.cmd_tx.send(SessionCmd::Audio(samples.to_vec())).is_err() {
                // Drain once more so a terminal worker error isn't masked by `cloud_closed`.
                let _ = self.drain_events();
                let session = self
                    .active
                    .as_mut()
                    .ok_or_else(|| AsrError::new("no_session", "doubao session not started"))?;
                if let Some(err) = session.fatal_error.take() {
                    return Err(err);
                }
                // The upstream closed the stream cleanly (for example after
                // reaching its per-session duration). Let the daemon finalize
                // the partial transcript instead of reporting a network error.
                return Err(AsrError::new(
                    "session_finished",
                    "doubao session closed upstream",
                ));
            }
        }
        Ok(updates)
    }

    fn finish(&mut self) -> Result<FinalResult, AsrError> {
        let mut session = self
            .active
            .take()
            .ok_or_else(|| AsrError::new("no_session", "doubao session not started"))?;
        let finish_started = Instant::now();
        let _ = session.cmd_tx.send(SessionCmd::Finish);

        let deadline = finish_started + self.cfg.finish_timeout;
        let mut final_text = session.final_text.take();
        let mut end_to_final_ms = None;
        let mut completed = final_text.is_some();

        while !completed && Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match session
                .ev_rx
                .recv_timeout(remaining.min(Duration::from_millis(25)))
            {
                Ok(SessionEvent::IdentityReady(id)) => {
                    if id.is_registered() {
                        self.cached_identity = Some(id);
                    }
                }
                Ok(SessionEvent::Partial(text)) => {
                    if !text.is_empty() && text != session.last_partial {
                        if session.first_partial_ms.is_none() {
                            session.first_partial_ms =
                                Some(session.started_at.elapsed().as_secs_f64() * 1000.0);
                        }
                        session.last_partial = text;
                    }
                }
                Ok(SessionEvent::Final {
                    text,
                    end_to_final_ms: elapsed,
                }) => {
                    final_text = Some(text);
                    end_to_final_ms = Some(elapsed);
                    completed = true;
                }
                Ok(SessionEvent::Error(err)) => {
                    join_bounded(session.worker.take(), &session.done, TEARDOWN_JOIN_BUDGET);
                    if session.last_partial.is_empty() {
                        return Err(err);
                    }
                    completed = true;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        if !completed {
            let _ = session.cmd_tx.send(SessionCmd::Cancel);
        }
        join_bounded(session.worker.take(), &session.done, TEARDOWN_JOIN_BUDGET);

        let received_final = final_text.is_some();
        let audio_dur_ms = (session.audio_samples as f64 * 1000.0) / session.sample_rate as f64;
        let elapsed_ms =
            end_to_final_ms.unwrap_or_else(|| finish_started.elapsed().as_secs_f64() * 1000.0);
        let text = final_text.unwrap_or_else(|| std::mem::take(&mut session.last_partial));
        let pass = if received_final && session.allow_twopass && !text.is_empty() {
            2
        } else {
            1
        };
        Ok(FinalResult {
            engine: "doubao",
            pass,
            text,
            metrics: FinalMetrics {
                cold_start_ms: session.cold_start_ms,
                ttfp_ms: session.first_partial_ms.unwrap_or(0.0),
                end_to_final_ms: elapsed_ms,
                audio_dur_ms,
                rtf: None,
            },
        })
    }

    fn cancel(&mut self) {
        if let Some(mut session) = self.active.take() {
            session.teardown();
        }
    }
}

fn check_cancelled(cmd_rx: &mpsc::Receiver<SessionCmd>, pending_cmds: &mut Vec<SessionCmd>) -> bool {
    loop {
        match cmd_rx.try_recv() {
            Ok(SessionCmd::Cancel) | Err(mpsc::TryRecvError::Disconnected) => return true,
            Ok(other) => pending_cmds.push(other),
            Err(mpsc::TryRecvError::Empty) => return false,
        }
    }
}

fn run_session_worker(
    cfg: DoubaoConfig,
    cached_identity: Option<DeviceIdentity>,
    allow_twopass: bool,
    cmd_rx: mpsc::Receiver<SessionCmd>,
    ev_tx: mpsc::Sender<SessionEvent>,
) {
    let mut pending_cmds = Vec::new();
    if check_cancelled(&cmd_rx, &mut pending_cmds) {
        return;
    }

    let identity = match cached_identity {
        Some(id) => id,
        None => match ensure_identity(&cfg.identity_path) {
            Ok(id) => {
                let _ = ev_tx.send(SessionEvent::IdentityReady(id.clone()));
                id
            }
            Err(err) => {
                let _ = ev_tx.send(SessionEvent::Error(AsrError::new("identity_error", err)));
                return;
            }
        },
    };

    if check_cancelled(&cmd_rx, &mut pending_cmds) {
        return;
    }

    let mut encoder = match OpusEncoder::new(cfg.opus_bitrate, cfg.libopus_path.as_deref()) {
        Ok(enc) => enc,
        Err(err) => {
            let _ = ev_tx.send(SessionEvent::Error(AsrError::new("opus_error", err)));
            return;
        }
    };

    let task_id = match crypto::random_uuid_v4() {
        Ok(id) => id,
        Err(err) => {
            let _ = ev_tx.send(SessionEvent::Error(AsrError::new("rng_error", err)));
            return;
        }
    };

    let url = ws_url(&cfg.endpoint, identity.device_id(), identity.install_id());
    let mut client = match WsClient::connect(&url, ws_headers(), cfg.connect_timeout) {
        Ok(c) => c,
        Err(err) => {
            let _ = ev_tx.send(SessionEvent::Error(AsrError::new(
                "cloud_connect_failed",
                err,
            )));
            return;
        }
    };

    if check_cancelled(&cmd_rx, &mut pending_cmds) {
        client.close();
        return;
    }

    if let Err(err) = client
        .send_binary(&encode_start_task(&task_id))
        .and_then(|_| {
            client.send_binary(&encode_start_session(
                &task_id,
                identity.device_id(),
                allow_twopass,
            ))
        })
    {
        let _ = ev_tx.send(SessionEvent::Error(AsrError::new("cloud_send_failed", err)));
        return;
    }

    let mut pcm_buf: Vec<i16> = Vec::with_capacity(OPUS_FRAME_SAMPLES * 4);
    let mut seq: u64 = 0;
    let mut total_samples: usize = 0;
    let mut acc = TranscriptAccumulator::default();
    let mut finishing_at: Option<Instant> = None;

    let flush_frames = |pcm_buf: &mut Vec<i16>,
                        pad_tail: bool,
                        seq: &mut u64,
                        encoder: &mut OpusEncoder,
                        client: &mut WsClient|
     -> Result<(), String> {
        if pad_tail && !pcm_buf.is_empty() {
            let rem = pcm_buf.len() % OPUS_FRAME_SAMPLES;
            if rem != 0 {
                pcm_buf.resize(pcm_buf.len() + (OPUS_FRAME_SAMPLES - rem), 0);
            }
        }
        while pcm_buf.len() >= OPUS_FRAME_SAMPLES {
            let frame: Vec<i16> = pcm_buf.drain(..OPUS_FRAME_SAMPLES).collect();
            let opus = encoder.encode_frame(&frame)?;
            *seq += 1;
            client.send_binary(&encode_audio_frame(&task_id, *seq, &opus))?;
        }
        Ok(())
    };

    let mut pending_iter = pending_cmds.into_iter();
    loop {
        // 1. Drain buffered early commands and live commands promptly.
        loop {
            let next_cmd = match pending_iter.next() {
                Some(cmd) => Ok(cmd),
                None => cmd_rx.try_recv(),
            };
            match next_cmd {
                Ok(SessionCmd::Audio(samples)) => {
                    if finishing_at.is_some() {
                        continue;
                    }
                    total_samples += samples.len();
                    pcm_buf.extend_from_slice(&samples);
                    if let Err(err) =
                        flush_frames(&mut pcm_buf, false, &mut seq, &mut encoder, &mut client)
                    {
                        let _ = ev_tx.send(SessionEvent::Error(AsrError::new(
                            "cloud_stream_failed",
                            err,
                        )));
                        return;
                    }
                }
                Ok(SessionCmd::Finish) => {
                    if finishing_at.is_none() {
                        // Append 200ms quiet tail padding for real utterances (>=100ms)
                        // so the streaming decoder flushes the final phoneme cleanly.
                        if total_samples >= 1_600 {
                            pcm_buf.resize(pcm_buf.len() + 3_200, 0);
                        }
                        if let Err(err) =
                            flush_frames(&mut pcm_buf, true, &mut seq, &mut encoder, &mut client)
                                .and_then(|_| {
                                    client.send_binary(&encode_control(&task_id, "FinishSession"))
                                })
                        {
                            let _ = ev_tx.send(SessionEvent::Error(AsrError::new(
                                "cloud_finish_failed",
                                err,
                            )));
                            return;
                        }
                        finishing_at = Some(Instant::now());
                    }
                }
                Ok(SessionCmd::Cancel) | Err(mpsc::TryRecvError::Disconnected) => {
                    client.close();
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }

        if let Some(started) = finishing_at {
            if started.elapsed() >= cfg.finish_timeout {
                let _ = ev_tx.send(SessionEvent::Final {
                    text: acc.latest_text,
                    end_to_final_ms: started.elapsed().as_secs_f64() * 1000.0,
                });
                client.close();
                return;
            }
        }

        // 2. Poll upstream WebSocket frame (blocks at most ~15ms).
        let msg = match client.poll_message() {
            Ok(Some(m)) => m,
            Ok(None) => continue,
            Err(err) => {
                let _ = ev_tx.send(SessionEvent::Error(AsrError::new("cloud_read_failed", err)));
                return;
            }
        };

        let raw = match msg {
            WsMessage::Binary(b) => b,
            WsMessage::Text(t) => t.into_bytes(),
            WsMessage::Close => {
                let _ = ev_tx.send(SessionEvent::Final {
                    text: acc.latest_text,
                    end_to_final_ms: finishing_at
                        .map(|t| t.elapsed().as_secs_f64() * 1000.0)
                        .unwrap_or(0.0),
                });
                return;
            }
        };

        let Ok(resp) = WsResponse::decode(&raw) else {
            continue;
        };
        if !resp.task_id.is_empty() && resp.task_id != task_id {
            continue;
        }
        match resp.event.as_str() {
            "Ping" => {
                let _ = client.send_binary(&encode_control(&task_id, "Pong"));
            }
            "Pong" => {}
            "SessionFailed" | "TaskFailed" => {
                let _ = ev_tx.send(SessionEvent::Error(AsrError::new(
                    "cloud_upstream_error",
                    format!("{}: {} {}", resp.event, resp.status_code, resp.status_text),
                )));
                client.close();
                return;
            }
            _ => {
                if !resp.payload.is_empty() {
                    if let Some(updated) = acc.apply_payload(&resp.payload) {
                        let _ = ev_tx.send(SessionEvent::Partial(updated));
                    }
                }
                if matches!(resp.event.as_str(), "SessionFinished" | "TaskFinished") {
                    if resp.event != "TaskFinished" {
                        let _ = client.send_binary(&encode_control(&task_id, "FinishTask"));
                    }
                    let _ = ev_tx.send(SessionEvent::Final {
                        text: acc.latest_text,
                        end_to_final_ms: finishing_at
                            .map(|t| t.elapsed().as_secs_f64() * 1000.0)
                            .unwrap_or(0.0),
                    });
                    client.close();
                    return;
                }
            }
        }
    }
}
