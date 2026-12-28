//! Audio in (loopback capture), audio out (demo synth), and the analysis that drives visuals.
pub mod analysis;
pub mod capture;
pub mod synth;

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const LEN: usize = 8192;

/// Latest mono samples, written by an audio thread and read once per frame.
pub struct Tap {
    ring: Mutex<Box<[f32; LEN]>>,
    written: AtomicU64,
    pub rate: AtomicU64,
}
impl Default for Tap {
    fn default() -> Self {
        Tap { ring: Mutex::new(Box::new([0.0; LEN])), written: AtomicU64::new(0), rate: AtomicU64::new(48000) }
    }
}
impl Tap {
    /// Pushes interleaved stereo.
    pub fn push(&self, stereo: &[f32]) {
        let mut r = self.ring.lock().unwrap();
        let mut n = self.written.load(Ordering::Relaxed);
        for s in stereo.chunks_exact(2) {
            r[n as usize % LEN] = (s[0] + s[1]) * 0.5;
            n += 1;
        }
        self.written.store(n, Ordering::Release);
    }
    /// Copies the newest samples into `out`, `delay` samples behind the write head.
    /// Returns the total written so callers can tell silence from a stalled stream.
    pub fn latest(&self, out: &mut [f32], delay: u64) -> u64 {
        let r = self.ring.lock().unwrap();
        let n = self.written.load(Ordering::Acquire);
        let end = n.saturating_sub(delay);
        let start = end.saturating_sub(out.len() as u64);
        for (i, o) in out.iter_mut().enumerate() {
            let k = start + i as u64;
            *o = if k < end { r[k as usize % LEN] } else { 0.0 };
        }
        n
    }
}
