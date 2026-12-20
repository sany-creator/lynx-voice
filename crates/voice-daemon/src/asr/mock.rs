//! Deterministic low-latency mock ASR engine with realistic two-pass `2.wav` timeline.

use super::{AsrEngine, AsrError, FinalResult, PartialUpdate, SessionOptions, SessionStartInfo};
use crate::protocol::FinalMetrics;
use std::time::{Duration, Instant};

/// Representative pass-1 partial progression from `2.wav` (`asr-bench/REPORT.md` §2.5).
const DEFAULT_PASS1_STEPS: &[(u64, &str)] = &[
    (960, "就是"),
    (1_920, "就是平凡的"),
    (2_880, "就是平凡的啊"),
    (3_840, "就是平凡的啊，不认识，记下来。frequently 平凡的"),
];

/// Representative pass-2 rewrite from `2.wav` (`asr-bench/REPORT.md` §2.5).
const DEFAULT_PASS2_FINAL: &str = "这个是频繁的啊，不认识记下来，frequently，频繁的。";

struct ActiveMockSession {
    allow_twopass: bool,
    sample_rate: u32,
    samples_fed: usize,
    emitted_steps: usize,
    steps: Vec<(u64, String)>,
    final_text: String,
    cold_start_ms: f64,
    first_audio_at: Option<Instant>,
    ttfp_ms: Option<f64>,
    last_partial: String,
}

/// Deterministic mock engine for unit tests, UI integration, and offline verification.
#[derive(Default)]
pub struct MockEngine {
    warmed: bool,
    active: Option<ActiveMockSession>,
}

impl MockEngine {
    pub fn new() -> Self {
        Self::default()
    }

    fn build_steps(custom_text: Option<&str>) -> (Vec<(u64, String)>, String) {
        if let Some(text) = custom_text {
            let chars: Vec<char> = text.chars().collect();
            if chars.is_empty() {
                return (Vec::new(), String::new());
            }
            let buckets = chars.len().min(4);
            let mut steps = Vec::with_capacity(buckets);
            for idx in 1..=buckets {
                let end = (chars.len() * idx).div_ceil(buckets);
                let partial: String = chars[..end].iter().collect();
                let at_ms = (idx as u64) * 400;
                steps.push((at_ms, partial));
            }
            return (steps, text.to_string());
        }

        let steps = DEFAULT_PASS1_STEPS
            .iter()
            .map(|(ms, txt)| (*ms, (*txt).to_string()))
            .collect();
        (steps, DEFAULT_PASS2_FINAL.to_string())
    }
}

