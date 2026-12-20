//! Shared PCM metering and recording lifecycle. Drivers own device I/O;
//! callers pass elapsed monotonic time so no clock or thread is required here.
use std::time::Duration;

/// Target audio sample rate expected by ASR engines.
pub const AUDIO_SAMPLE_RATE: u32 = 16_000;

/// RMS energy threshold (normalized to `0.0..=1.0`, matching `300.0 / 32768.0` in `REPORT.md`).
pub const ENERGY_VAD_THRESHOLD: f32 = 300.0 / 32_768.0;

/// Compute normalized RMS amplitude (`0.0..=1.0`) for a slice of `i16` samples.
pub fn rms_normalized(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let x = s as f64 / 32_768.0;
            x * x
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Simple energy VAD predicate for `audio_level` telemetry.
pub fn is_energy_speech(rms: f32) -> bool {
    rms >= ENERGY_VAD_THRESHOLD
}

/// Minimum live utterance duration (180ms @ 16kHz = 2,880 samples) before stop commits.
const MIN_UTTERANCE_SAMPLES: usize = (AUDIO_SAMPLE_RATE as usize * 180) / 1000;
/// Hard safety cap for a single utterance (60 seconds).
const MAX_UTTERANCE_MS: u64 = 60_000;
/// Cancel live session if zero PCM bytes arrive within 3 seconds.
const DEAD_MIC_TIMEOUT_MS: u64 = 3_000;

const STOP_DRAIN_MS: u64 = 220;

#[derive(Debug, Clone, Copy)]
pub struct SessionPolicy {
    pub(crate) is_live: bool,
    pub(crate) min_utterance_samples: usize,
    pub(crate) max_utterance_duration: Duration,
    pub(crate) dead_mic_timeout: Duration,
    pub(crate) stop_drain: Duration,
}

impl SessionPolicy {
    pub fn live() -> Self {
        Self {
            is_live: true,
            min_utterance_samples: MIN_UTTERANCE_SAMPLES,
            max_utterance_duration: Duration::from_millis(MAX_UTTERANCE_MS),
            dead_mic_timeout: Duration::from_millis(DEAD_MIC_TIMEOUT_MS),
            stop_drain: Duration::from_millis(STOP_DRAIN_MS),
        }
    }

    pub fn replay() -> Self {
        Self {
            is_live: false,
            min_utterance_samples: 0,
            max_utterance_duration: Duration::from_millis(MAX_UTTERANCE_MS),
            dead_mic_timeout: Duration::MAX,
            stop_drain: Duration::ZERO,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Continue,
    Stop,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Read,
    Stopped,
    Cancelled,
    TooShort,
    NoAudio,
    Limit,
}

pub struct Capture {
    policy: SessionPolicy,
    sample_rate: u32,
    samples: usize,
    drain_until: Option<Duration>,
}

impl Capture {
    pub fn new(policy: SessionPolicy, sample_rate: u32) -> Self {
        Self {
            policy,
            sample_rate: sample_rate.max(1),
            samples: 0,
            drain_until: None,
        }
    }

    pub fn record(&mut self, count: usize) {
        self.samples = self.samples.saturating_add(count);
    }

    pub fn duration_ms(&self) -> f64 {
        self.samples as f64 * 1000.0 / f64::from(self.sample_rate)
    }

    pub fn minimum_reached(&self) -> bool {
        self.samples >= self.policy.min_utterance_samples
    }

    /// Stop starts one bounded drain. Cancellation, including loss of the
    /// destination, always takes priority over the drain and finalization.
    pub fn poll(&mut self, control: Control, elapsed: Duration) -> Decision {
        if control == Control::Cancel {
            return Decision::Cancelled;
        }
        if control == Control::Stop && self.drain_until.is_none() {
            if !self.minimum_reached() {
                return Decision::TooShort;
            }
            self.drain_until = Some(elapsed.saturating_add(self.policy.stop_drain));
        }
        if self.drain_until.is_some_and(|end| elapsed >= end) {
            return Decision::Stopped;
        }
        if self.policy.is_live && self.samples == 0 && elapsed >= self.policy.dead_mic_timeout {
            return Decision::NoAudio;
        }
        let limit = self.policy.max_utterance_duration;
        if elapsed >= limit
            || (self.policy.is_live && self.duration_ms() >= limit.as_secs_f64() * 1000.0)
        {
            return Decision::Limit;
        }
        Decision::Read
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Control::*;
    use Decision::*;

    fn live(samples: usize) -> Capture {
        let mut capture = Capture::new(SessionPolicy::live(), AUDIO_SAMPLE_RATE);
        capture.record(samples);
        capture
    }

    #[test]
    fn short_press_depends_on_samples_not_scheduler_delay() {
        assert_eq!(live(2879).poll(Stop, Duration::from_secs(1)), TooShort);
        assert_eq!(live(2880).poll(Stop, Duration::from_millis(180)), Read);
    }

    #[test]
    fn drain_deadline_is_latched_and_cancel_wins() {
        let mut c = live(3200);
        assert_eq!(c.poll(Stop, Duration::from_millis(200)), Read);
        assert_eq!(c.poll(Stop, Duration::from_millis(419)), Read);
        assert_eq!(c.poll(Continue, Duration::from_millis(420)), Stopped);
        let mut interrupted = live(3200);
        assert_eq!(interrupted.poll(Stop, Duration::from_millis(200)), Read);
        assert_eq!(
            interrupted.poll(Cancel, Duration::from_millis(420)),
            Cancelled
        );
    }

    #[test]
    fn silence_is_not_a_missing_device() {
        assert_eq!(live(0).poll(Continue, Duration::from_millis(2999)), Read);
        assert_eq!(live(0).poll(Continue, Duration::from_secs(3)), NoAudio);
        assert_eq!(live(320).poll(Continue, Duration::from_secs(3)), Read);
        assert!(!is_energy_speech(rms_normalized(&[0; 320])));
        assert!(is_energy_speech(rms_normalized(&[300; 320])));
    }

    #[test]
    fn both_wall_clock_and_captured_audio_stop_a_live_session() {
        assert_eq!(live(3200).poll(Continue, Duration::from_secs(60)), Limit);
        assert_eq!(live(960000).poll(Continue, Duration::from_secs(1)), Limit);
    }

    #[test]
    fn replay_does_not_wait_for_a_device_or_drain_a_live_tail() {
        let mut c = Capture::new(SessionPolicy::replay(), AUDIO_SAMPLE_RATE);
        assert_eq!(c.poll(Continue, Duration::from_secs(4)), Read);
        c.record(1);
        assert_eq!(c.poll(Stop, Duration::from_secs(4)), Stopped);
    }
}
