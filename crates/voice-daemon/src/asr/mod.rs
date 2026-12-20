//! Streaming ASR engine trait and shared types.

pub mod cloud_pool;
pub mod mock;
pub mod xasr;

use crate::protocol::FinalMetrics;
use std::fmt;
use std::time::Duration;

/// Default trailing zero-silence padding for `x-asr-960ms` before `InputFinished()`.
///
/// Measured in `asr-bench/REPORT.md` §2.3: calling `SherpaOnnxOnlineStreamInputFinished()`
/// with 0ms trailing silence truncates 1–4 trailing words on 3/4 WAVs; 800ms (12,800 samples)
/// recovers all 4 WAVs (including `写上去` on `3.wav` and `是星期三` on `0.wav`) at ~30ms cost.
pub const DEFAULT_XASR_TAIL_PAD_MS: u32 = 800;
pub const DEFAULT_XASR_TAIL_PAD_SAMPLES: usize = 12_800;

/// Per-session options passed to [`AsrEngine::start_session`].
#[derive(Debug, Clone)]
pub struct SessionOptions {
    pub allow_twopass: bool,
    pub sample_rate: u32,
    /// Trailing silence pad appended on `finish()` for local streaming zipformer models.
    pub tail_pad_ms: u32,
    /// Optional custom final transcript override used by [`mock::MockEngine`].
    pub mock_text: Option<String>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            allow_twopass: true,
            sample_rate: 16_000,
            tail_pad_ms: DEFAULT_XASR_TAIL_PAD_MS,
            mock_text: None,
        }
    }
}

/// Metadata returned when a session starts.
#[derive(Debug, Clone)]
pub struct SessionStartInfo {
    pub engine: &'static str,
    pub cold_start_ms: f64,
    pub reused_resident: bool,
}

/// Streaming incremental hypothesis update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialUpdate {
    pub pass: u8,
    pub text: String,
}

/// Final transcript and latency telemetry returned by [`AsrEngine::finish`].
#[derive(Debug, Clone)]
pub struct FinalResult {
    pub engine: &'static str,
    pub pass: u8,
    pub text: String,
    pub metrics: FinalMetrics,
}

/// Error returned by ASR engines.
#[derive(Debug, Clone)]
pub struct AsrError {
    pub code: &'static str,
    pub message: String,
}

impl AsrError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for AsrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for AsrError {}

/// Unified streaming ASR engine interface.
pub trait AsrEngine: Send {
    fn name(&self) -> &'static str;

    /// Pre-load models or establish warm state so subsequent sessions start in `<5ms`.
    fn warmup(&mut self) -> Result<Duration, AsrError>;

    /// Begin a new utterance session.
    fn start_session(
        &mut self,
        session_id: &str,
        opts: &SessionOptions,
    ) -> Result<SessionStartInfo, AsrError>;

    /// Push mono `i16` PCM samples (16kHz) and return any new streaming partials.
    fn push_pcm(&mut self, samples: &[i16]) -> Result<Vec<PartialUpdate>, AsrError>;

    /// Flush end-of-utterance audio (including tail pad where required) and finalize.
    fn finish(&mut self) -> Result<FinalResult, AsrError>;

    /// Abort the active session immediately without finalizing.
    fn cancel(&mut self);
}
