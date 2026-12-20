//! Lock-free SPSC ring buffer and 2-second pre-roll circular buffer for 16kHz mono PCM (`i16`).

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Canonical ASR sample rate (Hz).
pub const SAMPLE_RATE_16K: usize = 16_000;

/// Default pre-roll duration: 2 seconds of 16kHz mono PCM (`i16`).
pub const DEFAULT_PREROLL_SAMPLES: usize = SAMPLE_RATE_16K * 2;

/// Bounded wait-free single-producer / single-consumer ring buffer for `i16` samples.
///
/// Uses acquire/release atomic head/tail indices over a fixed-capacity heap allocation
/// so the audio capture thread never allocates or blocks on a mutex.
pub struct SpscRingBuffer {
    inner: Arc<SpscInner>,
}

struct SpscInner {
    buf: UnsafeCell<Box<[i16]>>,
    /// Allocated slot count (`capacity + 1` to distinguish full from empty).
    slots: usize,
    head: AtomicUsize, // written by consumer
    tail: AtomicUsize, // written by producer
}

// SAFETY: Access to `buf` slots is strictly partitioned by `head` (consumer)
// and `tail` (producer) with Acquire/Release ordering.
unsafe impl Send for SpscInner {}
unsafe impl Sync for SpscInner {}

/// Producer handle for [`SpscRingBuffer`].
pub struct RingProducer {
    inner: Arc<SpscInner>,
}

/// Consumer handle for [`SpscRingBuffer`].
pub struct RingConsumer {
    inner: Arc<SpscInner>,
}

impl SpscRingBuffer {
    /// Create a ring buffer capable of storing up to `capacity` samples.
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(capacity > 0, "ring buffer capacity must be > 0");
        let slots = capacity.checked_add(1).expect("capacity overflow");
        Self {
            inner: Arc::new(SpscInner {
                buf: UnsafeCell::new(vec![0i16; slots].into_boxed_slice()),
                slots,
                head: AtomicUsize::new(0),
                tail: AtomicUsize::new(0),
            }),
        }
    }

    /// Create a 2-second (32,000-sample) ring buffer at 16kHz mono.
    pub fn new_preroll_2s() -> Self {
        Self::with_capacity(DEFAULT_PREROLL_SAMPLES)
    }

    /// Split into single-producer and single-consumer handles.
    pub fn split(self) -> (RingProducer, RingConsumer) {
        (
            RingProducer {
                inner: Arc::clone(&self.inner),
            },
            RingConsumer { inner: self.inner },
        )
    }

    /// Usable sample capacity.
    pub fn capacity(&self) -> usize {
        self.inner.slots - 1
    }
}

impl RingProducer {
    /// Usable capacity in samples.
    pub fn capacity(&self) -> usize {
        self.inner.slots - 1
    }

    /// Number of free slots available to write.
    pub fn free_len(&self) -> usize {
        let head = self.inner.head.load(Ordering::Acquire);
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let used = (tail + self.inner.slots - head) % self.inner.slots;
        self.capacity() - used
    }

    /// Push as many samples from `src` as fit without blocking.
    ///
    /// Returns the number of samples actually written.
    pub fn push_slice(&mut self, src: &[i16]) -> usize {
        if src.is_empty() {
            return 0;
        }
        let slots = self.inner.slots;
        let head = self.inner.head.load(Ordering::Acquire);
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let used = (tail + slots - head) % slots;
        let free = (slots - 1) - used;
        let to_write = src.len().min(free);
        if to_write == 0 {
            return 0;
        }

        // SAFETY: Only the producer mutates slots in `[tail, tail + to_write) mod slots`,
        // which are disjoint from the consumer's `[head, tail)` range.
        let buf = unsafe { &mut *self.inner.buf.get() };
        let first = to_write.min(slots - tail);
        buf[tail..tail + first].copy_from_slice(&src[..first]);
        let second = to_write - first;
        if second > 0 {
            buf[..second].copy_from_slice(&src[first..to_write]);
        }

        let next_tail = (tail + to_write) % slots;
        self.inner.tail.store(next_tail, Ordering::Release);
        to_write
    }
}

impl RingConsumer {
    /// Number of readable samples currently buffered.
    pub fn len(&self) -> usize {
        let head = self.inner.head.load(Ordering::Relaxed);
        let tail = self.inner.tail.load(Ordering::Acquire);
        (tail + self.inner.slots - head) % self.inner.slots
    }

