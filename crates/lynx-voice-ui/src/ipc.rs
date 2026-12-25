//! Background Unix domain socket client for `voice-daemon` NDJSON IPC.
//!
//! Connects with `std::os::unix::net::UnixStream`, parses incoming NDJSON event
//! lines (`state`, `audio_level`, `partial`, `final`, `error`, `status`), and
//! posts updates back onto LynxEngine's TASM thread via [`LynxBridge`].

use std::io::BufRead;
#[cfg(unix)]
use std::io::{BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
#[cfg(unix)]
use std::time::{Duration, Instant};

use lynx_dioxus::prelude::*;
use serde_json::Value;

use crate::model::{AsrEngine, VoiceState};
use crate::state::{APP_STATE, ensure_wave_ticker, handle_pill_action};

/// Number of bars in the symmetric pill acoustic waveform.
pub const WAVE_BAR_COUNT: usize = 7;

/// Symmetric center-peaked spatial window for the 7-bar waveform.
pub const SYM_WINDOW: [f32; WAVE_BAR_COUNT] = [0.42, 0.72, 0.92, 1.00, 0.92, 0.72, 0.42];

/// EMA smoothing factors (previous weight / new weight).
const EMA_ATTACK_PREV: f32 = 0.62;
const EMA_ATTACK_NEW: f32 = 0.38;
const EMA_RELEASE_PREV: f32 = 0.82;
const EMA_RELEASE_NEW: f32 = 0.18;

/// Subtle symmetric delta gain per bar so transient bursts ripple gently.
const DELTA_MOD: [f32; WAVE_BAR_COUNT] = [0.92, 1.02, 0.96, 1.08, 0.96, 1.02, 0.92];

/// Minimum interval between audio-level UI updates (~60 Hz).
#[cfg(unix)]
const AUDIO_LEVEL_THROTTLE: Duration = Duration::from_millis(16);

/// Stateful symmetric EMA filter producing smooth 7-bar acoustic levels (`0..=100`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WaveformFilter {
    smoothed: [f32; WAVE_BAR_COUNT],
    prev_rms: f32,
}

impl WaveformFilter {
    pub const fn new() -> Self {
        Self {
            smoothed: [0.0; WAVE_BAR_COUNT],
            prev_rms: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.smoothed = [0.0; WAVE_BAR_COUNT];
        self.prev_rms = 0.0;
    }

    /// Updates the EMA filter with one RMS sample (`0.0..1.0`) and returns
    /// symmetric normalized levels (`0..=100`).
    pub fn update(&mut self, rms: f32) -> [u8; WAVE_BAR_COUNT] {
        let clamped_rms = rms.max(0.0);
        let base_norm = (clamped_rms * 5.0).sqrt().clamp(0.0, 1.0);
        let delta = (clamped_rms - self.prev_rms).clamp(-0.15, 0.15);
        self.prev_rms = clamped_rms;

        let mut out = [0u8; WAVE_BAR_COUNT];
        for i in 0..WAVE_BAR_COUNT {
            let ripple = (1.0 + delta * 0.45 * DELTA_MOD[i]).clamp(0.90, 1.10);
            let target = (base_norm * ripple).clamp(0.0, 1.0) * SYM_WINDOW[i];
            let prev = self.smoothed[i];
            let next = if target > prev {
                prev * EMA_ATTACK_PREV + target * EMA_ATTACK_NEW
            } else {
                prev * EMA_RELEASE_PREV + target * EMA_RELEASE_NEW
            };
            self.smoothed[i] = next;
            out[i] = (next * 100.0).round().clamp(0.0, 100.0) as u8;
        }
        out
    }
}

/// Maps daemon error codes into calm, concise user-facing Chinese copy.
pub fn human_error_message(code: &str) -> &'static str {
    let c = code.trim().to_ascii_lowercase();
    match c.as_str() {
        "pipewire_start_failed"
        | "mic_start_failed"
        | "audio_read_error"
        | "mic_silent_timeout" => "麦克风无响应",
        "mic_permission_denied" => "麦克风权限未开启",
        "cloud_timeout" => "网络识别超时",
        "opus_missing" | "opus_error" => "缺少音频编码库",
        "commit_failed" => "文字输入失败",
        "input_selection" => "请取消文字选中",
        "input_changed" => "输入位置已改变",
        "input_missing" | "input_start" => "请点一下输入框",
        "input_readonly" => "这里无法输入文字",
        "input_busy" => "请先完成当前输入",
        "input_timeout" => "输入框未响应",
        "input_disconnected" => "输入连接已断开",
        "input_update" => "实时文字更新失败",
        "daemon_disconnected" => "服务已断开",
        _ if c.starts_with("cloud_")
            || c.starts_with("identity_")
            || c.starts_with("ws_")
            || c.starts_with("network_") =>
        {
            "网络连接失败"
        }
        _ => "识别失败，请重试",
    }
}

