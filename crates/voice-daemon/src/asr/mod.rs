//! Streaming ASR engine contract, capability metadata, and registry.
//!
//! New backends (cloud streaming APIs, local models, or test doubles) only need
//! to implement [`AsrEngine`] and register themselves into [`EngineRegistry`].

pub mod doubao;
pub mod mock;

use crate::protocol::FinalMetrics;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

/// Default PCM sample rate (mono `i16` LE) expected across engines.
pub const DEFAULT_SAMPLE_RATE: u32 = 16_000;

/// Static capability flags advertised by an [`AsrEngine`].
///
/// The daemon, CLI, and UI can inspect these flags instead of branching on
/// engine-specific names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EngineCapabilities {
    /// Emits incremental [`PartialUpdate`] hypotheses while audio streams in.
    pub streaming_partials: bool,
    /// Supports multi-pass contextual rewrite (e.g. pass-1 interim + pass-2 final).
    pub twopass: bool,
    /// Honors [`SessionOptions::hotwords`] natively during recognition.
    pub hotwords: bool,
    /// Runs locally without requiring network connectivity.
    pub offline: bool,
}

/// Public summary of a registered engine for discovery / status responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub id: String,
    pub display_name: String,
    pub available: bool,
    pub resident: bool,
    pub capabilities: EngineCapabilities,
}

/// Per-session options passed to [`AsrEngine::start_session`].
#[derive(Debug, Clone)]
pub struct SessionOptions {
    /// Whether the engine may apply multi-pass contextual rewrite.
    pub allow_twopass: bool,
    /// Input PCM sample rate in Hz (mono `i16`).
    pub sample_rate: u32,
    /// Optional BCP-47 language hint (e.g. `"zh-CN"`); `None` lets the engine auto-detect.
    pub language: Option<String>,
    /// Optional user vocabulary / hotwords for engines advertising [`EngineCapabilities::hotwords`].
    pub hotwords: Vec<String>,
    /// Optional deterministic transcript override for replay/test engines (e.g. [`mock::MockEngine`]).
    pub mock_text: Option<String>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            allow_twopass: true,
            sample_rate: DEFAULT_SAMPLE_RATE,
            language: None,
            hotwords: Vec::new(),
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

/// Structured error returned by ASR engines.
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
///
/// Implementations are owned by the daemon's single ASR worker thread and drive
/// a strict per-session lifecycle:
///
/// 1. Optional [`AsrEngine::warmup`] at daemon startup (pre-load models / cache identity).
/// 2. [`AsrEngine::start_session`] — must return promptly so UI feedback is immediate;
///    networked engines should establish connections asynchronously and buffer early PCM.
/// 3. Zero or more [`AsrEngine::push_pcm`] calls with mono `i16` samples.
/// 4. Either [`AsrEngine::finish`] (flush trailing audio and return final transcript)
///    or [`AsrEngine::cancel`] (abort immediately without finalizing).
pub trait AsrEngine: Send {
    /// Canonical engine identifier (lowercase ASCII, e.g. `"doubao"`, `"mock"`).
    fn name(&self) -> &'static str;

    /// Human-readable display label (e.g. `"豆包"`).
    fn display_name(&self) -> &'static str {
        self.name()
    }

    /// Optional aliases accepted when resolving this engine (e.g. `["cloud"]`).
    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    /// Capabilities supported by this engine.
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::default()
    }

    /// Whether the engine's backing runtime/library/config is currently available.
    fn is_available(&self) -> bool {
        true
    }

    /// Whether heavyweight resources (e.g. models or warm sessions) are resident in memory.
    fn is_resident(&self) -> bool {
        false
    }

    /// Prepare reusable resources so the first utterance starts quickly.
    fn warmup(&mut self) -> Result<Duration, AsrError>;

    /// Begin a new utterance session.
    fn start_session(
        &mut self,
        session_id: &str,
        opts: &SessionOptions,
    ) -> Result<SessionStartInfo, AsrError>;

    /// Push mono `i16` PCM samples and return any new streaming partials.
    fn push_pcm(&mut self, samples: &[i16]) -> Result<Vec<PartialUpdate>, AsrError>;

    /// Flush end-of-utterance audio and return the finalized transcript.
    fn finish(&mut self) -> Result<FinalResult, AsrError>;

    /// Abort the active session immediately without finalizing.
    fn cancel(&mut self);
}

