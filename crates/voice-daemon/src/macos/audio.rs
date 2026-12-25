//! Microphone capture on macOS via CoreAudio `HALOutput` in 16 kHz mono s16le.

use crate::audio::{AudioSource, AUDIO_SAMPLE_RATE};
use std::ffi::c_void;
use std::io;

const LIVE_READ_TIMEOUT_MS: i32 = 50;

unsafe extern "C" {
    fn lynx_macos_microphone_status() -> i32;
    fn lynx_macos_microphone_request() -> i32;
    fn lynx_macos_audio_new() -> *mut c_void;
    fn lynx_macos_audio_start(handle: *mut c_void) -> i32;
    fn lynx_macos_audio_sample_rate(handle: *mut c_void) -> i32;
    fn lynx_macos_audio_read(
        handle: *mut c_void,
        out: *mut i16,
        max_samples: usize,
        timeout_ms: i32,
    ) -> i64;
    fn lynx_macos_audio_free(handle: *mut c_void);
}

/// Requests microphone access and returns whether it is granted.
pub fn request_microphone_access() -> bool {
    // SAFETY: asks the system for TCC microphone permission; no pointers involved.
    unsafe { lynx_macos_microphone_request() == 1 }
}

/// Current TCC microphone authorization: `1` granted, `0` denied, `-1` undecided.
pub fn microphone_status() -> i32 {
    // SAFETY: queries AVFoundation authorization status only.
    unsafe { lynx_macos_microphone_status() }
}

pub struct MacAudioSource {
    handle: *mut c_void,
    resampler: Option<LinearResampler>,
}

struct LinearResampler {
    step: f64,
    pending: Vec<i16>,
    next_pos: f64,
}

impl LinearResampler {
    fn new(source_rate: u32) -> Self {
        Self {
            step: f64::from(source_rate) / f64::from(AUDIO_SAMPLE_RATE),
            pending: Vec::new(),
            next_pos: 0.0,
        }
    }

    fn process(&mut self, input: &[i16], out: &mut [i16]) -> usize {
        self.pending.extend_from_slice(input);
        let mut filled = 0usize;
        while filled < out.len() {
            let idx = self.next_pos.floor() as usize;
            let Some(&next) = self.pending.get(idx + 1) else {
                break;
            };
            let prev = self.pending[idx];
            let frac = self.next_pos - idx as f64;
            let sample = f64::from(prev) + (f64::from(next) - f64::from(prev)) * frac;
            out[filled] = sample.round() as i16;
            filled += 1;
            self.next_pos += self.step;
        }
        if !self.pending.is_empty() {
            let max_drop = self.pending.len().saturating_sub(1);
            let drop_n = (self.next_pos.floor() as usize).min(max_drop);
            if drop_n > 0 {
                self.pending.drain(..drop_n);
                self.next_pos -= drop_n as f64;
            }
        }
        filled
    }
}

// SAFETY: all mutable state behind `handle` is guarded by a mutex in native code;
// the source is owned and read by a single daemon worker thread.
unsafe impl Send for MacAudioSource {}

impl MacAudioSource {
    pub fn start() -> io::Result<Self> {
        // SAFETY: allocates a fresh native audio context; null is checked below.
        let handle = unsafe { lynx_macos_audio_new() };
        if handle.is_null() {
            return Err(io::Error::other("failed to allocate audio context"));
        }
        // SAFETY: `handle` is a valid live context owned by this function.
        let rc = unsafe { lynx_macos_audio_start(handle) };
        if rc != 0 {
            // SAFETY: releasing the context allocated above.
            unsafe { lynx_macos_audio_free(handle) };
            return Err(match rc {
                -2 => io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "microphone access was not granted",
                ),
                code => io::Error::other(format!("failed to start audio capture ({code})")),
            });
        }
        // SAFETY: `handle` is a live started audio context.
        let source_rate = unsafe { lynx_macos_audio_sample_rate(handle) };
        if source_rate <= 0 {
            // SAFETY: releasing the context allocated above.
            unsafe { lynx_macos_audio_free(handle) };
            return Err(io::Error::other("failed to query input sample rate"));
        }
        Ok(Self {
            handle,
            resampler: (source_rate as u32 != AUDIO_SAMPLE_RATE)
                .then(|| LinearResampler::new(source_rate as u32)),
        })
    }

    fn read_native(handle: *mut c_void, out: &mut [i16]) -> io::Result<usize> {
        // SAFETY: `handle` is live and `out` is valid writable storage.
        let n = unsafe {
            lynx_macos_audio_read(handle, out.as_mut_ptr(), out.len(), LIVE_READ_TIMEOUT_MS)
        };
        match n {
            -2 => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "audio read timed out",
            )),
            n if n < 0 => Err(io::Error::other(format!("audio read failed ({n})"))),
            n => Ok(n as usize),
        }
    }
}

impl AudioSource for MacAudioSource {
    fn sample_rate(&self) -> u32 {
        AUDIO_SAMPLE_RATE
    }

    fn read_chunk(&mut self, buf: &mut [i16]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let Some(resampler) = self.resampler.as_mut() else {
            return Self::read_native(self.handle, buf);
        };

        let mut raw = [0i16; 2048];
        loop {
            let filled = resampler.process(&[], buf);
            if filled > 0 {
                return Ok(filled);
            }
            let n = match Self::read_native(self.handle, &mut raw) {
                Err(err) if err.kind() == io::ErrorKind::TimedOut => return Err(err),
                other => other?,
            };
            if n == 0 {
                return Ok(0);
            }
            let filled = resampler.process(&raw[..n], buf);
            if filled > 0 {
                return Ok(filled);
            }
        }
    }
}

impl Drop for MacAudioSource {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: stops the audio unit and frees the context exactly once.
            unsafe { lynx_macos_audio_free(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_context_allocates_and_microphone_status_is_valid() {
        let status = microphone_status();
        assert!((-1..=1).contains(&status));
        // SAFETY: fresh native allocation; released immediately below.
        let handle = unsafe { lynx_macos_audio_new() };
        assert!(!handle.is_null());
        // SAFETY: handle was allocated by `lynx_macos_audio_new`.
        unsafe { lynx_macos_audio_free(handle) };
    }

    #[test]
    fn resampler_converts_48khz_to_16khz_at_realtime_rate() {
        let mut resampler = LinearResampler::new(48_000);
        let input: Vec<i16> = (0..48_000).map(|i| (i % 1000) as i16).collect();
        let mut output = Vec::new();
        let mut buf = [0i16; 320];
        for chunk in input.chunks(512) {
            let n = resampler.process(chunk, &mut buf);
            output.extend_from_slice(&buf[..n]);
        }
        // Flush any fractional tail with silence.
        let n = resampler.process(&[0i16; 8], &mut buf);
        output.extend_from_slice(&buf[..n]);
        assert!(
            (15_990..=16_020).contains(&output.len()),
            "expected ~16000 samples, got {}",
            output.len()
        );
        assert_eq!(output[0], 0);
        assert_eq!(output[1], 3);
        assert_eq!(output[300], 900);
    }
}
