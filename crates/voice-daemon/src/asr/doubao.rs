//! Streaming cloud ASR adapter backed by an external stdio JSON provider subprocess.
//!
//! No provider URLs, keys, device IDs, or credentials are read, logged, or stored here.
//! By default this spawns the locally installed `doubaoime/streaming` provider executable
//! (override via `--cloud-provider <path>` or `LYNX_VOICE_CLOUD_PROVIDER`).
//!
//! Protocol (matching `bench/bench_doubaoime.py`):
//! - stdin  <- `{"type":"audio","audio_base64":"..."}\n` (mono PCM16LE @ 16 kHz)
//! - stdin  <- `{"type":"finish"}\n`
//! - stdout -> `{"type":"session_started"}\n`
//! - stdout -> `{"type":"partial","text":"..."}\n`
//! - stdout -> `{"type":"final","text":"..."}\n`
//! - stdout -> `{"type":"closed"}\n`

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::asr::{
    AsrEngine, AsrError, FinalResult, PartialUpdate, SessionOptions, SessionStartInfo,
};
use crate::protocol::FinalMetrics;

/// Default path for the externally installed Doubao IME streaming provider.
pub const DEFAULT_DOUBAO_PROVIDER_REL: &str = ".local/share/vinput/providers/doubaoime/streaming";

/// Configuration for [`DoubaoEngine`].
#[derive(Debug, Clone)]
pub struct DoubaoConfig {
    /// Executable/script path to invoke via `python3 <path>` (or directly if non-Python).
    pub provider_path: PathBuf,
    /// Optional explicit interpreter (defaults to `python3`).
    pub python_bin: String,
    /// Maximum wait for `session_started` before failing/falling back.
    pub connect_timeout: Duration,
    /// Maximum wait for `final` after sending `finish`.
    pub finish_timeout: Duration,
}

impl Default for DoubaoConfig {
    fn default() -> Self {
        let provider_path = std::env::var_os("LYNX_VOICE_CLOUD_PROVIDER")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_provider_path);
        Self {
            provider_path,
            python_bin: "python3".to_owned(),
            connect_timeout: Duration::from_millis(2500),
            finish_timeout: Duration::from_millis(6000),
        }
    }
}

pub fn default_provider_path() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(DEFAULT_DOUBAO_PROVIDER_REL)
    } else {
        PathBuf::from("/").join(DEFAULT_DOUBAO_PROVIDER_REL)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProviderEvent {
    SessionStarted,
    Partial(String),
    Final(String),
    Closed,
    Error(String),
}

fn parse_provider_line(line: &str) -> Option<ProviderEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_str(trimmed).ok()?;
    let ev = v
        .get("type")
        .or_else(|| v.get("event"))
        .and_then(Value::as_str)?;
    match ev {
        "session_started" => Some(ProviderEvent::SessionStarted),
        "partial" => Some(ProviderEvent::Partial(
            v.get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        )),
        "final" => Some(ProviderEvent::Final(
            v.get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        )),
        "closed" => Some(ProviderEvent::Closed),
        "error" => Some(ProviderEvent::Error(
            v.get("message")
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("provider_error")
                .to_owned(),
        )),
        _ => None,
    }
}

/// Minimal dependency-free RFC 4648 Base64 encoder for PCM16LE audio chunks.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn encode_pcm16_audio_msg(samples: &[i16]) -> String {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    let b64 = base64_encode(&bytes);
    format!(r#"{{"type":"audio","audio_base64":"{b64}"}}"#)
}

struct ActiveDoubaoSession {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<ProviderEvent>,
    reader_join: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<Vec<String>>>,
    stderr_join: Option<JoinHandle<()>>,
    started_at: Instant,
    session_started: bool,
    session_started_at: Option<Instant>,
    pending_chunks: Vec<Vec<i16>>,
    last_partial: String,
    final_text: Option<String>,
    first_partial_ms: Option<f64>,
    audio_samples: usize,
    sample_rate: u32,
    partial_count: u8,
    fatal_error: Option<String>,
    closed: bool,
}

