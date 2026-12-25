//! Multi-client Unix domain socket daemon (`std::os::unix::net` + threads, zero async bloat).

use crate::asr::doubao::{DoubaoConfig, DoubaoEngine};
use crate::asr::mock::MockEngine;
use crate::asr::{EngineRegistry, SessionOptions};
use crate::audio::{
    is_energy_speech, rms_normalized, AudioSource, LiveAudioSource, WavData, WavSource,
    AUDIO_SAMPLE_RATE,
};
use crate::capture::{Capture, Control, Decision, SessionPolicy};
use crate::commit::CommitRouter;
use crate::protocol::{
    monotonic_ts_us, Command, CommitMode, Event, HistoryItem, SessionState, DEFAULT_ENGINE_ID,
};
use crate::ring_buffer::PreRollBuffer;
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const CTL_RUN: u8 = 0;
const CTL_STOP: u8 = 1;
const CTL_CANCEL: u8 = 2;

/// Global shutdown flag toggled by `SIGINT`/`SIGTERM` or IPC `shutdown`.
static SIGNAL_SHUTDOWN: AtomicBool = AtomicBool::new(false);

/// Set when a macOS permission grant requires re-exec to refresh TCC state.
#[cfg(target_os = "macos")]
static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_termination_signal(_sig: std::ffi::c_int) {
    SIGNAL_SHUTDOWN.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
fn install_signal_handlers() {
    const SIGINT: std::ffi::c_int = 2;
    const SIGTERM: std::ffi::c_int = 15;
    extern "C" {
        fn signal(
            sig: std::ffi::c_int,
            handler: extern "C" fn(std::ffi::c_int),
        ) -> usize;
    }
    unsafe {
        signal(SIGINT, handle_termination_signal);
        signal(SIGTERM, handle_termination_signal);
    }
}

/// Runtime configuration for [`Daemon`].
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub socket_path: PathBuf,
    pub default_engine: String,
    pub commit_mode: CommitMode,
    pub doubao: DoubaoConfig,
    pub warmup_on_start: bool,
    pub preroll_on_start_ms: u32,
    pub hotkey_enabled: bool,
}

/// Optional callbacks used when the daemon runs inside the unified application.
#[derive(Clone, Default)]
pub struct DaemonHooks {
    pub on_settings: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            socket_path: default_socket_path(),
            default_engine: DEFAULT_ENGINE_ID.to_owned(),
            commit_mode: CommitMode::DryRun,
            doubao: DoubaoConfig::default(),
            warmup_on_start: true,
            preroll_on_start_ms: 300,
            hotkey_enabled: cfg!(target_os = "macos"),
        }
    }
}

/// Compute the default Unix domain socket path (`$XDG_RUNTIME_DIR/lynx-voice.sock`).
pub fn default_socket_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("lynx-voice.sock");
        }
    }
    PathBuf::from("/tmp/lynx-voice.sock")
}

const MAX_HISTORY_ITEMS: usize = 20;

struct SharedState {
    started_at: Instant,
    state: SessionState,
    active_session_id: Option<String>,
    active_ctl: Option<(String, Arc<AtomicU8>)>,
    default_engine: String,
    available_engines: Vec<String>,
    commit_mode: CommitMode,
    sessions_completed: u64,
    history: VecDeque<HistoryItem>,
}

impl SharedState {
    fn status_event(&self) -> Event {
        Event::Status {
            state: self.state,
            active_session_id: self.active_session_id.clone(),
            engine: self.default_engine.clone(),
            available_engines: self.available_engines.clone(),
            commit_mode: self.commit_mode,
            uptime_ms: self.started_at.elapsed().as_millis() as u64,
            sessions_completed: self.sessions_completed,
            ts_us: monotonic_ts_us(),
        }
    }

    fn record_history(&mut self, session_id: String, engine: &str, text: String) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        self.history.push_front(HistoryItem {
            session_id,
            text: trimmed.to_owned(),
            engine: engine.to_owned(),
            ts_us: monotonic_ts_us(),
        });
        while self.history.len() > MAX_HISTORY_ITEMS {
            self.history.pop_back();
        }
    }

    fn history_event(&self) -> Event {
        Event::History {
            items: self.history.iter().cloned().collect(),
            ts_us: monotonic_ts_us(),
        }
    }
}

fn try_begin_session(
    shared: &Mutex<SharedState>,
    kind: &str,
    session_id: Option<String>,
    next_session_seq: &AtomicU64,
) -> Option<(String, Arc<AtomicU8>)> {
    let mut s = shared.lock().ok()?;
    if let Some((active_id, _)) = &s.active_ctl {
        eprintln!("[daemon] ignoring {kind} while session {active_id} is active");
        return None;
    }
    if matches!(s.state, SessionState::Recording | SessionState::Correcting) {
        let active_id = s.active_session_id.as_deref().unwrap_or("unknown");
        eprintln!("[daemon] ignoring {kind} while session {active_id} is active");
        return None;
    }
    let sid = session_id.unwrap_or_else(|| {
        let n = next_session_seq.fetch_add(1, Ordering::Relaxed);
        format!("s{n}")
    });
    let ctl = Arc::new(AtomicU8::new(CTL_RUN));
    s.active_ctl = Some((sid.clone(), Arc::clone(&ctl)));
    s.active_session_id = Some(sid.clone());
    Some((sid, ctl))
}

fn signal_active_ctl(
    shared: &Mutex<SharedState>,
    target_session_id: Option<&str>,
    signal: u8,
) -> bool {
    let Ok(s) = shared.lock() else {
        return false;
    };
    let Some((active_id, ctl)) = &s.active_ctl else {
        return false;
    };
    if let Some(target) = target_session_id {
        if active_id != target {
            return false;
        }
    }
    ctl.fetch_max(signal, Ordering::Release);
    true
}

fn clear_active_ctl(shared: &Mutex<SharedState>, session_id: &str) {
    if let Ok(mut s) = shared.lock() {
        if s.active_ctl
            .as_ref()
            .is_some_and(|(active_id, _)| active_id == session_id)
        {
            s.active_ctl = None;
        }
        if s.active_session_id.as_deref() == Some(session_id) {
            s.active_session_id = None;
        }
    }
}

#[derive(Clone)]
struct ClientSink {
    id: u64,
    tx: mpsc::SyncSender<String>,
}

