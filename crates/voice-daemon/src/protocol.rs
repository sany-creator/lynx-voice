//! NDJSON IPC protocol for `voice-daemon` (see `asr-bench/REPORT.md` §4).

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;
use std::time::Instant;

/// Monotonic timestamp in microseconds relative to first call in this process.
pub fn monotonic_ts_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// Engine selection mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    Mock,
    Xasr,
    Cloud,
    #[default]
    Auto,
}

impl EngineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mock => "mock",
            Self::Xasr => "xasr",
            Self::Cloud => "cloud",
            Self::Auto => "auto",
        }
    }
}

impl fmt::Display for EngineKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EngineKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mock" => Ok(Self::Mock),
            "xasr" | "x-asr" | "local" => Ok(Self::Xasr),
            "cloud" => Ok(Self::Cloud),
            "auto" => Ok(Self::Auto),
            other => Err(format!(
                "unknown engine '{other}' (expected: mock, xasr, auto, cloud)"
            )),
        }
    }
}

/// Commit delivery backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CommitMode {
    #[default]
    DryRun,
    WlCopy,
    Wtype,
}

impl CommitMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DryRun => "dry-run",
            Self::WlCopy => "wl-copy",
            Self::Wtype => "wtype",
        }
    }
}

impl fmt::Display for CommitMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CommitMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dry-run" | "dryrun" | "none" => Ok(Self::DryRun),
            "wl-copy" | "wlcopy" => Ok(Self::WlCopy),
            "wtype" => Ok(Self::Wtype),
            other => Err(format!(
                "unknown commit mode '{other}' (expected: dry-run, wl-copy, wtype)"
            )),
        }
    }
}

/// Daemon / session lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Idle,
    Recording,
    Correcting,
    Done,
    Error,
}

fn default_mode() -> String {
    "ptt".to_string()
}

fn default_true() -> bool {
    true
}

fn default_chunk_ms() -> u32 {
    20
}

fn default_tail_pad_ms() -> u32 {
    800
}

/// Client → Daemon NDJSON command.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Command {
    Start {
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default = "default_mode")]
        mode: String,
        #[serde(default)]
        engine: Option<EngineKind>,
        #[serde(default = "default_true")]
        allow_twopass: bool,
    },
    Stop {
        #[serde(default)]
        session_id: Option<String>,
    },
    Cancel {
        #[serde(default)]
        session_id: Option<String>,
    },
    Status,
    Replay {
        #[serde(default)]
        session_id: Option<String>,
        wav: String,
        #[serde(default)]
        pace: f64,
        #[serde(default = "default_chunk_ms")]
        chunk_ms: u32,
        #[serde(default)]
        lead_silence_ms: u32,
        #[serde(default)]
        trail_silence_ms: u32,
        #[serde(default = "default_tail_pad_ms")]
        tail_pad_ms: u32,
        #[serde(default)]
        engine: Option<EngineKind>,
        #[serde(default = "default_true")]
        allow_twopass: bool,
        /// Optional custom transcript override for the mock engine.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mock_text: Option<String>,
    },
    Shutdown,
}

/// Latency and audio metrics emitted with every `final` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinalMetrics {
    pub cold_start_ms: f64,
    pub ttfp_ms: f64,
    pub end_to_final_ms: f64,
    pub audio_dur_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtf: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_pad_ms: Option<u32>,
}

/// Daemon → Client NDJSON event.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum Event {
    State {
        state: SessionState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        ts_us: u64,
    },
    AudioLevel {
        #[serde(default, skip_serializing_if = "Option::is_none")]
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
        metrics: FinalMetrics,
        ts_us: u64,
    },
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        ts_us: u64,
    },
    Status {
        state: SessionState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_session_id: Option<String>,
        engine: EngineKind,
        commit_mode: CommitMode,
        resident_xasr: bool,
        cloud_pool_state: String,
        uptime_ms: u64,
        sessions_completed: u64,
        ts_us: u64,
    },
}

impl Event {
    pub fn state(state: SessionState, session_id: Option<String>) -> Self {
        Self::State {
            state,
            session_id,
            ts_us: monotonic_ts_us(),
        }
    }

