//! Audio input sources: 16kHz mono s16le WAV loader/pacer and PipeWire `pw-record` wrapper.

use std::fs::File;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Target audio sample rate expected by `x-asr-960ms` and `silero_vad`.
pub const AUDIO_SAMPLE_RATE: u32 = 16_000;

/// Poll timeout for live PipeWire reads so session control/watchdogs wake promptly.
pub const PIPEWIRE_POLL_TIMEOUT_MS: i32 = 50;

/// RMS energy threshold (normalized to `0.0..=1.0`, matching `300.0 / 32768.0` in `REPORT.md`).
pub const ENERGY_VAD_THRESHOLD: f32 = 300.0 / 32_768.0;

/// Generic mono `i16` PCM audio source.
pub trait AudioSource: Send {
    fn sample_rate(&self) -> u32;

    /// Read the next chunk of PCM samples into `buf`. Returns `0` on EOF.
    fn read_chunk(&mut self, buf: &mut [i16]) -> io::Result<usize>;
}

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

/// Loaded 16kHz mono s16le WAV audio buffer.
#[derive(Debug, Clone)]
pub struct WavData {
    pub sample_rate: u32,
    pub samples: Vec<i16>,
}

impl WavData {
    /// Load a RIFF/WAVE file containing 16kHz mono 16-bit signed linear PCM.
    ///
    /// Properly walks RIFF subchunks so extra metadata chunks (`LIST`, `INFO`, `JUNK`)
    /// are skipped safely.
    pub fn load_pcm16_mono_16k(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut file = File::open(path.as_ref())?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Self::parse_pcm16_mono_16k(&bytes)
    }

    /// Parse RIFF/WAVE bytes into 16kHz mono `i16` samples.
    pub fn parse_pcm16_mono_16k(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a RIFF/WAVE file",
            ));
        }

        let mut offset = 12usize;
        let mut fmt_seen = false;
        let mut audio_format = 0u16;
        let mut channels = 0u16;
        let mut sample_rate = 0u32;
        let mut bits_per_sample = 0u16;
        let mut data_slice: Option<&[u8]> = None;

        while offset + 8 <= bytes.len() {
            let chunk_id = &bytes[offset..offset + 4];
            let chunk_size = u32::from_le_bytes([
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]) as usize;
            let body_start = offset + 8;
            let body_end = body_start.saturating_add(chunk_size).min(bytes.len());
            let body = &bytes[body_start..body_end];

            if chunk_id == b"fmt " {
                if body.len() < 16 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "truncated WAV fmt chunk",
                    ));
                }
                audio_format = u16::from_le_bytes([body[0], body[1]]);
                channels = u16::from_le_bytes([body[2], body[3]]);
                sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                bits_per_sample = u16::from_le_bytes([body[14], body[15]]);
                fmt_seen = true;
            } else if chunk_id == b"data" {
                data_slice = Some(body);
            }

            // Chunks are padded to even byte boundaries.
            let padded = chunk_size + (chunk_size & 1);
            match body_start.checked_add(padded) {
                Some(next) if next > offset => offset = next,
                _ => break,
            }
        }

        if !fmt_seen {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "missing WAV fmt chunk",
            ));
        }
        if audio_format != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported WAV audio format {audio_format} (expected PCM=1)"),
            ));
        }
        if channels != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported WAV channel count {channels} (expected mono=1)"),
            ));
        }
        if bits_per_sample != 16 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported WAV bit depth {bits_per_sample} (expected 16)"),
            ));
        }
        if sample_rate != AUDIO_SAMPLE_RATE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported WAV sample rate {sample_rate}Hz (expected {AUDIO_SAMPLE_RATE}Hz)"
                ),
            ));
        }

        let data = data_slice.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "missing WAV data chunk")
        })?;
        let n_samples = data.len() / 2;
        let mut samples = Vec::with_capacity(n_samples);
        for frame in data.chunks_exact(2) {
            samples.push(i16::from_le_bytes([frame[0], frame[1]]));
        }

        Ok(Self {
            sample_rate,
            samples,
        })
    }

    /// Return a new sample vector with optional leading and trailing zero silence.
    pub fn with_silence_padding(&self, lead_ms: u32, trail_ms: u32) -> Vec<i16> {
        let lead = (self.sample_rate as usize * lead_ms as usize) / 1000;
        let trail = (self.sample_rate as usize * trail_ms as usize) / 1000;
        let mut out = Vec::with_capacity(lead + self.samples.len() + trail);
        out.resize(lead, 0);
        out.extend_from_slice(&self.samples);
        out.resize(out.len() + trail, 0);
        out
    }

    /// Duration in milliseconds.
    pub fn duration_ms(&self) -> f64 {
        self.samples.len() as f64 * 1000.0 / self.sample_rate as f64
    }
}