impl ClientSink {
    fn spawn(id: u64, mut stream: UnixStream) -> Self {
        // Bounded queue per client so a slow/stalled watcher can NEVER block
        // the live audio capture / ASR worker thread or other clients.
        let (tx, rx) = mpsc::sync_channel::<String>(4096);
        thread::Builder::new()
            .name(format!("voice-writer-{id}"))
            .spawn(move || {
                while let Ok(line) = rx.recv() {
                    if stream.write_all(line.as_bytes()).is_err() || stream.flush().is_err() {
                        break;
                    }
                }
            })
            .ok();
        Self { id, tx }
    }

    /// Non-blocking send for broadcast events.
    ///
    /// Returns `false` only if the client disconnected. For `Full` queues on
    /// high-rate telemetry (e.g. `audio_level`), drops the event rather than
    /// stalling the ASR worker.
    fn try_send_event(&self, line: &str, droppable: bool) -> bool {
        match self.tx.try_send(line.to_string()) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_)) if droppable => true,
            Err(mpsc::TrySendError::Full(_)) => {
                // Client is severely backed up even for lifecycle events; keep worker unblocked.
                false
            }
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        }
    }

    fn send_direct(&self, line: &str) -> bool {
        self.tx.send(line.to_string()).is_ok()
    }
}

#[derive(Clone, Default)]
struct Broadcaster {
    clients: Arc<Mutex<Vec<ClientSink>>>,
}

impl Broadcaster {
    fn add(&self, sink: ClientSink) {
        if let Ok(mut guard) = self.clients.lock() {
            guard.push(sink);
        }
    }

    fn remove(&self, id: u64) {
        if let Ok(mut guard) = self.clients.lock() {
            guard.retain(|c| c.id != id);
        }
    }

    fn broadcast(&self, event: &Event) {
        let line = event.to_ndjson_line();
        let droppable = matches!(event, Event::AudioLevel { .. });
        if let Ok(mut guard) = self.clients.lock() {
            guard.retain(|c| c.try_send_event(&line, droppable));
        }
    }
}

enum WorkerJob {
    StartLive {
        session_id: String,
        ctl: Arc<AtomicU8>,
        engine: String,
        allow_twopass: bool,
    },
    Replay {
        session_id: String,
        ctl: Arc<AtomicU8>,
        wav: String,
        pace: f64,
        chunk_ms: u32,
        lead_silence_ms: u32,
        trail_silence_ms: u32,
        engine: String,
        allow_twopass: bool,
        mock_text: Option<String>,
    },
    Shutdown,
}

fn build_default_registry(cfg: &DaemonConfig) -> EngineRegistry {
    let mut registry = EngineRegistry::new();
    registry.register(Box::new(DoubaoEngine::new(cfg.doubao.clone())));
    registry.register(Box::new(MockEngine::new()));
    registry
}

struct DaemonWorker {
    cfg: DaemonConfig,
    shared: Arc<Mutex<SharedState>>,
    broadcaster: Broadcaster,
    registry: EngineRegistry,
    preroll: PreRollBuffer,
    commit: CommitRouter,
}

impl DaemonWorker {
    fn new(
        cfg: DaemonConfig,
        shared: Arc<Mutex<SharedState>>,
        broadcaster: Broadcaster,
    ) -> Self {
        let registry = build_default_registry(&cfg);
        if let Ok(mut s) = shared.lock() {
            s.available_engines = registry.ids();
            if let Some(canonical) = registry.resolve_name(&cfg.default_engine) {
                s.default_engine = canonical.to_owned();
            }
        }
        let commit = CommitRouter::new(cfg.commit_mode);
        Self {
            cfg,
            shared,
            broadcaster,
            registry,
            preroll: PreRollBuffer::new_2s(),
            commit,
        }
    }

    fn set_state(&self, state: SessionState, session_id: Option<String>) {
        if let Ok(mut s) = self.shared.lock() {
            s.state = state;
            s.active_session_id = match state {
                SessionState::Idle | SessionState::Done | SessionState::Error => None,
                SessionState::Recording | SessionState::Correcting => session_id.clone(),
            };
        }
        self.broadcaster.broadcast(&Event::state(state, session_id));
    }

    fn bump_completed(&self) {
        if let Ok(mut s) = self.shared.lock() {
            s.sessions_completed = s.sessions_completed.saturating_add(1);
        }
    }