    /// Returns `true` if no samples are currently buffered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Pop up to `dst.len()` samples into `dst`, returning the count read.
    pub fn pop_slice(&mut self, dst: &mut [i16]) -> usize {
        if dst.is_empty() {
            return 0;
        }
        let slots = self.inner.slots;
        let head = self.inner.head.load(Ordering::Relaxed);
        let tail = self.inner.tail.load(Ordering::Acquire);
        let avail = (tail + slots - head) % slots;
        let to_read = dst.len().min(avail);
        if to_read == 0 {
            return 0;
        }

        // SAFETY: Only the consumer reads slots in `[head, head + to_read) mod slots`,
        // which are immutable until `head` is advanced via Release store.
        let buf = unsafe { &*self.inner.buf.get() };
        let first = to_read.min(slots - head);
        dst[..first].copy_from_slice(&buf[head..head + first]);
        let second = to_read - first;
        if second > 0 {
            dst[first..to_read].copy_from_slice(&buf[..second]);
        }

        let next_head = (head + to_read) % slots;
        self.inner.head.store(next_head, Ordering::Release);
        to_read
    }

    /// Drain all currently buffered samples into `out`.
    pub fn drain_into(&mut self, out: &mut Vec<i16>) -> usize {
        let avail = self.len();
        if avail == 0 {
            return 0;
        }
        let start = out.len();
        out.resize(start + avail, 0);
        let read = self.pop_slice(&mut out[start..]);
        out.truncate(start + read);
        read
    }
}

/// Fixed-size overwrite-oldest circular buffer for continuous 2-second audio pre-roll.
///
/// Continuously accepts incoming microphone frames while armed and lets the session
/// starter extract the most recent `n` samples in exact chronological order with zero loss.
pub struct PreRollBuffer {
    buf: Box<[i16]>,
    write_pos: usize,
    filled: usize,
    total_written: u64,
}