/// Write a 16kHz mono s16le WAV file (useful for unit tests and tools).
pub fn write_wav_pcm16_mono_16k(path: impl AsRef<Path>, samples: &[i16]) -> io::Result<()> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32 + data_bytes;
    let mut f = File::create(path.as_ref())?;
    f.write_all(b"RIFF")?;
    f.write_all(&riff_size.to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?; // PCM fmt chunk size
    f.write_all(&1u16.to_le_bytes())?; // PCM format
    f.write_all(&1u16.to_le_bytes())?; // mono
    f.write_all(&AUDIO_SAMPLE_RATE.to_le_bytes())?;
    f.write_all(&(AUDIO_SAMPLE_RATE * 2).to_le_bytes())?; // byte rate
    f.write_all(&2u16.to_le_bytes())?; // block align
    f.write_all(&16u16.to_le_bytes())?; // bits per sample
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;
    let mut buf = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    f.write_all(&buf)?;
    Ok(())
}

/// WAV playback source supporting real-time pacing (`pace = 1.0`) and fast-feed (`pace = 0.0`).
pub struct WavSource {
    sample_rate: u32,
    samples: Vec<i16>,
    cursor: usize,
    pace: f64,
    start_instant: Option<Instant>,
    emitted_samples: usize,
}

impl WavSource {
    pub fn new(
        wav: &WavData,
        pace: f64,
        lead_silence_ms: u32,
        trail_silence_ms: u32,
    ) -> Self {
        let samples = if lead_silence_ms == 0 && trail_silence_ms == 0 {
            wav.samples.clone()
        } else {
            wav.with_silence_padding(lead_silence_ms, trail_silence_ms)
        };
        Self {
            sample_rate: wav.sample_rate,
            samples,
            cursor: 0,
            pace: if pace.is_finite() && pace > 0.0 {
                pace
            } else {
                0.0
            },
            start_instant: None,
            emitted_samples: 0,
        }
    }

    /// Total duration of padded audio in milliseconds.
    pub fn total_duration_ms(&self) -> f64 {
        self.samples.len() as f64 * 1000.0 / self.sample_rate as f64
    }
}

impl AudioSource for WavSource {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn read_chunk(&mut self, buf: &mut [i16]) -> io::Result<usize> {
        if self.cursor >= self.samples.len() || buf.is_empty() {
            return Ok(0);
        }
        let start = *self.start_instant.get_or_insert_with(Instant::now);
        let n = buf.len().min(self.samples.len() - self.cursor);
        buf[..n].copy_from_slice(&self.samples[self.cursor..self.cursor + n]);
        self.cursor += n;
        self.emitted_samples += n;

        if self.pace > 0.0 {
            let target_secs =
                (self.emitted_samples as f64 / self.sample_rate as f64) / self.pace;
            let target = start + Duration::from_secs_f64(target_secs);
            let now = Instant::now();
            if target > now {
                thread::sleep(target - now);
            }
        }
        Ok(n)
    }
}

#[cfg(unix)]
fn poll_readable(fd: RawFd, timeout_ms: i32) -> io::Result<bool> {
    const POLLIN: std::ffi::c_short = 0x0001;
    const POLLERR: std::ffi::c_short = 0x0008;
    const POLLHUP: std::ffi::c_short = 0x0010;
    const POLLNVAL: std::ffi::c_short = 0x0020;

    #[repr(C)]
    struct PollFd {
        fd: std::ffi::c_int,
        events: std::ffi::c_short,
        revents: std::ffi::c_short,
    }

    extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: std::ffi::c_int) -> std::ffi::c_int;
    }

    let mut pfd = PollFd {
        fd,
        events: POLLIN,
        revents: 0,
    };
    loop {
        let rc = unsafe { poll(&mut pfd, 1, timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if rc == 0 {
            return Ok(false);
        }
        if (pfd.revents & POLLNVAL) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "invalid audio fd during poll",
            ));
        }
        return Ok((pfd.revents & (POLLIN | POLLERR | POLLHUP)) != 0);
    }
}