    fn warmup_if_configured(&mut self) {
        if !self.cfg.warmup_on_start {
            return;
        }
        let target = self.cfg.default_engine.clone();
        let Some(engine) = self.registry.get_mut(&target) else {
            eprintln!(
                "[daemon] unknown default engine '{target}' (available: {})",
                self.registry.ids().join(", ")
            );
            return;
        };
        let eng_name = engine.name();
        match engine.warmup() {
            Ok(elapsed) => {
                eprintln!(
                    "[daemon] warmed engine={eng_name} in {:.1}ms",
                    elapsed.as_secs_f64() * 1000.0
                );
            }
            Err(err) => {
                eprintln!("[daemon] engine={eng_name} warmup failed: {err}");
                self.broadcaster.broadcast(&Event::error(
                    None,
                    err.code,
                    Some(err.message),
                    None,
                ));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_session_with_source<S: AudioSource>(
        &mut self,
        session_id: String,
        ctl: Arc<AtomicU8>,
        requested_engine: &str,
        opts: SessionOptions,
        chunk_ms: u32,
        policy: SessionPolicy,
        mut source: S,
    ) {
        // NEVER overwrite ctl back to CTL_RUN; honor early Stop/Cancel immediately.
        let initial_ctl = ctl.load(Ordering::Acquire);
        if initial_ctl != CTL_RUN {
            let reason = if initial_ctl == CTL_CANCEL {
                "user_cancel_before_start"
            } else if policy.min_utterance_samples > 0 {
                "too_short"
            } else {
                "early_stop"
            };
            eprintln!("[session:{session_id}] cancel reason={reason} dur_ms=0");
            self.preroll.clear();
            clear_active_ctl(&self.shared, &session_id);
            self.set_state(SessionState::Idle, None);
            return;
        }

        let Some(mut engine) = self.registry.take(requested_engine) else {
            let available = self.registry.ids().join(", ");
            self.broadcaster.broadcast(&Event::error(
                Some(session_id.clone()),
                "unknown_engine",
                Some(format!(
                    "unknown engine '{requested_engine}' (available: {available})"
                )),
                None,
            ));
            self.set_state(SessionState::Error, Some(session_id.clone()));
            clear_active_ctl(&self.shared, &session_id);
            self.set_state(SessionState::Idle, None);
            return;
        };

        let start_info = match engine.start_session(&session_id, &opts) {
            Ok(info) => info,
            Err(err) => {
                self.registry.put(engine);
                self.broadcaster.broadcast(&Event::error(
                    Some(session_id.clone()),
                    err.code,
                    Some(err.message),
                    None,
                ));
                self.set_state(SessionState::Error, Some(session_id.clone()));
                clear_active_ctl(&self.shared, &session_id);
                self.set_state(SessionState::Idle, None);
                return;
            }
        };
        let eng_name = engine.name();
        eprintln!(
            "[session:{session_id}] start engine={} cold_start={:.2}ms resident={}",
            start_info.engine, start_info.cold_start_ms, start_info.reused_resident
        );

        self.set_state(SessionState::Recording, Some(session_id.clone()));

        let sample_rate = source.sample_rate().max(1);
        let chunk_samples =
            ((sample_rate as usize * chunk_ms.max(10) as usize) / 1000).max(160);
        let mut chunk_buf = vec![0i16; chunk_samples];

        // Extract any recent pre-roll samples if already armed.
        if self.cfg.preroll_on_start_ms > 0 && !self.preroll.is_empty() {
            let max_pre = (AUDIO_SAMPLE_RATE as usize * self.cfg.preroll_on_start_ms as usize)
                / 1000;
            let mut pre = Vec::new();
            let n = self.preroll.extract_last(&mut pre, max_pre);
            if n > 0 {
                if let Ok(updates) = engine.push_pcm(&pre) {
                    for u in updates {
                        self.broadcaster.broadcast(&Event::partial(
                            session_id.clone(),
                            eng_name,
                            u.pass,
                            u.text,
                        ));
                    }
                }
            }
        }
        self.preroll.clear();

        let session_started = Instant::now();
        let mut capture = Capture::new(policy, sample_rate);
        let mut cancel_reason: Option<&'static str> = None;
        let mut stop_reason = "eof";

        loop {
            let control = match ctl.load(Ordering::Acquire) {
                CTL_CANCEL => Control::Cancel,
                CTL_STOP => Control::Stop,
                _ => Control::Continue,
            };
            match capture.poll(control, session_started.elapsed()) {
                Decision::Read => {}
                Decision::Cancelled | Decision::TooShort => {
                    cancel_reason = Some(if control == Control::Cancel {
                        "user_cancel"
                    } else {
                        "too_short"
                    });
                    break;
                }
                Decision::Stopped => {
                    stop_reason = "user_stop";
                    break;
                }
                Decision::Limit => {
                    stop_reason = "max_duration";
                    break;
                }
                Decision::NoAudio => {
                    self.broadcaster.broadcast(&Event::error(
                        Some(session_id.clone()),
                        "mic_silent_timeout",
                        Some(format!(
                            "no PCM audio received within {}ms",
                            policy.dead_mic_timeout.as_millis()
                        )),
                        None,
                    ));
                    cancel_reason = Some("mic_silent_timeout");
                    break;
                }
            }

            let n = match source.read_chunk(&mut chunk_buf) {
                Ok(0) => {
                    stop_reason = "eof";
                    break;
                }
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::TimedOut => {
                    continue;
                }
                Err(err) => {
                    self.broadcaster.broadcast(&Event::error(
                        Some(session_id.clone()),
                        "audio_read_error",
                        Some(err.to_string()),
                        None,
                    ));
                    cancel_reason = Some("audio_read_error");
                    break;
                }
            };

            capture.record(n);
            let slice = &chunk_buf[..n];
            self.preroll.push_slice(slice);

            let rms = rms_normalized(slice);
            let vad = is_energy_speech(rms);
            self.broadcaster
                .broadcast(&Event::audio_level(Some(session_id.clone()), rms, vad));

            match engine.push_pcm(slice) {
                Ok(updates) => {
                    for u in updates {
                        self.broadcaster.broadcast(&Event::partial(
                            session_id.clone(),
                            eng_name,
                            u.pass,
                            u.text,
                        ));
                    }
                }
                Err(err) => {
                    if err.code == "session_finished" {
                        stop_reason = "session_finished";
                        break;
                    }
                    self.broadcaster.broadcast(&Event::error(
                        Some(session_id.clone()),
                        err.code,
                        Some(err.message),
                        None,
                    ));
                    cancel_reason = Some("engine_push_failed");
                    break;
                }
            }
        }

        let dur_ms = capture.duration_ms();
        if let Some(reason) = cancel_reason {
            eprintln!("[session:{session_id}] cancel reason={reason} dur_ms={dur_ms:.0}");
            engine.cancel();
            self.registry.put(engine);
            self.preroll.clear();
            clear_active_ctl(&self.shared, &session_id);
            self.set_state(SessionState::Idle, None);
            return;
        }

        eprintln!("[session:{session_id}] stop reason={stop_reason} dur_ms={dur_ms:.0}");
        self.set_state(SessionState::Correcting, Some(session_id.clone()));

        let finish_res = engine.finish();
        self.registry.put(engine);
        match finish_res {
            Ok(fin) => {
                let commit_err = self.commit.commit(&session_id, &fin.text).err();
                self.bump_completed();
                if let Ok(mut s) = self.shared.lock() {
                    s.record_history(session_id.clone(), fin.engine, fin.text.clone());
                }
                self.broadcaster.broadcast(&Event::final_result(
                    session_id.clone(),
                    fin.engine,
                    fin.pass,
                    fin.text,
                    fin.metrics,
                ));
                if let Some(err) = commit_err {
                    // Surface input failures after the transcript is recorded so
                    // the pill can keep the error visible instead of flashing done.
                    self.broadcaster.broadcast(&Event::error(
                        Some(session_id.clone()),
                        "commit_failed",
                        Some(err.to_string()),
                        None,
                    ));
                    self.set_state(SessionState::Error, Some(session_id.clone()));
                } else {
                    self.set_state(SessionState::Done, Some(session_id.clone()));
                }
            }
            Err(err) => {
                self.broadcaster.broadcast(&Event::error(
                    Some(session_id.clone()),
                    err.code,
                    Some(err.message),
                    None,
                ));
                self.set_state(SessionState::Error, Some(session_id.clone()));
            }
        }

        // Clear session pre-roll and active token before emitting Idle.
        self.preroll.clear();
        clear_active_ctl(&self.shared, &session_id);
        self.set_state(SessionState::Idle, None);
    }

    fn run_loop(mut self, rx: mpsc::Receiver<WorkerJob>) {
        self.warmup_if_configured();

        while let Ok(job) = rx.recv() {
            match job {
                WorkerJob::StartLive {
                    session_id,
                    ctl,
                    engine,
                    allow_twopass,
                } => {
                    let ctl_state = ctl.load(Ordering::Acquire);
                    if ctl_state != CTL_RUN {
                        let reason = if ctl_state == CTL_CANCEL {
                            "user_cancel_before_start"
                        } else {
                            "too_short"
                        };
                        eprintln!("[session:{session_id}] cancel reason={reason} dur_ms=0");
                        clear_active_ctl(&self.shared, &session_id);
                        self.set_state(SessionState::Idle, None);
                        continue;
                    }

                    let source = match LiveAudioSource::start() {
                        Ok(src) => src,
                        Err(err) => {
                            let code = if err.kind() == io::ErrorKind::PermissionDenied {
                                "mic_permission_denied"
                            } else if cfg!(target_os = "macos") {
                                "mic_start_failed"
                            } else {
                                "pipewire_start_failed"
                            };
                            self.broadcaster.broadcast(&Event::error(
                                Some(session_id.clone()),
                                code,
                                Some(err.to_string()),
                                None,
                            ));
                            self.set_state(SessionState::Error, Some(session_id.clone()));
                            clear_active_ctl(&self.shared, &session_id);
                            self.set_state(SessionState::Idle, None);
                            continue;
                        }
                    };

                    let ctl_state = ctl.load(Ordering::Acquire);
                    if ctl_state != CTL_RUN {
                        drop(source);
                        let reason = if ctl_state == CTL_CANCEL {
                            "user_cancel_after_spawn"
                        } else {
                            "too_short"
                        };
                        eprintln!("[session:{session_id}] cancel reason={reason} dur_ms=0");
                        clear_active_ctl(&self.shared, &session_id);
                        self.set_state(SessionState::Idle, None);
                        continue;
                    }

                    let opts = SessionOptions {
                        allow_twopass,
                        sample_rate: AUDIO_SAMPLE_RATE,
                        language: None,
                        hotwords: Vec::new(),
                        mock_text: None,
                    };
                    self.run_session_with_source(
                        session_id,
                        ctl,
                        &engine,
                        opts,
                        20,
                        SessionPolicy::live(),
                        source,
                    );
                }
                WorkerJob::Replay {
                    session_id,
                    ctl,
                    wav,
                    pace,
                    chunk_ms,
                    lead_silence_ms,
                    trail_silence_ms,
                    engine,
                    allow_twopass,
                    mock_text,
                } => {
                    let wav_data = match WavData::load_pcm16_mono_16k(&wav) {
                        Ok(w) => w,
                        Err(err) => {
                            self.broadcaster.broadcast(&Event::error(
                                Some(session_id.clone()),
                                "wav_load_failed",
                                Some(format!("{wav}: {err}")),
                                None,
                            ));
                            self.set_state(SessionState::Error, Some(session_id.clone()));
                            clear_active_ctl(&self.shared, &session_id);
                            self.set_state(SessionState::Idle, None);
                            continue;
                        }
                    };
                    let source =
                        WavSource::new(&wav_data, pace, lead_silence_ms, trail_silence_ms);
                    let opts = SessionOptions {
                        allow_twopass,
                        sample_rate: wav_data.sample_rate,
                        language: None,
                        hotwords: Vec::new(),
                        mock_text,
                    };
                    self.run_session_with_source(
                        session_id,
                        ctl,
                        &engine,
                        opts,
                        chunk_ms,
                        SessionPolicy::replay(),
                        source,
                    );
                }
                WorkerJob::Shutdown => {
                    eprintln!("[daemon] worker shutting down");
                    break;
                }
            }
        }
    }
}

fn prepare_socket_path(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    if path.exists() {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_socket() {
            // Only remove stale sockets; refuse to stomp on a live listener.
            if UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("another voice-daemon is already listening on {}", path.display()),
                ));
            }
            std::fs::remove_file(path)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("refusing to overwrite non-socket path {}", path.display()),
            ));
        }
    }
    Ok(())
}