impl AsrEngine for MockEngine {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn display_name(&self) -> &'static str {
        "Mock"
    }

    fn capabilities(&self) -> super::EngineCapabilities {
        super::EngineCapabilities {
            streaming_partials: true,
            twopass: true,
            hotwords: false,
            offline: true,
        }
    }

    fn warmup(&mut self) -> Result<Duration, AsrError> {
        let t0 = Instant::now();
        self.warmed = true;
        Ok(t0.elapsed())
    }

    fn start_session(
        &mut self,
        _session_id: &str,
        opts: &SessionOptions,
    ) -> Result<SessionStartInfo, AsrError> {
        let t0 = Instant::now();
        let reused_resident = self.warmed;
        self.warmed = true;
        let (steps, final_text) = Self::build_steps(opts.mock_text.as_deref());
        let cold_start_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.active = Some(ActiveMockSession {
            allow_twopass: opts.allow_twopass,
            sample_rate: opts.sample_rate.max(1),
            samples_fed: 0,
            emitted_steps: 0,
            steps,
            final_text,
            cold_start_ms,
            first_audio_at: None,
            ttfp_ms: None,
            last_partial: String::new(),
        });
        Ok(SessionStartInfo {
            engine: "mock",
            cold_start_ms,
            reused_resident,
        })
    }

    fn push_pcm(&mut self, samples: &[i16]) -> Result<Vec<PartialUpdate>, AsrError> {
        let session = self
            .active
            .as_mut()
            .ok_or_else(|| AsrError::new("no_session", "mock session not started"))?;
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        let first_at = *session.first_audio_at.get_or_insert_with(Instant::now);
        session.samples_fed += samples.len();
        let audio_ms = (session.samples_fed as u64 * 1000) / session.sample_rate as u64;

        let mut updates = Vec::new();
        while session.emitted_steps < session.steps.len() {
            let (trigger_ms, ref text) = session.steps[session.emitted_steps];
            if audio_ms < trigger_ms {
                break;
            }
            session.emitted_steps += 1;
            if *text != session.last_partial {
                session.last_partial = text.clone();
                if session.ttfp_ms.is_none() {
                    session.ttfp_ms = Some(first_at.elapsed().as_secs_f64() * 1000.0);
                }
                updates.push(PartialUpdate {
                    pass: 1,
                    text: text.clone(),
                });
            }
        }
        Ok(updates)
    }

    fn finish(&mut self) -> Result<FinalResult, AsrError> {
        let t_finish = Instant::now();
        let session = self
            .active
            .take()
            .ok_or_else(|| AsrError::new("no_session", "mock session not started"))?;
        let audio_dur_ms = session.samples_fed as f64 * 1000.0 / session.sample_rate as f64;
        let (pass, text) = if session.allow_twopass {
            (2u8, session.final_text)
        } else {
            let p1 = if session.last_partial.is_empty() {
                session
                    .steps
                    .last()
                    .map(|(_, s)| s.clone())
                    .unwrap_or(session.final_text)
            } else {
                session.last_partial
            };
            (1u8, p1)
        };
        let end_to_final_ms = t_finish.elapsed().as_secs_f64() * 1000.0;
        Ok(FinalResult {
            engine: "mock",
            pass,
            text,
            metrics: FinalMetrics {
                cold_start_ms: session.cold_start_ms,
                ttfp_ms: session.ttfp_ms.unwrap_or(0.0),
                end_to_final_ms,
                audio_dur_ms,
                rtf: Some(if audio_dur_ms > 0.0 {
                    end_to_final_ms / audio_dur_ms
                } else {
                    0.0
                }),
            },
        })
    }

    fn cancel(&mut self) {
        self.active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_emits_two_pass_2wav_timeline() {
        let mut engine = MockEngine::new();
        engine.warmup().unwrap();
        let start = engine
            .start_session("m1", &SessionOptions::default())
            .unwrap();
        assert!(start.reused_resident);

        let mut partials = Vec::new();
        let chunk = vec![500i16; 320]; // 20ms @ 16kHz
        for _ in 0..235 {
            // 4.7s
            for u in engine.push_pcm(&chunk).unwrap() {
                partials.push(u);
            }
        }
        assert_eq!(partials.len(), 4);
        assert_eq!(partials[0].pass, 1);
        assert_eq!(partials[0].text, "就是");
        assert!(partials[3].text.contains("平凡的"));

        let fin = engine.finish().unwrap();
        assert_eq!(fin.engine, "mock");
        assert_eq!(fin.pass, 2);
        assert_eq!(
            fin.text,
            "这个是频繁的啊，不认识记下来，frequently，频繁的。"
        );
        assert!((fin.metrics.audio_dur_ms - 4700.0).abs() < 1.0);
    }

    #[test]
    fn mock_respects_custom_text_and_disable_twopass() {
        let mut engine = MockEngine::new();
        let opts = SessionOptions {
            allow_twopass: false,
            mock_text: Some("你好世界".into()),
            ..SessionOptions::default()
        };
        engine.start_session("m2", &opts).unwrap();
        let partials = engine.push_pcm(&vec![0i16; 16_000]).unwrap();
        assert!(!partials.is_empty());
        let fin = engine.finish().unwrap();
        assert_eq!(fin.pass, 1);
        assert!(fin.text.starts_with("你"));
    }
}