#[cfg(unix)]
fn read_pcm_polled<R: Read + AsRawFd>(
    reader: &mut R,
    byte_buf: &mut Vec<u8>,
    leftover_byte: &mut Option<u8>,
    buf: &mut [i16],
    timeout_ms: i32,
) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    let want_bytes = buf.len() * 2;
    if byte_buf.len() < want_bytes {
        byte_buf.resize(want_bytes, 0);
    }
    let slice = &mut byte_buf[..want_bytes];
    let mut filled = 0usize;
    if let Some(b) = leftover_byte.take() {
        slice[0] = b;
        filled = 1;
    }

    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
    let fd = reader.as_raw_fd();

    while filled < want_bytes {
        // Return immediately once we have at least one complete i16 sample to minimize latency.
        if filled >= 2 {
            break;
        }
        let remaining_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(i32::MAX as u128) as i32;
        if !poll_readable(fd, remaining_ms)? {
            if filled == 1 {
                *leftover_byte = Some(slice[0]);
            }
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "audio read timed out",
            ));
        }
        match reader.read(&mut slice[filled..]) {
            Ok(0) => {
                // EOF: drop any trailing unpaired byte.
                if filled == 1 {
                    filled = 0;
                }
                break;
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                if filled == 1 {
                    *leftover_byte = Some(slice[0]);
                }
                return Err(e);
            }
        }
    }

    if filled % 2 == 1 {
        *leftover_byte = Some(slice[filled - 1]);
    }
    let samples = filled / 2;
    for (i, dst) in buf[..samples].iter_mut().enumerate() {
        *dst = i16::from_le_bytes([slice[i * 2], slice[i * 2 + 1]]);
    }
    Ok(samples)
}

/// Live microphone capture via PipeWire `pw-record`.
///
/// Uses `--latency 20ms -P node.latency=960/48000 --rate 16000 --channels 1 --format s16 --raw -`
/// so PipeWire aligns capture quanta cleanly to 20ms frames (320 samples @ 16kHz).
/// Only spawned when live recording is explicitly requested; cleanly killed & reaped on `Drop`.
pub struct PipeWireSource {
    child: Child,
    stdout: ChildStdout,
    byte_buf: Vec<u8>,
    leftover_byte: Option<u8>,
}

impl PipeWireSource {
    pub fn start() -> io::Result<Self> {
        let mut child = Command::new("pw-record")
            .args([
                "--latency",
                "20ms",
                "-P",
                "node.latency=960/48000",
                "--rate",
                "16000",
                "--channels",
                "1",
                "--format",
                "s16",
                "--raw",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;

        let stdout = child.stdout.take().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "pw-record stdout unavailable")
        })?;

        Ok(Self {
            child,
            stdout,
            byte_buf: Vec::new(),
            leftover_byte: None,
        })
    }
}

impl AudioSource for PipeWireSource {
    fn sample_rate(&self) -> u32 {
        AUDIO_SAMPLE_RATE
    }

    fn read_chunk(&mut self, buf: &mut [i16]) -> io::Result<usize> {
        read_pcm_polled(
            &mut self.stdout,
            &mut self.byte_buf,
            &mut self.leftover_byte,
            buf,
            PIPEWIRE_POLL_TIMEOUT_MS,
        )
    }
}

impl Drop for PipeWireSource {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn wav_roundtrip_and_padding() {
        let path = env::temp_dir().join(format!("voice_daemon_wav_test_{}.wav", std::process::id()));
        let orig: Vec<i16> = (0..1600).map(|i| ((i * 37) % 12_000 - 6_000) as i16).collect();
        write_wav_pcm16_mono_16k(&path, &orig).unwrap();
        let loaded = WavData::load_pcm16_mono_16k(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(loaded.sample_rate, 16_000);
        assert_eq!(loaded.samples, orig);
        assert!((loaded.duration_ms() - 100.0).abs() < 0.01);

        let padded = loaded.with_silence_padding(50, 100);
        assert_eq!(padded.len(), 800 + 1600 + 1600);
        assert!(padded[..800].iter().all(|&s| s == 0));
        assert_eq!(&padded[800..2400], orig.as_slice());
        assert!(padded[2400..].iter().all(|&s| s == 0));
    }