impl ActiveDoubaoSession {
    fn write_line(&mut self, line: &str) -> Result<(), AsrError> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(AsrError::new(
                "cloud_stdin_closed",
                "provider stdin already closed",
            ));
        };
        writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .map_err(|err| AsrError::new("cloud_write_failed", err.to_string()))
    }

    fn flush_pending(&mut self) -> Result<(), AsrError> {
        if !self.session_started || self.pending_chunks.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending_chunks);
        for chunk in pending {
            let msg = encode_pcm16_audio_msg(&chunk);
            self.write_line(&msg)?;
        }
        Ok(())
    }

    fn drain_events(&mut self, out: &mut Vec<PartialUpdate>) {
        while let Ok(ev) = self.rx.try_recv() {
            self.handle_event(ev, out);
        }
    }

    fn handle_event(&mut self, ev: ProviderEvent, out: &mut Vec<PartialUpdate>) {
        match ev {
            ProviderEvent::SessionStarted => {
                if !self.session_started {
                    self.session_started = true;
                    self.session_started_at = Some(Instant::now());
                }
            }
            ProviderEvent::Partial(text) => {
                if text != self.last_partial && !text.is_empty() {
                    if self.first_partial_ms.is_none() {
                        self.first_partial_ms = Some(self.started_at.elapsed().as_secs_f64() * 1000.0);
                    }
                    self.last_partial = text.clone();
                    self.partial_count = self.partial_count.saturating_add(1).min(2);
                    out.push(PartialUpdate {
                        pass: 1,
                        text,
                    });
                }
            }
            ProviderEvent::Final(text) => {
                self.final_text = Some(text);
            }
            ProviderEvent::Closed => {
                self.closed = true;
            }
            ProviderEvent::Error(msg) => {
                self.fatal_error = Some(msg);
            }
        }
    }

    fn stderr_summary(&self) -> String {
        self.stderr_buf
            .lock()
            .ok()
            .map(|lines| lines.join(" | "))
            .unwrap_or_default()
    }

    fn teardown(&mut self) {
        self.stdin.take();
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        if let Some(j) = self.reader_join.take() {
            let _ = j.join();
        }
        if let Some(j) = self.stderr_join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for ActiveDoubaoSession {
    fn drop(&mut self) {
        self.teardown();
    }
}

/// External-subprocess Doubao IME streaming engine.
///
/// Spawns the provider immediately in `start_session()` so the UI pill pops up
/// in `<1ms`, buffers early PCM frames until `session_started` arrives, and
/// cleanly falls back to local `x-asr` if the subprocess fails or times out.
pub struct DoubaoEngine {
    cfg: DoubaoConfig,
    active: Option<ActiveDoubaoSession>,
}

impl DoubaoEngine {
    pub fn new(cfg: DoubaoConfig) -> Self {
        Self { cfg, active: None }
    }

    pub fn config(&self) -> &DoubaoConfig {
        &self.cfg
    }

    pub fn is_available(&self) -> bool {
        self.cfg.provider_path.is_file()
    }

    #[cfg(test)]
    pub fn with_provider_path(path: PathBuf) -> Self {
        Self::new(DoubaoConfig {
            provider_path: path,
            ..DoubaoConfig::default()
        })
    }

    fn spawn_provider(cfg: &DoubaoConfig) -> Result<ActiveDoubaoSession, AsrError> {
        if !Path::new(&cfg.provider_path).is_file() {
            return Err(AsrError::new(
                "cloud_provider_missing",
                format!("provider not found: {}", cfg.provider_path.display()),
            ));
        }
        let mut child = Command::new(&cfg.python_bin)
            .arg(&cfg.provider_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                AsrError::new(
                    "cloud_spawn_failed",
                    format!("failed to spawn {}: {err}", cfg.python_bin),
                )
            })?;

        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AsrError::new("cloud_pipe_failed", "missing provider stdout"))?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::channel();
        let reader_join = std::thread::Builder::new()
            .name("doubao-stdout".to_owned())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    if let Some(ev) = parse_provider_line(&line) {
                        if tx.send(ev).is_err() {
                            break;
                        }
                    }
                }
                let _ = tx.send(ProviderEvent::Closed);
            })
            .map_err(|err| AsrError::new("cloud_thread_failed", err.to_string()))?;

        let stderr_buf = Arc::new(Mutex::new(Vec::<String>::new()));
        let stderr_join = stderr.and_then(|err_pipe| {
            let buf = Arc::clone(&stderr_buf);
            std::thread::Builder::new()
                .name("doubao-stderr".to_owned())
                .spawn(move || {
                    for line in BufReader::new(err_pipe).lines().map_while(Result::ok) {
                        if let Ok(mut lines) = buf.lock() {
                            if lines.len() < 8 {
                                // Keep short diagnostic lines without dumping large payloads.
                                let clipped: String = line.chars().take(160).collect();
                                lines.push(clipped);
                            }
                        }
                    }
                })
                .ok()
        });

        Ok(ActiveDoubaoSession {
            child,
            stdin,
            rx,
            reader_join: Some(reader_join),
            stderr_buf,
            stderr_join,
            started_at: Instant::now(),
            session_started: false,
            session_started_at: None,
            pending_chunks: Vec::new(),
            last_partial: String::new(),
            final_text: None,
            first_partial_ms: None,
            audio_samples: 0,
            sample_rate: 16_000,
            partial_count: 0,
            fatal_error: None,
            closed: false,
        })
    }
}