struct DaemonInstanceGuard {
    #[cfg(unix)]
    _listener: Option<UnixListener>,
    #[cfg(all(unix, not(target_os = "linux")))]
    lock_path: Option<PathBuf>,
}

#[cfg(all(unix, not(target_os = "linux")))]
impl Drop for DaemonInstanceGuard {
    fn drop(&mut self) {
        if let Some(path) = self.lock_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(unix)]
fn daemon_lock_id(socket_path: &Path) -> u64 {
    let normalized =
        std::fs::canonicalize(socket_path).unwrap_or_else(|_| socket_path.to_path_buf());
    // Deterministic 64-bit FNV-1a hash of the daemon socket path.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn try_acquire_daemon_lock(socket_path: &Path) -> Option<DaemonInstanceGuard> {
    #[cfg(target_os = "linux")]
    {
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::SocketAddr;

        let id = daemon_lock_id(socket_path);
        let name = format!("lynx-voice-daemon-{id:016x}");
        let Ok(addr) = SocketAddr::from_abstract_name(name.as_bytes()) else {
            return Some(DaemonInstanceGuard { _listener: None });
        };
        match UnixListener::bind_addr(&addr) {
            Ok(listener) => Some(DaemonInstanceGuard {
                _listener: Some(listener),
            }),
            Err(err) if err.kind() == io::ErrorKind::AddrInUse => None,
            Err(err) => {
                eprintln!("[daemon] single-instance lock error: {err}");
                Some(DaemonInstanceGuard { _listener: None })
            }
        }
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let id = daemon_lock_id(socket_path);
        let dir = socket_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("/tmp"));
        let lock_path = dir.join(format!("lynx-voice-daemon-{id:016x}.sock"));
        for attempt in 0..2 {
            match UnixListener::bind(&lock_path) {
                Ok(listener) => {
                    return Some(DaemonInstanceGuard {
                        _listener: Some(listener),
                        lock_path: Some(lock_path),
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::AddrInUse && attempt == 0 => {
                    match UnixStream::connect(&lock_path) {
                        Ok(_) => return None,
                        Err(conn_err)
                            if matches!(
                                conn_err.kind(),
                                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                            ) =>
                        {
                            let _ = std::fs::remove_file(&lock_path);
                        }
                        Err(_) => return None,
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::AddrInUse => return None,
                Err(err) => {
                    eprintln!("[daemon] single-instance lock error: {err}");
                    return Some(DaemonInstanceGuard {
                        _listener: None,
                        lock_path: None,
                    });
                }
            }
        }
        None
    }

    #[cfg(not(unix))]
    {
        let _ = socket_path;
        Some(DaemonInstanceGuard { _listener: None })
    }
}

#[cfg(target_os = "macos")]
fn spawn_macos_hotkey(
    shared: Arc<Mutex<SharedState>>,
    job_tx: mpsc::Sender<WorkerJob>,
    next_session_seq: Arc<AtomicU64>,
    default_engine: String,
) {
    use crate::macos::hotkey::{
        self, HotkeyFilter, HotkeyIntent, HotkeyState, MacKeyEvent, binding_for_name,
    };

    let (key_tx, key_rx) = mpsc::channel::<MacKeyEvent>();
    let filter = Arc::new(HotkeyFilter::default());
    filter.set(binding_for_name(
        &voice_config::load_settings().trigger_key,
    ));
    hotkey::spawn_listener(key_tx, Arc::clone(&filter));
    let _ = thread::Builder::new()
        .name("lynx-voice-hotkey".to_owned())
        .spawn(move || {
            let mut state = HotkeyState::default();
            let mut warned_key = String::new();
            while let Ok(event) = key_rx.recv() {
                if event.target_pid > 0 {
                    crate::macos::input::wake_app(event.target_pid);
                }
                let settings = voice_config::load_settings();
                filter.set(binding_for_name(&settings.trigger_key));
                if binding_for_name(&settings.trigger_key).is_none()
                    && warned_key != settings.trigger_key
                {
                    eprintln!(
                        "[hotkey] 当前快捷键“{}”在 macOS 上不受支持，请在设置中重新选择",
                        settings.trigger_key
                    );
                    warned_key = settings.trigger_key.clone();
                }
                let active = shared
                    .lock()
                    .map(|s| s.active_ctl.is_some())
                    .unwrap_or(false);
                let Some(intent) = state.on_event(
                    event,
                    &settings.trigger_key,
                    settings.trigger_mode,
                    active,
                ) else {
                    continue;
                };
                match intent {
                    HotkeyIntent::Start => {
                        if !crate::macos::input::focused_element_editable(event.target_pid) {
                            continue;
                        }
                        let Some((sid, ctl)) =
                            try_begin_session(&shared, "Hotkey", None, &next_session_seq)
                        else {
                            continue;
                        };
                        if job_tx
                            .send(WorkerJob::StartLive {
                                session_id: sid.clone(),
                                ctl,
                                engine: default_engine.clone(),
                                allow_twopass: true,
                            })
                            .is_err()
                        {
                            clear_active_ctl(&shared, &sid);
                        }
                    }
                    HotkeyIntent::Stop => {
                        signal_active_ctl(&shared, None, CTL_STOP);
                    }
                    HotkeyIntent::Cancel => {
                        signal_active_ctl(&shared, None, CTL_CANCEL);
                    }
                }
            }
        });
}

/// Run the Unix domain socket daemon until `shutdown` command or `SIGINT`/`SIGTERM`.
pub fn run_daemon(cfg: DaemonConfig) -> io::Result<()> {
    run_daemon_with_hooks(cfg, DaemonHooks::default())
}

pub fn run_daemon_with_hooks(cfg: DaemonConfig, hooks: DaemonHooks) -> io::Result<()> {
    let Some(_instance_guard) = try_acquire_daemon_lock(&cfg.socket_path) else {
        eprintln!(
            "[daemon] another instance already running for {}; exiting",
            cfg.socket_path.display()
        );
        return Ok(());
    };

    SIGNAL_SHUTDOWN.store(false, Ordering::SeqCst);
    #[cfg(unix)]
    install_signal_handlers();

    prepare_socket_path(&cfg.socket_path)?;
    let listener = UnixListener::bind(&cfg.socket_path)?;
    listener.set_nonblocking(true)?;

    eprintln!(
        "[daemon] listening on {} (engine={}, commit={})",
        cfg.socket_path.display(),
        cfg.default_engine,
        cfg.commit_mode,
    );

    let shared = Arc::new(Mutex::new(SharedState {
        started_at: Instant::now(),
        state: SessionState::Idle,
        active_session_id: None,
        active_ctl: None,
        default_engine: cfg.default_engine.clone(),
        available_engines: Vec::new(),
        commit_mode: cfg.commit_mode,
        sessions_completed: 0,
        history: VecDeque::new(),
    }));
    let broadcaster = Broadcaster::default();
    let shutdown = Arc::new(AtomicBool::new(false));
    let next_client_id = Arc::new(AtomicU64::new(1));
    let next_session_seq = Arc::new(AtomicU64::new(1));

    let (job_tx, job_rx) = mpsc::channel::<WorkerJob>();
    let worker = DaemonWorker::new(cfg.clone(), Arc::clone(&shared), broadcaster.clone());
    let worker_handle = thread::Builder::new()
        .name("voice-worker".into())
        .spawn(move || worker.run_loop(job_rx))?;

    #[cfg(target_os = "macos")]
    if cfg.hotkey_enabled {
        if !crate::macos::input::accessibility_trusted(false) {
            let _ = crate::macos::input::accessibility_trusted(true);
            eprintln!(
                "[hotkey] 尚未获得辅助功能权限，请在“系统设置 → 隐私与安全性 → 辅助功能”中允许 LynxVoice，授权后将自动生效"
            );
            let _ = thread::Builder::new()
                .name("lynx-voice-tcc-observer".into())
                .spawn(|| {
                    crate::macos::input::wait_for_accessibility_change();
                    eprintln!("[hotkey] 检测到辅助功能权限变更，正在重启以启用快捷键");
                    RESTART_REQUESTED.store(true, Ordering::SeqCst);
                });
        }
        let _ = thread::Builder::new()
            .name("lynx-voice-mic-permission".into())
            .spawn(|| {
                if crate::macos::audio::request_microphone_access() {
                    eprintln!("[audio] 麦克风权限已就绪");
                } else {
                    eprintln!(
                        "[audio] 未授予麦克风权限，请在“系统设置 → 隐私与安全性 → 麦克风”中允许"
                    );
                }
            });
        spawn_macos_hotkey(
            Arc::clone(&shared),
            job_tx.clone(),
            Arc::clone(&next_session_seq),
            cfg.default_engine.clone(),
        );
    }

    #[cfg(target_os = "macos")]
    let mut restart_requested = false;
    loop {
        if shutdown.load(Ordering::Acquire) || SIGNAL_SHUTDOWN.load(Ordering::Acquire) {
            break;
        }
        #[cfg(target_os = "macos")]
        if RESTART_REQUESTED.swap(false, Ordering::SeqCst) {
            restart_requested = true;
            break;
        }
        match listener.accept() {
            Ok((stream, _addr)) => {
                let _ = stream.set_nonblocking(false);
                let client_id = next_client_id.fetch_add(1, Ordering::Relaxed);
                let writer_stream = match stream.try_clone() {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                let sink = ClientSink::spawn(client_id, writer_stream);
                broadcaster.add(sink.clone());

                let reader = BufReader::new(stream);
                let job_tx = job_tx.clone();
                let shared = Arc::clone(&shared);
                let broadcaster = broadcaster.clone();
                let shutdown = Arc::clone(&shutdown);
                let next_session_seq = Arc::clone(&next_session_seq);
                let default_engine = cfg.default_engine.clone();
                let hooks = hooks.clone();

                thread::Builder::new()
                    .name(format!("voice-client-{client_id}"))
                    .spawn(move || {
                        handle_client(
                            reader,
                            sink,
                            job_tx,
                            shared,
                            broadcaster,
                            shutdown,
                            next_session_seq,
                            default_engine,
                            hooks,
                        );
                    })
                    .ok();
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                eprintln!("[daemon] accept error: {e}");
                thread::sleep(Duration::from_millis(20));
            }
        }
    }

    signal_active_ctl(&shared, None, CTL_CANCEL);
    let _ = job_tx.send(WorkerJob::Shutdown);
    let _ = worker_handle.join();
    let _ = std::fs::remove_file(&cfg.socket_path);
    #[cfg(target_os = "macos")]
    if restart_requested {
        use std::os::unix::process::CommandExt;
        let exe = std::env::current_exe()?;
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        drop(listener);
        drop(_instance_guard);
        let err = std::process::Command::new(exe).args(args).exec();
        eprintln!("[daemon] 重启失败: {err}");
        return Err(err);
    }
    eprintln!("[daemon] stopped cleanly");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_client(
    reader: BufReader<UnixStream>,
    sink: ClientSink,
    job_tx: mpsc::Sender<WorkerJob>,
    shared: Arc<Mutex<SharedState>>,
    broadcaster: Broadcaster,
    shutdown: Arc<AtomicBool>,
    next_session_seq: Arc<AtomicU64>,
    default_engine: String,
    hooks: DaemonHooks,
) {
    for line_res in reader.lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cmd = match Command::from_ndjson_line(trimmed) {
            Ok(c) => c,
            Err(err) => {
                let ev = Event::error(None, "invalid_command", Some(err.to_string()), None);
                sink.send_direct(&ev.to_ndjson_line());
                continue;
            }
        };

        match cmd {
            Command::Status => {
                let ev = shared.lock().map(|s| s.status_event()).unwrap_or_else(|_| {
                    Event::error(None, "state_poisoned", None, None)
                });
                sink.send_direct(&ev.to_ndjson_line());
            }
            Command::History => {
                let ev = shared.lock().map(|s| s.history_event()).unwrap_or_else(|_| {
                    Event::error(None, "state_poisoned", None, None)
                });
                sink.send_direct(&ev.to_ndjson_line());
            }
            Command::Settings => {
                let result = match &hooks.on_settings {
                    Some(open) => open(),
                    None => Err("设置窗口不可用".to_owned()),
                };
                let ev = match result {
                    Ok(()) => shared
                        .lock()
                        .map(|s| s.status_event())
                        .unwrap_or_else(|_| Event::error(None, "state_poisoned", None, None)),
                    Err(message) => {
                        Event::error(None, "settings_failed", Some(message), None)
                    }
                };
                sink.send_direct(&ev.to_ndjson_line());
            }
            Command::Start {
                session_id,
                mode: _,
                engine,
                allow_twopass,
            } => {
                let Some((sid, ctl)) =
                    try_begin_session(&shared, "Start", session_id, &next_session_seq)
                else {
                    continue;
                };
                if job_tx
                    .send(WorkerJob::StartLive {
                        session_id: sid.clone(),
                        ctl,
                        engine: engine.unwrap_or_else(|| default_engine.clone()),
                        allow_twopass,
                    })
                    .is_err()
                {
                    clear_active_ctl(&shared, &sid);
                }
            }
            Command::Replay {
                session_id,
                wav,
                pace,
                chunk_ms,
                lead_silence_ms,
                trail_silence_ms,
                engine,
                allow_twopass,
                mock_text,
            } => {
                let Some((sid, ctl)) =
                    try_begin_session(&shared, "Replay", session_id, &next_session_seq)
                else {
                    continue;
                };
                if job_tx
                    .send(WorkerJob::Replay {
                        session_id: sid.clone(),
                        ctl,
                        wav,
                        pace,
                        chunk_ms,
                        lead_silence_ms,
                        trail_silence_ms,
                        engine: engine.unwrap_or_else(|| default_engine.clone()),
                        allow_twopass,
                        mock_text,
                    })
                    .is_err()
                {
                    clear_active_ctl(&shared, &sid);
                }
            }
            Command::Stop { session_id } => {
                signal_active_ctl(&shared, session_id.as_deref(), CTL_STOP);
            }
            Command::Cancel { session_id } => {
                signal_active_ctl(&shared, session_id.as_deref(), CTL_CANCEL);
            }
            Command::Shutdown => {
                signal_active_ctl(&shared, None, CTL_CANCEL);
                shutdown.store(true, Ordering::SeqCst);
                let _ = job_tx.send(WorkerJob::Shutdown);
                break;
            }
        }
    }

    broadcaster.remove(sink.id);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StaticSource {
        chunks: Vec<Vec<i16>>,
        idx: usize,
        delay: Duration,
    }

    impl AudioSource for StaticSource {
        fn sample_rate(&self) -> u32 {
            AUDIO_SAMPLE_RATE
        }

        fn read_chunk(&mut self, buf: &mut [i16]) -> io::Result<usize> {
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
            if self.idx >= self.chunks.len() {
                return Ok(0);
            }
            let chunk = &self.chunks[self.idx];
            self.idx += 1;
            let n = buf.len().min(chunk.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            Ok(n)
        }
    }

    struct SilentTimeoutSource;

    impl AudioSource for SilentTimeoutSource {
        fn sample_rate(&self) -> u32 {
            AUDIO_SAMPLE_RATE
        }

        fn read_chunk(&mut self, _buf: &mut [i16]) -> io::Result<usize> {
            thread::sleep(Duration::from_millis(10));
            Err(io::Error::new(io::ErrorKind::TimedOut, "simulated timeout"))
        }
    }

    fn make_test_worker() -> (
        DaemonWorker,
        Arc<Mutex<SharedState>>,
        mpsc::Receiver<String>,
    ) {
        let cfg = DaemonConfig {
            default_engine: "mock".to_owned(),
            warmup_on_start: false,
            preroll_on_start_ms: 0,
            ..DaemonConfig::default()
        };
        let shared = Arc::new(Mutex::new(SharedState {
            started_at: Instant::now(),
            state: SessionState::Idle,
            active_session_id: None,
            active_ctl: None,
            default_engine: cfg.default_engine.clone(),
            available_engines: Vec::new(),
            commit_mode: cfg.commit_mode,
            sessions_completed: 0,
            history: VecDeque::new(),
        }));
        let broadcaster = Broadcaster::default();
        let (tx, rx) = mpsc::sync_channel::<String>(256);
        broadcaster.add(ClientSink { id: 1, tx });
        let worker = DaemonWorker::new(cfg, Arc::clone(&shared), broadcaster);
        (worker, shared, rx)
    }

    fn drain_events(rx: &mpsc::Receiver<String>) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(line) = rx.try_recv() {
            events.push(serde_json::from_str(&line).unwrap());
        }
        events
    }

    #[test]
    fn default_socket_path_uses_lynx_voice_name() {
        let p = default_socket_path();
        assert_eq!(p.file_name().and_then(|s| s.to_str()), Some("lynx-voice.sock"));
    }

    #[test]
    fn duplicate_start_while_active_is_ignored() {
        let shared = Arc::new(Mutex::new(SharedState {
            started_at: Instant::now(),
            state: SessionState::Idle,
            active_session_id: None,
            active_ctl: None,
            default_engine: "mock".to_owned(),
            available_engines: Vec::new(),
            commit_mode: CommitMode::DryRun,
            sessions_completed: 0,
            history: VecDeque::new(),
        }));
        let seq = AtomicU64::new(1);

        let (sid1, ctl1) = try_begin_session(&shared, "Start", None, &seq)
            .expect("first start should be accepted");
        assert_eq!(sid1, "s1");

        // Rapid duplicate Start calls must be ignored without advancing sequence.
        assert!(try_begin_session(&shared, "Start", None, &seq).is_none());
        assert!(try_begin_session(&shared, "Start", Some("dup".into()), &seq).is_none());
        assert_eq!(seq.load(Ordering::Relaxed), 2);

        // Stop targeting a mismatched session id must NOT affect s1.
        assert!(!signal_active_ctl(&shared, Some("other"), CTL_STOP));
        assert_eq!(ctl1.load(Ordering::Acquire), CTL_RUN);

        // Stop targeting s1 works; Cancel escalates; Stop cannot downgrade Cancel.
        assert!(signal_active_ctl(&shared, Some("s1"), CTL_STOP));
        assert_eq!(ctl1.load(Ordering::Acquire), CTL_STOP);
        assert!(signal_active_ctl(&shared, None, CTL_CANCEL));
        assert_eq!(ctl1.load(Ordering::Acquire), CTL_CANCEL);
        assert!(signal_active_ctl(&shared, None, CTL_STOP));
        assert_eq!(ctl1.load(Ordering::Acquire), CTL_CANCEL);

        clear_active_ctl(&shared, &sid1);
        let (sid2, _) = try_begin_session(&shared, "Start", None, &seq)
            .expect("start after clear should succeed");
        assert_eq!(sid2, "s2");
    }

    #[test]
    fn early_stop_before_worker_start_is_not_overwritten() {
        let (mut worker, shared, rx) = make_test_worker();
        let seq = AtomicU64::new(1);
        let (sid, ctl) = try_begin_session(&shared, "Start", None, &seq).unwrap();

        // Stop arrives before run_session_with_source begins.
        assert!(signal_active_ctl(&shared, Some(&sid), CTL_STOP));
        assert_eq!(ctl.load(Ordering::Acquire), CTL_STOP);

        let src = StaticSource {
            chunks: vec![vec![500i16; 320]; 20],
            idx: 0,
            delay: Duration::ZERO,
        };
        worker.run_session_with_source(
            sid.clone(),
            Arc::clone(&ctl),
            "mock",
            SessionOptions::default(),
            20,
            SessionPolicy::live(),
            src,
        );

        // Token must remain CTL_STOP (never overwritten back to CTL_RUN).
        assert_eq!(ctl.load(Ordering::Acquire), CTL_STOP);
        assert!(shared.lock().unwrap().active_ctl.is_none());
        assert_eq!(shared.lock().unwrap().sessions_completed, 0);

        let events = drain_events(&rx);
        assert!(!events.iter().any(|e| matches!(e, Event::Final { .. })));
        assert!(!events.iter().any(|e| matches!(e, Event::Error { .. })));
        assert!(matches!(
            events.last(),
            Some(Event::State {
                state: SessionState::Idle,
                ..
            })
        ));
    }

    #[test]
    fn short_live_utterance_triggers_silent_cancel() {
        let (mut worker, shared, rx) = make_test_worker();
        let seq = AtomicU64::new(1);
        let (sid, ctl) = try_begin_session(&shared, "Start", None, &seq).unwrap();
        let ctl_for_stopper = Arc::clone(&ctl);

        // Stop after ~40ms (well below the 180ms / 2,880-sample minimum).
        let stopper = thread::spawn(move || {
            thread::sleep(Duration::from_millis(25));
            ctl_for_stopper.fetch_max(CTL_STOP, Ordering::Release);
        });

        let src = StaticSource {
            chunks: vec![vec![600i16; 320]; 20], // 20ms per chunk
            idx: 0,
            delay: Duration::from_millis(15),
        };
        worker.run_session_with_source(
            sid,
            ctl,
            "mock",
            SessionOptions::default(),
            20,
            SessionPolicy::live(),
            src,
        );
        stopper.join().unwrap();

        assert!(shared.lock().unwrap().active_ctl.is_none());
        assert_eq!(shared.lock().unwrap().sessions_completed, 0);

        let events = drain_events(&rx);
        assert!(!events.iter().any(|e| matches!(e, Event::Final { .. })));
        assert!(!events.iter().any(|e| matches!(e, Event::Error { .. })));
        assert!(matches!(
            events.last(),
            Some(Event::State {
                state: SessionState::Idle,
                ..
            })
        ));
    }

    #[test]
    fn dead_mic_watchdog_emits_error_and_returns_idle() {
        let (mut worker, shared, rx) = make_test_worker();
        let seq = AtomicU64::new(1);
        let (sid, ctl) = try_begin_session(&shared, "Start", None, &seq).unwrap();

        let policy = SessionPolicy {
            max_utterance_duration: Duration::from_secs(5),
            dead_mic_timeout: Duration::from_millis(50),
            stop_drain: Duration::ZERO,
            ..SessionPolicy::live()
        };
        worker.run_session_with_source(
            sid,
            ctl,
            "mock",
            SessionOptions::default(),
            20,
            policy,
            SilentTimeoutSource,
        );

        assert!(shared.lock().unwrap().active_ctl.is_none());
        let events = drain_events(&rx);
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Error { code, .. } if code == "mic_silent_timeout"
        )));
        assert!(!events.iter().any(|e| matches!(e, Event::Final { .. })));
        assert!(matches!(
            events.last(),
            Some(Event::State {
                state: SessionState::Idle,
                ..
            })
        ));
    }

    #[test]
    fn max_duration_triggers_clean_stop_and_final() {
        let (mut worker, shared, rx) = make_test_worker();
        let seq = AtomicU64::new(1);
        let (sid, ctl) = try_begin_session(&shared, "Start", None, &seq).unwrap();

        let policy = SessionPolicy {
            is_live: true,
            min_utterance_samples: 0,
            max_utterance_duration: Duration::from_millis(60),
            dead_mic_timeout: Duration::from_secs(5),
            stop_drain: Duration::ZERO,
        };
        let src = StaticSource {
            chunks: vec![vec![800i16; 320]; 100],
            idx: 0,
            delay: Duration::from_millis(15),
        };
        worker.run_session_with_source(
            sid,
            ctl,
            "mock",
            SessionOptions::default(),
            20,
            policy,
            src,
        );

        assert!(shared.lock().unwrap().active_ctl.is_none());
        assert_eq!(shared.lock().unwrap().sessions_completed, 1);
        let events = drain_events(&rx);
        assert!(events.iter().any(|e| matches!(e, Event::Final { .. })));
        assert!(matches!(
            events.last(),
            Some(Event::State {
                state: SessionState::Idle,
                ..
            })
        ));
    }

    #[test]
    fn record_history_skips_blank_keeps_newest_first_and_caps() {
        let mut shared = SharedState {
            started_at: Instant::now(),
            state: SessionState::Idle,
            active_session_id: None,
            active_ctl: None,
            default_engine: "doubao".to_owned(),
            available_engines: Vec::new(),
            commit_mode: CommitMode::DryRun,
            sessions_completed: 0,
            history: VecDeque::new(),
        };

        shared.record_history("blank".into(), "cloud", "   ".into());
        assert!(shared.history.is_empty());

        for i in 0..25 {
            shared.record_history(format!("s{i}"), "cloud", format!(" text {i} "));
        }
        assert_eq!(shared.history.len(), MAX_HISTORY_ITEMS);
        assert_eq!(shared.history[0].session_id, "s24");
        assert_eq!(shared.history[0].text, "text 24");
        assert_eq!(shared.history[MAX_HISTORY_ITEMS - 1].session_id, "s5");
        assert!(matches!(
            shared.history_event(),
            Event::History { items, .. } if items.len() == MAX_HISTORY_ITEMS
        ));
    }

    #[test]
    fn unknown_engine_including_removed_auto_emits_error() {
        let (mut worker, shared, rx) = make_test_worker();
        let seq = AtomicU64::new(1);
        let (sid, ctl) = try_begin_session(&shared, "Start", None, &seq).unwrap();

        let src = StaticSource {
            chunks: vec![vec![500i16; 320]; 2],
            idx: 0,
            delay: Duration::ZERO,
        };
        worker.run_session_with_source(
            sid,
            ctl,
            "auto",
            SessionOptions::default(),
            20,
            SessionPolicy::replay(),
            src,
        );

        let events = drain_events(&rx);
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Error { code, .. } if code == "unknown_engine"
        )));
        assert!(matches!(
            events.last(),
            Some(Event::State {
                state: SessionState::Idle,
                ..
            })
        ));
    }

    #[test]
    fn daemon_single_instance_lock_prevents_duplicates_and_releases() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let pid = std::process::id();
        let sock_a = PathBuf::from(format!("/tmp/vd-lock-a-{pid}-{nonce}.sock"));
        let sock_b = PathBuf::from(format!("/tmp/vd-lock-b-{pid}-{nonce}.sock"));

        let g1 = try_acquire_daemon_lock(&sock_a).expect("first daemon lock should succeed");
        assert!(
            try_acquire_daemon_lock(&sock_a).is_none(),
            "second daemon lock for same socket must be rejected"
        );
        let _gb = try_acquire_daemon_lock(&sock_b).expect("different socket should succeed");

        drop(g1);
        let _g2 = try_acquire_daemon_lock(&sock_a).expect("lock should release on drop");
    }
}