    pub fn audio_level(session_id: Option<String>, rms: f32, vad: bool) -> Self {
        Self::AudioLevel {
            session_id,
            rms,
            vad,
            ts_us: monotonic_ts_us(),
        }
    }

    pub fn partial(session_id: String, engine: impl Into<String>, pass: u8, text: String) -> Self {
        Self::Partial {
            session_id,
            engine: engine.into(),
            pass,
            text,
            ts_us: monotonic_ts_us(),
        }
    }

    pub fn final_result(
        session_id: String,
        engine: impl Into<String>,
        pass: u8,
        text: String,
        metrics: FinalMetrics,
    ) -> Self {
        Self::Final {
            session_id,
            engine: engine.into(),
            pass,
            text,
            metrics,
            ts_us: monotonic_ts_us(),
        }
    }

    pub fn error(
        session_id: Option<String>,
        code: impl Into<String>,
        message: Option<String>,
        fallback: Option<String>,
    ) -> Self {
        Self::Error {
            session_id,
            code: code.into(),
            message,
            fallback,
            ts_us: monotonic_ts_us(),
        }
    }

    pub fn to_ndjson_line(&self) -> String {
        let mut s = serde_json::to_string(self).expect("Event serialization must succeed");
        s.push('\n');
        s
    }
}

impl Command {
    pub fn to_ndjson_line(&self) -> String {
        let mut s = serde_json::to_string(self).expect("Command serialization must succeed");
        s.push('\n');
        s
    }

    pub fn from_ndjson_line(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_roundtrip_and_spec_compat() {
        let raw_start =
            r#"{"cmd":"start","session_id":"u1","mode":"ptt","engine":"auto","allow_twopass":true}"#;
        let cmd = Command::from_ndjson_line(raw_start).unwrap();
        match cmd {
            Command::Start {
                session_id,
                mode,
                engine,
                allow_twopass,
            } => {
                assert_eq!(session_id.as_deref(), Some("u1"));
                assert_eq!(mode, "ptt");
                assert_eq!(engine, Some(EngineKind::Auto));
                assert!(allow_twopass);
            }
            _ => panic!("expected Start"),
        }

        let replay = Command::Replay {
            session_id: Some("r1".into()),
            wav: "/tmp/2.wav".into(),
            pace: 1.0,
            chunk_ms: 20,
            lead_silence_ms: 100,
            trail_silence_ms: 200,
            tail_pad_ms: 800,
            engine: Some(EngineKind::Xasr),
            allow_twopass: true,
            mock_text: None,
        };
        let encoded = replay.to_ndjson_line();
        assert!(encoded.ends_with('\n'));
        let decoded = Command::from_ndjson_line(encoded.trim_end()).unwrap();
        assert!(matches!(decoded, Command::Replay { .. }));

        assert!(matches!(
            Command::from_ndjson_line(r#"{"cmd":"status"}"#).unwrap(),
            Command::Status
        ));
        assert!(matches!(
            Command::from_ndjson_line(r#"{"cmd":"shutdown"}"#).unwrap(),
            Command::Shutdown
        ));
    }

    #[test]
    fn event_serialization_matches_spec() {
        let ev = Event::final_result(
            "u1".into(),
            "xasr",
            1,
            "昨天是 Monday".into(),
            FinalMetrics {
                cold_start_ms: 1.2,
                ttfp_ms: 1050.5,
                end_to_final_ms: 31.4,
                audio_dur_ms: 4690.0,
                rtf: Some(0.035),
                tail_pad_ms: Some(800),
            },
        );
        let json: serde_json::Value = serde_json::from_str(ev.to_ndjson_line().trim()).unwrap();
        assert_eq!(json["ev"], "final");
        assert_eq!(json["session_id"], "u1");
        assert_eq!(json["engine"], "xasr");
        assert_eq!(json["pass"], 1);
        assert_eq!(json["metrics"]["cold_start_ms"], 1.2);
        assert_eq!(json["metrics"]["ttfp_ms"], 1050.5);
        assert_eq!(json["metrics"]["end_to_final_ms"], 31.4);
        assert_eq!(json["metrics"]["audio_dur_ms"], 4690.0);
        assert!(json["ts_us"].is_u64());
    }
}