/// Parsed subset of `voice-daemon` NDJSON events consumed by the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum DaemonEvent {
    State {
        state: VoiceState,
        session_id: Option<String>,
        ts_us: u64,
    },
    AudioLevel {
        session_id: Option<String>,
        rms: f32,
        vad: bool,
        ts_us: u64,
    },
    Partial {
        session_id: String,
        engine: String,
        pass: u8,
        text: String,
        ts_us: u64,
    },
    Final {
        session_id: String,
        engine: String,
        pass: u8,
        text: String,
        cold_start_ms: u32,
        ttfp_ms: u32,
        end_to_final_ms: u32,
        audio_dur_ms: u32,
        ts_us: u64,
    },
    Error {
        code: String,
        message: Option<String>,
        fallback: Option<String>,
    },
    Status {
        session_id: Option<String>,
        state: VoiceState,
        engine: Option<String>,
    },
    History {
        items: Vec<(String, String)>,
    },
}

fn map_daemon_state(s: &str) -> VoiceState {
    match s {
        "idle" => VoiceState::Idle,
        "recording" | "listening" => VoiceState::Listening,
        "streaming" => VoiceState::Streaming,
        "recognizing" | "correcting" => VoiceState::Correcting,
        "done" => VoiceState::Done,
        "error" => VoiceState::Error,
        _ => VoiceState::Idle,
    }
}

pub fn map_engine_tag(raw: &str) -> (AsrEngine, &'static str) {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cloud" | "doubao" | "doubaoime" => (AsrEngine::Doubao, "豆包"),
        "mock" => (AsrEngine::Mock, "Mock"),
        _ => (AsrEngine::Doubao, "豆包"),
    }
}