impl PreRollBuffer {
    /// Create a pre-roll buffer with custom capacity (in samples).
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(capacity > 0, "pre-roll buffer capacity must be > 0");
        Self {
            buf: vec![0i16; capacity].into_boxed_slice(),
            write_pos: 0,
            filled: 0,
            total_written: 0,
        }
    }

    /// Create the standard 2-second pre-roll buffer (32,000 samples @ 16kHz mono).
    pub fn new_2s() -> Self {
        Self::with_capacity(DEFAULT_PREROLL_SAMPLES)
    }

    /// Maximum sample count retained.
    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    /// Number of valid samples currently retained (`<= capacity`).
    pub fn len(&self) -> usize {
        self.filled
    }

    /// Whether no samples have been recorded since creation or `clear()`.
    pub fn is_empty(&self) -> bool {
        self.filled == 0
    }

    /// Monotonic count of all samples written since creation or `clear()`.
    pub fn total_written(&self) -> u64 {
        self.total_written
    }

    /// Clear buffered samples and reset counters.
    pub fn clear(&mut self) {
        self.write_pos = 0;
        self.filled = 0;
        self.total_written = 0;
    }

    /// Append samples, overwriting the oldest samples once capacity is exceeded.
    pub fn push_slice(&mut self, src: &[i16]) {
        if src.is_empty() {
            return;
        }
        let cap = self.buf.len();
        self.total_written = self.total_written.saturating_add(src.len() as u64);

        if src.len() >= cap {
            // Only the trailing `cap` samples remain valid.
            let tail = &src[src.len() - cap..];
            self.buf.copy_from_slice(tail);
            self.write_pos = 0;
            self.filled = cap;
            return;
        }

        let first = src.len().min(cap - self.write_pos);
        self.buf[self.write_pos..self.write_pos + first].copy_from_slice(&src[..first]);
        let second = src.len() - first;
        if second > 0 {
            self.buf[..second].copy_from_slice(&src[first..]);
        }

        self.write_pos = (self.write_pos + src.len()) % cap;
        self.filled = (self.filled + src.len()).min(cap);
    }

    /// Append up to the last `max_samples` retained samples to `out` in chronological order.
    ///
    /// Does not consume or clear the buffer; returns the number of samples appended.
    pub fn extract_last(&self, out: &mut Vec<i16>, max_samples: usize) -> usize {
        let count = self.filled.min(max_samples);
        if count == 0 {
            return 0;
        }
        let cap = self.buf.len();
        let start = (self.write_pos + cap - count) % cap;
        let first = count.min(cap - start);
        out.extend_from_slice(&self.buf[start..start + first]);
        let second = count - first;
        if second > 0 {
            out.extend_from_slice(&self.buf[..second]);
        }
        count
    }

    /// Append all currently retained samples to `out` in chronological order.
    pub fn extract_all(&self, out: &mut Vec<i16>) -> usize {
        self.extract_last(out, self.filled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn preroll_2s_capacity_and_wrap_around() {
        let mut ring = PreRollBuffer::new_2s();
        assert_eq!(ring.capacity(), 32_000);
        assert!(ring.is_empty());

        // Write 1.5s then another 1.5s -> total 3s, only last 2s retained.
        let total = 48_000i32;
        let part1: Vec<i16> = (0..24_000).map(|i| (i % 10_000) as i16).collect();
        let part2: Vec<i16> = (24_000..total).map(|i| (i % 10_000) as i16).collect();
        ring.push_slice(&part1);
        assert_eq!(ring.len(), 24_000);
        ring.push_slice(&part2);
        assert_eq!(ring.len(), 32_000);
        assert_eq!(ring.total_written(), 48_000);

        let mut all = Vec::new();
        let n = ring.extract_all(&mut all);
        assert_eq!(n, 32_000);
        let expected: Vec<i16> = (16_000..total).map(|i| (i % 10_000) as i16).collect();
        assert_eq!(all, expected);

        // Extract last 300ms (4,800 samples) across the wrap boundary.
        let mut last = Vec::new();
        let n_last = ring.extract_last(&mut last, 4_800);
        assert_eq!(n_last, 4_800);
        assert_eq!(last, expected[expected.len() - 4_800..]);
    }

    #[test]
    fn preroll_push_larger_than_capacity() {
        let mut ring = PreRollBuffer::with_capacity(8);
        let data: Vec<i16> = (0..25).collect();
        ring.push_slice(&data);
        assert_eq!(ring.len(), 8);
        assert_eq!(ring.total_written(), 25);

        let mut out = Vec::new();
        ring.extract_all(&mut out);
        assert_eq!(out, vec![17, 18, 19, 20, 21, 22, 23, 24]);
    }

    #[test]
    fn spsc_wrap_around_and_full_boundary() {
        let rb = SpscRingBuffer::with_capacity(8);
        let (mut prod, mut cons) = rb.split();

        assert_eq!(prod.push_slice(&[1, 2, 3, 4, 5]), 5);
        assert_eq!(prod.free_len(), 3);
        assert_eq!(cons.len(), 5);

        let mut tmp = [0i16; 3];
        assert_eq!(cons.pop_slice(&mut tmp), 3);
        assert_eq!(tmp, [1, 2, 3]);
        assert_eq!(prod.free_len(), 6);

        // Wrap around write that exceeds free space.
        assert_eq!(prod.push_slice(&[6, 7, 8, 9, 10, 11, 99, 100]), 6);
        assert_eq!(prod.free_len(), 0);
        assert_eq!(prod.push_slice(&[123]), 0);

        let mut out = Vec::new();
        assert_eq!(cons.drain_into(&mut out), 8);
        assert_eq!(out, vec![4, 5, 6, 7, 8, 9, 10, 11]);
        assert!(cons.is_empty());
    }

    #[test]
    fn spsc_threaded_zero_loss() {
        let rb = SpscRingBuffer::with_capacity(1024);
        let (mut prod, mut cons) = rb.split();
        let total_samples: usize = 100_000;

        let producer = thread::spawn(move || {
            let mut sent = 0usize;
            let mut chunk = [0i16; 320]; // 20ms frame
            while sent < total_samples {
                let n = (total_samples - sent).min(chunk.len());
                for (i, slot) in chunk[..n].iter_mut().enumerate() {
                    *slot = ((sent + i) % 30_000) as i16;
                }
                let mut off = 0;
                while off < n {
                    let w = prod.push_slice(&chunk[off..n]);
                    if w == 0 {
                        thread::yield_now();
                    } else {
                        off += w;
                    }
                }
                sent += n;
            }
        });

        let mut received = Vec::with_capacity(total_samples);
        let mut buf = [0i16; 257]; // deliberately unaligned read size
        while received.len() < total_samples {
            let r = cons.pop_slice(&mut buf);
            if r == 0 {
                thread::yield_now();
            } else {
                received.extend_from_slice(&buf[..r]);
            }
        }
        producer.join().unwrap();

        assert_eq!(received.len(), total_samples);
        for (i, &s) in received.iter().enumerate() {
            assert_eq!(s, (i % 30_000) as i16, "mismatch at sample {i}");
        }
    }
}