impl AsrEngine for DoubaoEngine {
    fn name(&self) -> &'static str {
        "doubao"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["cloud", "doubaoime"]
    }

    fn is_available(&self) -> bool {
        self.cfg.provider_path.is_file()
    }

    fn warmup(&mut self) -> Result<Duration, AsrError> {
        if !self.is_available() {
            return Err(AsrError::new(
                "cloud_provider_missing",
                format!("provider not found: {}", self.cfg.provider_path.display()),
            ));
        }
        Ok(Duration::ZERO)
    }

    fn start_session(
        &mut self,
        _session_id: &str,
        opts: &SessionOptions,
    ) -> Result<SessionStartInfo, AsrError> {
        if let Some(mut prev) = self.active.take() {
            prev.teardown();
        }
        let t0 = Instant::now();
        let mut sess = Self::spawn_provider(&self.cfg)?;
        sess.sample_rate = opts.sample_rate.max(1);
        let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.active = Some(sess);
        Ok(SessionStartInfo {
            engine: "doubao",
            cold_start_ms: cold_ms,
            reused_resident: false,
        })
    }

    fn push_pcm(&mut self, samples: &[i16]) -> Result<Vec<PartialUpdate>, AsrError> {
        let Some(sess) = self.active.as_mut() else {
            return Err(AsrError::new("cloud_no_session", "no active cloud session"));
        };
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        sess.audio_samples += samples.len();

        let mut updates = Vec::new();
        sess.drain_events(&mut updates);
        if let Some(err) = sess.fatal_error.clone() {
            return Err(AsrError::new("cloud_provider_error", err));
        }

        if sess.session_started {
            sess.flush_pending()?;
            let msg = encode_pcm16_audio_msg(samples);
            sess.write_line(&msg)?;
        } else {
            if sess.started_at.elapsed() > self.cfg.connect_timeout {
                let diag = sess.stderr_summary();
                return Err(AsrError::new(
                    "cloud_connect_timeout",
                    if diag.is_empty() {
                        format!(
                            "provider did not emit session_started within {}ms",
                            self.cfg.connect_timeout.as_millis()
                        )
                    } else {
                        format!("provider connect timeout: {diag}")
                    },
                ));
            }
            if sess.closed {
                let diag = sess.stderr_summary();
                return Err(AsrError::new(
                    "cloud_exited_early",
                    if diag.is_empty() {
                        "provider exited before session_started".to_owned()
                    } else {
                        format!("provider exited early: {diag}")
                    },
                ));
            }
            sess.pending_chunks.push(samples.to_vec());
        }
        Ok(updates)
    }

    fn finish(&mut self) -> Result<FinalResult, AsrError> {
        let Some(mut sess) = self.active.take() else {
            return Err(AsrError::new("cloud_no_session", "no active cloud session"));
        };

        let finish_at = Instant::now();
        let mut ignored = Vec::new();
        sess.drain_events(&mut ignored);

        // Wait for `session_started` if the utterance ended before the WS handshake finished.
        if !sess.session_started && !sess.closed && sess.fatal_error.is_none() {
            let deadline = sess.started_at + self.cfg.connect_timeout;
            while !sess.session_started && !sess.closed && sess.fatal_error.is_none() {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let wait = (deadline - now).min(Duration::from_millis(50));
                if let Ok(ev) = sess.rx.recv_timeout(wait) {
                    sess.handle_event(ev, &mut ignored);
                }
            }
        }

        if let Some(err) = sess.fatal_error.clone() {
            let diag = sess.stderr_summary();
            sess.teardown();
            return Err(AsrError::new(
                "cloud_provider_error",
                if diag.is_empty() {
                    err
                } else {
                    format!("{err} ({diag})")
                },
            ));
        }
        if !sess.session_started {
            let diag = sess.stderr_summary();
            sess.teardown();
            return Err(AsrError::new(
                "cloud_connect_timeout",
                if diag.is_empty() {
                    "provider did not emit session_started before finish".to_owned()
                } else {
                    format!("provider connect timeout: {diag}")
                },
            ));
        }

        if let Err(err) = sess.flush_pending() {
            sess.teardown();
            return Err(err);
        }
        // Append 200ms quiet tail padding for real utterances (>=100ms) so the streaming
        // cloud decoder flushes the final phoneme cleanly (matches bench/bench_doubaoime.py).
        let tail_samples = (sess.sample_rate as usize * 200) / 1000;
        if tail_samples > 0 && sess.audio_samples >= sess.sample_rate as usize / 10 {
            let silence = vec![0i16; tail_samples];
            let msg = encode_pcm16_audio_msg(&silence);
            let _ = sess.write_line(&msg);
        }
        if let Err(err) = sess.write_line(r#"{"type":"finish"}"#) {
            sess.teardown();
            return Err(err);
        }

        let deadline = finish_at + self.cfg.finish_timeout;
        while sess.final_text.is_none() && !sess.closed && sess.fatal_error.is_none() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let wait = (deadline - now).min(Duration::from_millis(50));
            if let Ok(ev) = sess.rx.recv_timeout(wait) {
                sess.handle_event(ev, &mut ignored);
            }
        }

        let end_to_final_ms = finish_at.elapsed().as_secs_f64() * 1000.0;
        let cold_start_ms = sess
            .session_started_at
            .map(|t| t.duration_since(sess.started_at).as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        let audio_dur_ms = sess.audio_samples as f64 * 1000.0 / sess.sample_rate as f64;
        let ttfp_ms = sess.first_partial_ms.unwrap_or(end_to_final_ms);
        let fatal = sess.fatal_error.clone();
        let text = sess.final_text.clone();
        let last_partial = sess.last_partial.clone();
        let diag = sess.stderr_summary();
        let pass = if text.as_deref() != Some(last_partial.as_str()) && !last_partial.is_empty() {
            2
        } else {
            1
        };

        sess.teardown();

        if let Some(err) = fatal {
            return Err(AsrError::new(
                "cloud_provider_error",
                if diag.is_empty() {
                    err
                } else {
                    format!("{err} ({diag})")
                },
            ));
        }

        let final_text = match text {
            Some(t) => t,
            None if !last_partial.is_empty() => last_partial,
            None => {
                return Err(AsrError::new(
                    "cloud_finish_timeout",
                    if diag.is_empty() {
                        "provider did not emit final result".to_owned()
                    } else {
                        format!("provider did not emit final: {diag}")
                    },
                ));
            }
        };

        Ok(FinalResult {
            engine: "doubao",
            pass,
            text: final_text,
            metrics: FinalMetrics {
                cold_start_ms,
                ttfp_ms,
                end_to_final_ms,
                audio_dur_ms,
                rtf: None,
                tail_pad_ms: None,
            },
        })
    }

    fn cancel(&mut self) {
        if let Some(mut sess) = self.active.take() {
            sess.teardown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn parses_provider_ndjson_events() {
        assert_eq!(
            parse_provider_line(r#"{"type":"session_started"}"#),
            Some(ProviderEvent::SessionStarted)
        );
        assert_eq!(
            parse_provider_line(r#"{"event":"partial","text":"你好"}"#),
            Some(ProviderEvent::Partial("你好".to_owned()))
        );
        assert_eq!(
            parse_provider_line(r#"{"type":"final","text":"你好世界。"}"#),
            Some(ProviderEvent::Final("你好世界。".to_owned()))
        );
        assert_eq!(
            parse_provider_line(r#"{"type":"closed"}"#),
            Some(ProviderEvent::Closed)
        );
        assert_eq!(parse_provider_line("not-json"), None);
    }

    #[test]
    fn buffers_audio_before_session_started_and_finishes() {
        let dir = std::env::temp_dir().join(format!("lv-doubao-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake_provider.py");
        fs::write(
            &script,
            r#"import json, sys, time
time.sleep(0.08)
print(json.dumps({"type": "session_started"}), flush=True)
chunks = 0
for line in sys.stdin:
    msg = json.loads(line)
    if msg["type"] == "audio":
        chunks += 1
        if chunks == 1:
            print(json.dumps({"type": "partial", "text": "你"}), flush=True)
    elif msg["type"] == "finish":
        print(json.dumps({"type": "final", "text": f"收到{chunks}包。"}), flush=True)
        print(json.dumps({"type": "closed"}), flush=True)
        break
"#,
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let mut engine = DoubaoEngine::with_provider_path(script);
        let start = engine.start_session("t1", &SessionOptions::default()).unwrap();
        assert_eq!(start.engine, "doubao");

        // Sent BEFORE session_started arrives (buffered in memory).
        let u1 = engine.push_pcm(&vec![100i16; 320]).unwrap();
        assert!(u1.is_empty());
        let u2 = engine.push_pcm(&vec![200i16; 320]).unwrap();
        assert!(u2.is_empty());

        let fin = engine.finish().unwrap();
        assert_eq!(fin.engine, "doubao");
        assert_eq!(fin.text, "收到2包。");
        assert!(fin.metrics.audio_dur_ms > 39.0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_provider_returns_error_cleanly() {
        let mut engine = DoubaoEngine::with_provider_path(PathBuf::from("/nonexistent/provider"));
        assert!(!engine.is_available());
        assert!(engine.start_session("t2", &SessionOptions::default()).is_err());
    }
}