/// Parses one NDJSON line emitted by `voice-daemon`.
pub fn parse_event_line(line: &str) -> Option<DaemonEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_str(trimmed).ok()?;
    let ev = v.get("ev")?.as_str()?;
    let ts_us = v.get("ts_us").and_then(Value::as_u64).unwrap_or(0);

    match ev {
        "state" => {
            let state = map_daemon_state(v.get("state")?.as_str()?);
            let session_id = v
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(DaemonEvent::State {
                state,
                session_id,
                ts_us,
            })
        }
        "audio_level" => {
            let session_id = v
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let rms = v.get("rms").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let vad = v.get("vad").and_then(Value::as_bool).unwrap_or(false);
            Some(DaemonEvent::AudioLevel {
                session_id,
                rms,
                vad,
                ts_us,
            })
        }
        "partial" => {
            let session_id = v.get("session_id")?.as_str()?.to_owned();
            let engine = v
                .get("engine")
                .and_then(Value::as_str)
                .unwrap_or("doubao")
                .to_owned();
            let pass = v.get("pass").and_then(Value::as_u64).unwrap_or(1) as u8;
            let text = v.get("text")?.as_str()?.to_owned();
            Some(DaemonEvent::Partial {
                session_id,
                engine,
                pass,
                text,
                ts_us,
            })
        }
        "final" => {
            let session_id = v.get("session_id")?.as_str()?.to_owned();
            let engine = v
                .get("engine")
                .and_then(Value::as_str)
                .unwrap_or("doubao")
                .to_owned();
            let pass = v.get("pass").and_then(Value::as_u64).unwrap_or(1) as u8;
            let text = v.get("text")?.as_str()?.to_owned();
            let metrics = v.get("metrics");
            let cold_start_ms = metrics
                .and_then(|m| m.get("cold_start_ms"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .round()
                .max(0.0) as u32;
            let ttfp_ms = metrics
                .and_then(|m| m.get("ttfp_ms"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .round()
                .max(0.0) as u32;
            let end_to_final_ms = metrics
                .and_then(|m| m.get("end_to_final_ms"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .round()
                .max(0.0) as u32;
            let audio_dur_ms = metrics
                .and_then(|m| m.get("audio_dur_ms"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .round()
                .max(0.0) as u32;
            Some(DaemonEvent::Final {
                session_id,
                engine,
                pass,
                text,
                cold_start_ms,
                ttfp_ms,
                end_to_final_ms,
                audio_dur_ms,
                ts_us,
            })
        }
        "error" => {
            let code = v
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("error")
                .to_owned();
            let message = v.get("message").and_then(Value::as_str).map(str::to_owned);
            let fallback = v.get("fallback").and_then(Value::as_str).map(str::to_owned);
            Some(DaemonEvent::Error {
                code,
                message,
                fallback,
            })
        }
        "status" => {
            let state = map_daemon_state(v.get("state")?.as_str()?);
            let engine = v.get("engine").and_then(Value::as_str).map(str::to_owned);
            let session_id = v["active_session_id"].as_str().map(str::to_owned);
            Some(DaemonEvent::Status {
                state,
                engine,
                session_id,
            })
        }
        "history" => {
            let arr = v.get("items")?.as_array()?;
            let items = arr
                .iter()
                .filter_map(|it| {
                    let id = it.get("session_id")?.as_str()?.to_owned();
                    let text = it.get("text")?.as_str()?.to_owned();
                    if text.trim().is_empty() {
                        None
                    } else {
                        Some((id, text))
                    }
                })
                .collect();
            Some(DaemonEvent::History { items })
        }
        _ => None,
    }
}

/// Cancel the active recording and ask the resident app to open Settings.
#[cfg(unix)]
pub fn open_settings(socket: PathBuf, session: String) -> std::io::Result<()> {
    request_settings(socket, Some(session))
}

#[cfg(unix)]
pub fn request_settings(socket: PathBuf, session: Option<String>) -> std::io::Result<()> {
    let mut stream = UnixStream::connect(&socket)?;
    let cancel = match &session {
        Some(session) => serde_json::json!({"cmd":"cancel","session_id":session}),
        None => serde_json::json!({"cmd":"cancel"}),
    };
    writeln!(stream, "{cancel}\n{{\"cmd\":\"status\"}}")?;
    stream.flush()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        reader.get_ref().set_read_timeout(Some(remaining))?;
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let ev: Value = serde_json::from_str(&line)?;
        match ev["ev"].as_str() {
            Some("state") if ev["state"] == "idle" => break,
            Some("status") => {
                let active = matches!(ev["state"].as_str(), Some("recording" | "correcting"));
                let same_session = match &session {
                    Some(id) => ev["active_session_id"].as_str() == Some(id.as_str()),
                    None => true,
                };
                if !active || !same_session {
                    break;
                }
            }
            Some("state") if ev["session_id"].is_string() => {
                if let Some(id) = &session
                    && ev["session_id"].as_str() != Some(id.as_str())
                {
                    break;
                }
            }
            _ => {}
        }
    }

    let mut stream = UnixStream::connect(&socket)?;
    stream.write_all(b"{\"cmd\":\"settings\"}\n")?;
    stream.flush()?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(stream);
    line.clear();
    if reader.read_line(&mut line)? == 0 {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    let response: Value = serde_json::from_str(&line)?;
    match response["ev"].as_str() {
        Some("status") => Ok(()),
        Some("error") => {
            let message = response["message"]
                .as_str()
                .or_else(|| response["code"].as_str())
                .unwrap_or("无法打开设置");
            Err(std::io::Error::other(message.to_owned()))
        }
        _ => Err(std::io::Error::other("设置请求响应异常")),
    }
}

/// Spawns the IPC subscriber loop with short auto-reconnect backoff.
#[cfg(windows)]
pub fn start_ipc_listener(_: PathBuf, bridge: LynxBridge) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let Some(ev) = parse_event_line(&line) else {
                continue;
            };
            let post = bridge.clone();
            if bridge
                .post_with_context(move |_ctx, handler| {
                    handler.in_root_scope(move || {
                        let (action, entered) = {
                            let mut s = APP_STATE.write();
                            let prev = s.voice_state;
                            let action = s.apply_daemon_event(ev);
                            (
                                action,
                                prev != VoiceState::Correcting
                                    && s.voice_state == VoiceState::Correcting,
                            )
                        };
                        handle_pill_action(action, post.clone());
                        if entered {
                            ensure_wave_ticker(post);
                        }
                    });
                    Ok(())
                })
                .is_err()
            {
                break;
            }
        }
        std::process::exit(0);
    });
}
#[cfg(unix)]
pub fn start_ipc_listener(socket_path: PathBuf, bridge: LynxBridge) {
    let _ = std::thread::Builder::new()
        .name("lynx-voice-ipc".to_owned())
        .spawn(move || {
            let mut backoff_ms = 150u64;
            loop {
                match UnixStream::connect(&socket_path) {
                    Ok(mut stream) => {
                        backoff_ms = 150;
                        // Query initial daemon state and recent in-memory transcripts.
                        let _ = stream.write_all(b"{\"cmd\":\"status\"}\n{\"cmd\":\"history\"}\n");
                        let _ = stream.flush();

                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        let mut last_audio_post: Option<Instant> = None;
                        let mut last_vad: Option<bool> = None;

                        loop {
                            line.clear();
                            match reader.read_line(&mut line) {
                                Ok(0) | Err(_) => {
                                    // Surface daemon disconnect only if an active session was interrupted.
                                    let disc_bridge = bridge.clone();
                                    let _ = bridge.post_with_context(move |_ctx, handler| {
                                        handler.in_root_scope(move || {
                                            let active = matches!(
                                                APP_STATE.read().voice_state,
                                                VoiceState::Listening
                                                    | VoiceState::Streaming
                                                    | VoiceState::Correcting
                                            );
                                            if active {
                                                let action = APP_STATE.write().apply_daemon_event(
                                                    DaemonEvent::Error {
                                                        code: "daemon_disconnected".to_owned(),
                                                        message: None,
                                                        fallback: None,
                                                    },
                                                );
                                                handle_pill_action(action, disc_bridge);
                                            }
                                        });
                                        Ok(())
                                    });
                                    break;
                                }
                                Ok(_) => {
                                    if let Some(ev) = parse_event_line(&line) {
                                        match &ev {
                                            DaemonEvent::AudioLevel { vad, .. } => {
                                                let now = Instant::now();
                                                let vad_changed = last_vad != Some(*vad);
                                                let elapsed_ok = last_audio_post.is_none_or(|t| {
                                                    now.duration_since(t) >= AUDIO_LEVEL_THROTTLE
                                                });
                                                if !vad_changed && !elapsed_ok {
                                                    continue;
                                                }
                                                last_audio_post = Some(now);
                                                last_vad = Some(*vad);
                                            }
                                            DaemonEvent::State { .. }
                                            | DaemonEvent::Final { .. }
                                            | DaemonEvent::Error { .. } => {
                                                last_audio_post = None;
                                                last_vad = None;
                                            }
                                            _ => {}
                                        }

                                        let post_bridge = bridge.clone();
                                        let res = bridge.post_with_context(move |_ctx, handler| {
                                            handler.in_root_scope(move || {
                                                let (action, entered_recognizing) = {
                                                    let mut s = APP_STATE.write();
                                                    let prev = s.voice_state;
                                                    let act = s.apply_daemon_event(ev);
                                                    let entered = prev != VoiceState::Correcting
                                                        && s.voice_state == VoiceState::Correcting;
                                                    (act, entered)
                                                };
                                                handle_pill_action(action, post_bridge.clone());
                                                if entered_recognizing {
                                                    ensure_wave_ticker(post_bridge);
                                                }
                                            });
                                            Ok(())
                                        });
                                        if res.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(backoff_ms));
                        backoff_ms = (backoff_ms * 2).min(500);
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_daemon_event_types() {
        let s = parse_event_line(
            r#"{"ev":"state","state":"recording","session_id":"u1","ts_us":1234}"#,
        )
        .unwrap();
        assert_eq!(
            s,
            DaemonEvent::State {
                state: VoiceState::Listening,
                session_id: Some("u1".to_owned()),
                ts_us: 1234,
            }
        );

        let r = parse_event_line(
            r#"{"ev":"state","state":"recognizing","session_id":"u1","ts_us":1500}"#,
        )
        .unwrap();
        assert_eq!(
            r,
            DaemonEvent::State {
                state: VoiceState::Correcting,
                session_id: Some("u1".to_owned()),
                ts_us: 1500,
            }
        );

        let a = parse_event_line(
            r#"{"ev":"audio_level","session_id":"u1","rms":0.14,"vad":true,"ts_us":2000}"#,
        )
        .unwrap();
        assert!(matches!(a, DaemonEvent::AudioLevel { vad: true, .. }));

        let p = parse_event_line(
            r#"{"ev":"partial","session_id":"u1","engine":"cloud","pass":1,"text":"就是平凡的啊","ts_us":3000}"#,
        )
        .unwrap();
        assert!(matches!(p, DaemonEvent::Partial { pass: 1, .. }));

        let f = parse_event_line(
            r#"{"ev":"final","session_id":"u1","engine":"doubao","pass":2,"text":"完成。","metrics":{"cold_start_ms":1.2,"ttfp_ms":1050.5,"end_to_final_ms":31.4,"audio_dur_ms":4690.0},"ts_us":4000}"#,
        )
        .unwrap();
        assert_eq!(
            f,
            DaemonEvent::Final {
                session_id: "u1".to_owned(),
                engine: "doubao".to_owned(),
                pass: 2,
                text: "完成。".to_owned(),
                cold_start_ms: 1,
                ttfp_ms: 1051,
                end_to_final_ms: 31,
                audio_dur_ms: 4690,
                ts_us: 4000,
            }
        );

        let e = parse_event_line(r#"{"ev":"error","code":"cloud_timeout","ts_us":5000}"#).unwrap();
        assert!(matches!(e, DaemonEvent::Error { .. }));

        let h = parse_event_line(
            r#"{"ev":"history","items":[{"session_id":"s2","text":"你好","engine":"doubao","ts_us":200},{"session_id":"s1","text":"   ","engine":"doubao","ts_us":100},{"session_id":"s0","text":"世界","engine":"doubao","ts_us":50}],"ts_us":6000}"#,
        )
        .unwrap();
        assert_eq!(
            h,
            DaemonEvent::History {
                items: vec![
                    ("s2".to_owned(), "你好".to_owned()),
                    ("s0".to_owned(), "世界".to_owned()),
                ],
            }
        );
    }

    #[test]
    fn symmetric_ema_waveform_is_center_peaked_and_smooth() {
        let mut filter = WaveformFilter::new();
        let quiet = filter.update(0.0);
        assert_eq!(quiet, [0; 7]);

        // First loud frame attacks smoothly rather than snapping immediately to 100.
        let attack1 = filter.update(0.25);
        assert_eq!(attack1[0], attack1[6]);
        assert_eq!(attack1[1], attack1[5]);
        assert_eq!(attack1[2], attack1[4]);
        assert!(attack1[3] > attack1[2]);
        assert!(attack1[2] > attack1[1]);
        assert!(attack1[1] > attack1[0]);
        assert!(attack1[3] > 20 && attack1[3] < 60);

        // Continued loud input rises monotonically toward center peak.
        let attack2 = filter.update(0.25);
        assert!(attack2[3] > attack1[3]);

        // Release decays slower than attack (0.82/0.18 vs 0.65/0.35).
        let release1 = filter.update(0.0);
        assert!(release1[3] < attack2[3]);
        assert!(release1[3] > (attack2[3] as f32 * 0.65) as u8);
        assert_eq!(release1[0], release1[6]);
        assert_eq!(release1[1], release1[5]);
        assert_eq!(release1[2], release1[4]);
    }

    #[test]
    fn human_error_messages_map_expected_codes() {
        assert_eq!(human_error_message("pipewire_start_failed"), "麦克风无响应");
        assert_eq!(human_error_message("mic_start_failed"), "麦克风无响应");
        assert_eq!(
            human_error_message("mic_permission_denied"),
            "麦克风权限未开启"
        );
        assert_eq!(human_error_message("audio_read_error"), "麦克风无响应");
        assert_eq!(human_error_message("mic_silent_timeout"), "麦克风无响应");
        assert_eq!(human_error_message("cloud_timeout"), "网络识别超时");
        assert_eq!(human_error_message("cloud_connect_failed"), "网络连接失败");
        assert_eq!(human_error_message("cloud_read_failed"), "网络连接失败");
        assert_eq!(human_error_message("identity_error"), "网络连接失败");
        assert_eq!(human_error_message("ws_1006"), "网络连接失败");
        assert_eq!(human_error_message("network_reset"), "网络连接失败");
        assert_eq!(human_error_message("opus_missing"), "缺少音频编码库");
        assert_eq!(human_error_message("opus_error"), "缺少音频编码库");
        assert_eq!(human_error_message("input_selection"), "请取消文字选中");
        assert_eq!(human_error_message("input_changed"), "输入位置已改变");
        assert_eq!(human_error_message("commit_failed"), "文字输入失败");
        assert_eq!(human_error_message("daemon_disconnected"), "服务已断开");
        assert_eq!(human_error_message("something_else"), "识别失败，请重试");
    }
}
