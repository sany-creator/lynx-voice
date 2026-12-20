//! Doubao IME streaming WebSocket protocol constants, builders, and response parsing.

use super::proto::WsRequest;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

pub const AID: &str = "401734";
pub const APP_KEY: &str = "OrnqKvSSrs";
pub const APP_NAME: &str = "oime";
pub const APP_VERSION: &str = "1.5.1";
pub const DEFAULT_WS_ENDPOINT: &str = "wss://frontier-audio-ime-ws.doubao.com/ocean/api/v1/ws";
pub const DEFAULT_OPUS_BITRATE: i32 = 32_000;
pub const CODEC_NAME: &str = "speech_opus";

pub fn ws_url(endpoint: &str, device_id: &str, install_id: &str) -> String {
    let sep = if endpoint.contains('?') { '&' } else { '?' };
    if install_id.is_empty() {
        format!("{endpoint}{sep}device_id={device_id}&aid={AID}")
    } else {
        format!("{endpoint}{sep}device_id={device_id}&aid={AID}&iid={install_id}")
    }
}

pub fn ws_headers() -> &'static [(&'static str, &'static str)] {
    &[
        ("proto-version", "v2"),
        ("sdk-version", "2"),
        ("x-custom-keepalive", "true"),
    ]
}

pub fn encode_start_task(task_id: &str) -> Vec<u8> {
    WsRequest {
        appkey: APP_KEY,
        namespace: "ASR",
        event: "StartTask",
        task_id,
        ..WsRequest::default()
    }
    .encode()
}

pub fn encode_start_session(task_id: &str, device_id: &str, allow_twopass: bool) -> Vec<u8> {
    let payload = json!({
        "audio_info": {
            "sample_rate": 16000,
            "channel": 1,
            "format": CODEC_NAME,
        },
        "extra": {
            "enable_punctuation": true,
            "enable_asr_twopass": allow_twopass,
            "enable_asr_threepass": allow_twopass,
            "end_smooth_window_ms": 800,
            "did": device_id,
            "app_name": APP_NAME,
            "app_version": APP_VERSION,
        },
    })
    .to_string();
    WsRequest {
        appkey: APP_KEY,
        namespace: "ASR",
        event: "StartSession",
        task_id,
        payload: &payload,
        ..WsRequest::default()
    }
    .encode()
}

pub fn encode_audio_frame(task_id: &str, sequence: u64, opus_frame: &[u8]) -> Vec<u8> {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let payload = format!(r#"{{"extra":{{}},"timestamp_ms":{ts_ms}}}"#);
    WsRequest {
        namespace: "ASR",
        event: "TaskRequest",
        task_id,
        payload: &payload,
        audio: opus_frame,
        seq_id: sequence,
        ..WsRequest::default()
    }
    .encode()
}

pub fn encode_control(task_id: &str, event: &str) -> Vec<u8> {
    WsRequest {
        appkey: APP_KEY,
        namespace: "ASR",
        event,
        task_id,
        ..WsRequest::default()
    }
    .encode()
}

/// Accumulates committed VAD segments + active partial hypotheses.
#[derive(Debug, Default)]
pub struct TranscriptAccumulator {
    committed_text: String,
    pub latest_text: String,
}

impl TranscriptAccumulator {
    /// Apply an upstream JSON payload string. Returns `Some(updated_text)` when text changed.
    pub fn apply_payload(&mut self, payload_str: &str) -> Option<String> {
        let body: serde_json::Value = serde_json::from_str(payload_str).ok()?;
        let first = body.get("results")?.as_array()?.first()?.as_object()?;
        let text = first.get("text").and_then(|v| v.as_str())?.trim();
        if text.is_empty() {
            return None;
        }
        let is_vad_finished = first
            .get("is_vad_finished")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let total = format!("{}{}", self.committed_text, text);
        let changed = if total != self.latest_text {
            self.latest_text = total.clone();
            Some(total)
        } else {
            None
        };
        if is_vad_finished {
            self.committed_text.push_str(text);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulator_merges_vad_segments() {
        let mut acc = TranscriptAccumulator::default();
        assert_eq!(
            acc.apply_payload(r#"{"results":[{"text":"你好","is_vad_finished":false}]}"#),
            Some("你好".to_owned())
        );
        assert_eq!(
            acc.apply_payload(r#"{"results":[{"text":"你好","is_vad_finished":false}]}"#),
            None
        );
        assert_eq!(
            acc.apply_payload(r#"{"results":[{"text":"你好，","is_vad_finished":true}]}"#),
            Some("你好，".to_owned())
        );
        assert_eq!(
            acc.apply_payload(r#"{"results":[{"text":"世界。","is_vad_finished":true}]}"#),
            Some("你好，世界。".to_owned())
        );
        assert_eq!(acc.latest_text, "你好，世界。");
    }
}