    #[test]
    fn wav_skips_extra_metadata_chunk() {
        let mut raw = Vec::new();
        let data_bytes = 8u32;
        let junk_bytes = 5u32; // odd size tests even padding
        let riff_size = 4 + (8 + 16) + (8 + junk_bytes + 1) + (8 + data_bytes);
        raw.extend_from_slice(b"RIFF");
        raw.extend_from_slice(&riff_size.to_le_bytes());
        raw.extend_from_slice(b"WAVE");
        raw.extend_from_slice(b"fmt ");
        raw.extend_from_slice(&16u32.to_le_bytes());
        raw.extend_from_slice(&1u16.to_le_bytes());
        raw.extend_from_slice(&1u16.to_le_bytes());
        raw.extend_from_slice(&16_000u32.to_le_bytes());
        raw.extend_from_slice(&32_000u32.to_le_bytes());
        raw.extend_from_slice(&2u16.to_le_bytes());
        raw.extend_from_slice(&16u16.to_le_bytes());
        raw.extend_from_slice(b"JUNK");
        raw.extend_from_slice(&junk_bytes.to_le_bytes());
        raw.extend_from_slice(b"hello\0");
        raw.extend_from_slice(b"data");
        raw.extend_from_slice(&data_bytes.to_le_bytes());
        for s in [10i16, -20, 30, -40] {
            raw.extend_from_slice(&s.to_le_bytes());
        }

        let wav = WavData::parse_pcm16_mono_16k(&raw).unwrap();
        assert_eq!(wav.samples, vec![10, -20, 30, -40]);
    }

    #[test]
    fn wav_source_fast_feed_reads_all() {
        let wav = WavData {
            sample_rate: 16_000,
            samples: (0..1000).collect(),
        };
        let mut src = WavSource::new(&wav, 0.0, 0, 0);
        let mut out = Vec::new();
        let mut chunk = [0i16; 320];
        loop {
            let n = src.read_chunk(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(out, wav.samples);
    }

    #[test]
    fn rms_and_energy_vad() {
        assert_eq!(rms_normalized(&[]), 0.0);
        assert!(!is_energy_speech(rms_normalized(&[0; 320])));
        assert!(is_energy_speech(rms_normalized(&[1000; 320])));
    }

    #[cfg(unix)]
    #[test]
    fn polled_read_times_out_and_preserves_odd_bytes() {
        use std::os::unix::net::UnixStream;

        let (mut tx, mut rx) = UnixStream::pair().unwrap();
        let mut byte_buf = Vec::new();
        let mut leftover = None;
        let mut out = [0i16; 8];

        let t0 = Instant::now();
        let err = read_pcm_polled(&mut rx, &mut byte_buf, &mut leftover, &mut out, 35)
            .expect_err("empty stream should time out");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(t0.elapsed() >= Duration::from_millis(25));
        assert_eq!(leftover, None);

        // Send 3 bytes: 1 complete sample (0x0201) + 1 trailing byte (0x04).
        tx.write_all(&[0x01, 0x02, 0x04]).unwrap();
        let n = read_pcm_polled(&mut rx, &mut byte_buf, &mut leftover, &mut out, 50).unwrap();
        assert_eq!(n, 1);
        assert_eq!(out[0], i16::from_le_bytes([0x01, 0x02]));
        assert_eq!(leftover, Some(0x04));

        // Send the matching high byte (0x05) for the leftover byte.
        tx.write_all(&[0x05]).unwrap();
        let n = read_pcm_polled(&mut rx, &mut byte_buf, &mut leftover, &mut out, 50).unwrap();
        assert_eq!(n, 1);
        assert_eq!(out[0], i16::from_le_bytes([0x04, 0x05]));
        assert_eq!(leftover, None);

        // Closing writer yields EOF.
        drop(tx);
        let n = read_pcm_polled(&mut rx, &mut byte_buf, &mut leftover, &mut out, 50).unwrap();
        assert_eq!(n, 0);
    }
}