/// Name-indexed registry of [`AsrEngine`] implementations.
///
/// Keeps canonical IDs in registration order and supports `take`/`put` so the
/// daemon worker can hold an active engine mutably while still updating its
/// own session state.
#[derive(Default)]
pub struct EngineRegistry {
    slots: Vec<Option<Box<dyn AsrEngine>>>,
    canonical_ids: Vec<&'static str>,
    lookup: HashMap<String, usize>,
}

impl EngineRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an engine by its canonical [`AsrEngine::name`] and [`AsrEngine::aliases`].
    ///
    /// Re-registering an existing canonical name replaces its slot in place instead
    /// of leaving stale entries in `slots` / `canonical_ids`.
    pub fn register(&mut self, engine: Box<dyn AsrEngine>) -> &mut Self {
        let canonical = engine.name();
        let canonical_key = canonical.trim().to_ascii_lowercase();
        let aliases = engine.aliases();
        let idx = if let Some(&existing) = self.lookup.get(&canonical_key) {
            self.slots[existing] = Some(engine);
            self.canonical_ids[existing] = canonical;
            existing
        } else {
            let idx = self.slots.len();
            self.slots.push(Some(engine));
            self.canonical_ids.push(canonical);
            idx
        };
        self.lookup.insert(canonical_key, idx);
        for alias in aliases {
            let key = alias.trim().to_ascii_lowercase();
            self.lookup.insert(key, idx);
        }
        self
    }

    fn slot_index(&self, id: &str) -> Option<usize> {
        self.lookup.get(&id.trim().to_ascii_lowercase()).copied()
    }

    /// Resolve a requested ID or alias to its canonical registered name.
    pub fn resolve_name(&self, id: &str) -> Option<&'static str> {
        let idx = self.slot_index(id)?;
        self.canonical_ids.get(idx).copied()
    }

    /// Canonical IDs of all registered engines in registration order.
    pub fn ids(&self) -> Vec<String> {
        self.canonical_ids
            .iter()
            .map(|id| (*id).to_owned())
            .collect()
    }

    /// Snapshot metadata for all currently idle registered engines.
    pub fn infos(&self) -> Vec<EngineInfo> {
        self.slots
            .iter()
            .filter_map(|slot| {
                let eng = slot.as_deref()?;
                Some(EngineInfo {
                    id: eng.name().to_owned(),
                    display_name: eng.display_name().to_owned(),
                    available: eng.is_available(),
                    resident: eng.is_resident(),
                    capabilities: eng.capabilities(),
                })
            })
            .collect()
    }

    /// Borrow a registered engine mutably by canonical ID or alias.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut (dyn AsrEngine + 'static)> {
        let idx = self.slot_index(id)?;
        match self.slots.get_mut(idx)? {
            Some(engine) => Some(engine.as_mut()),
            None => None,
        }
    }

    /// Temporarily take ownership of an engine slot for an active session.
    pub fn take(&mut self, id: &str) -> Option<Box<dyn AsrEngine>> {
        let idx = self.slot_index(id)?;
        self.slots.get_mut(idx).and_then(Option::take)
    }

    /// Return a previously taken engine back into its slot.
    pub fn put(&mut self, engine: Box<dyn AsrEngine>) {
        if let Some(idx) = self.slot_index(engine.name()) {
            self.slots[idx] = Some(engine);
        }
    }

    /// Whether the named engine is currently resident in memory.
    pub fn is_resident(&self, id: &str) -> bool {
        let Some(idx) = self.slot_index(id) else {
            return false;
        };
        self.slots
            .get(idx)
            .and_then(Option::as_deref)
            .is_some_and(AsrEngine::is_resident)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::mock::MockEngine;

    #[test]
    fn registry_resolves_names_aliases_and_roundtrips_take_put() {
        let mut reg = EngineRegistry::new();
        reg.register(Box::new(MockEngine::default()));

        assert_eq!(reg.ids(), vec!["mock"]);
        assert_eq!(reg.resolve_name("MOCK"), Some("mock"));
        assert_eq!(reg.resolve_name("auto"), None);

        let infos = reg.infos();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].id, "mock");
        assert!(infos[0].capabilities.offline);

        let mut eng = reg.take("mock").expect("mock registered");
        assert!(reg.take("mock").is_none());
        assert!(eng.warmup().is_ok());
        reg.put(eng);
        assert!(reg.get_mut("mock").is_some());
    }
}
