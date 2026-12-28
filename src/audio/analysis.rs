//! Turns raw samples into the numbers visualizers use: a perceptual spectrum, band energies,
//! beats, a stabilised waveform and a simulated liquid surface.
use super::Tap;
use std::f32::consts::PI;

const N: usize = 2048;
pub const COLS: usize = 512;
const BANDS: usize = 96;

pub struct Analysis {
    win: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    raw: Vec<f32>,
    bands: [f32; BANDS],
    peak: f32,
    flux_avg: f32,
    prev_low: f32,
    since_beat: f32,
    pos: [f32; COLS],
    vel: [f32; COLS],
    last_written: u64,
    stalled: f32,
    /// spectrum, waveform, liquid surface
    pub tex: Box<[f32; COLS * 3]>,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub level: f32,
    pub beat: f32,
    pub energy: f32,
    pub travel: f32,
    /// Set for exactly one frame when a beat lands.
    pub onset: f32,
    pub silent: bool,
}

impl Default for Analysis {
    fn default() -> Self {
        Analysis {
            win: (0..N).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / N as f32).cos()).collect(),
            re: vec![0.0; N], im: vec![0.0; N], raw: vec![0.0; N], bands: [0.0; BANDS], peak: 0.05, flux_avg: 0.02,
            prev_low: 0.0, since_beat: 1.0, pos: [0.0; COLS], vel: [0.0; COLS], last_written: 0, stalled: 1.0,
            tex: Box::new([0.0; COLS * 3]), bass: 0.0, mid: 0.0, treble: 0.0, level: 0.0, beat: 0.0, energy: 0.0,
            travel: 0.0, onset: 0.0, silent: true,
        }
    }
}

/// In-place radix-2 FFT.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let (ws, wc) = (-2.0 * PI / len as f32).sin_cos();
        for s in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in s..s + len / 2 {
                let m = k + len / 2;
                let (tr, ti) = (re[m] * cr - im[m] * ci, re[m] * ci + im[m] * cr);
                (re[m], im[m]) = (re[k] - tr, im[k] - ti);
                (re[k], im[k]) = (re[k] + tr, im[k] + ti);
                (cr, ci) = (cr * wc - ci * ws, cr * ws + ci * wc);
            }
        }
        len <<= 1;
    }
}

impl Analysis {
    pub fn update(&mut self, tap: &Tap, dt: f32, delay: u64) {
        let dt = dt.clamp(0.0005, 0.1);
        let written = tap.latest(&mut self.raw, delay);
        // A stream that stops delivering is silence, not a frozen buffer.
        self.stalled = if written == self.last_written { self.stalled + dt } else { 0.0 };
        self.last_written = written;
        if self.stalled > 0.12 {
            self.raw.fill(0.0);
        }
        let rate = tap.rate.load(std::sync::atomic::Ordering::Relaxed) as f32;
        for i in 0..N {
            self.re[i] = self.raw[i] * self.win[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);

        // Log-spaced bands from 32 Hz to 15 kHz with a gentle tilt, so highs are not lost.
        let hz = rate / N as f32;
        let edge = |b: f32| 32.0 * (15000.0f32 / 32.0).powf(b / BANDS as f32);
        let mut now = [0.0f32; BANDS];
        let mut loudest = 0.0f32;
        for (b, v) in now.iter_mut().enumerate() {
            let (lo, hi) = (edge(b as f32) / hz, edge(b as f32 + 1.0) / hz);
            let mag = |i: usize| (self.re[i] * self.re[i] + self.im[i] * self.im[i]).sqrt() * 4.0 / N as f32;
            let m = if hi - lo < 1.5 {
                let c = (lo + hi) * 0.5;
                let i = (c as usize).clamp(1, N / 2 - 2);
                let f = c - i as f32;
                mag(i) * (1.0 - f.clamp(0.0, 1.0)) + mag(i + 1) * f.clamp(0.0, 1.0)
            } else {
                let (a, z) = ((lo as usize).max(1), (hi as usize).min(N / 2 - 1));
                (a..=z).map(mag).fold(0.0, f32::max)
            };
            *v = m * (1.0 + 3.2 * b as f32 / BANDS as f32);
            loudest = loudest.max(*v);
        }
        self.silent = loudest < 0.0006;
        // Slow automatic gain: quiet masters still move, loud ones do not pin.
        self.peak = if loudest > self.peak { self.peak + (loudest - self.peak) * (dt * 6.0).min(1.0) } else { (self.peak * (-dt * 0.18).exp()).max(0.02) };
        for b in 0..BANDS {
            let x = (now[b] / self.peak).clamp(0.0, 1.4);
            let t = x.powf(0.72).min(1.0);
            let k = if t > self.bands[b] { 1.0 - (-dt * 34.0).exp() } else { 1.0 - (-dt * 7.5).exp() };
            self.bands[b] += (t - self.bands[b]) * k;
        }
        let avg = |r: std::ops::Range<usize>| -> f32 {
            let n = r.len() as f32;
            self.bands[r].iter().sum::<f32>() / n
        };
        (self.bass, self.mid, self.treble) = (avg(2..22), avg(28..62), avg(66..94));
        self.level = avg(0..BANDS);
        self.energy += (self.level * 1.5 - self.energy) * (dt * 1.4).min(1.0);
        self.travel += dt * (0.25 + 1.7 * self.energy);

        // Beat: low-end energy rising well above its recent average.
        let low = now[2..20].iter().sum::<f32>() / 18.0 / self.peak;
        let flux = (low - self.prev_low).max(0.0);
        self.prev_low += (low - self.prev_low) * (dt * 28.0).min(1.0);
        self.since_beat += dt;
        self.onset = 0.0;
        if flux > self.flux_avg * 2.1 + 0.045 && self.since_beat > 0.20 && !self.silent {
            self.onset = (flux * 2.6).clamp(0.35, 1.0);
            self.beat = 1.0;
            self.since_beat = 0.0;
        }
        self.flux_avg += (flux - self.flux_avg) * (dt * 1.8).min(1.0);
        self.beat *= (-dt * 5.5).exp();

        for i in 0..COLS {
            let x = i as f32 / (COLS - 1) as f32 * (BANDS - 1) as f32;
            let (a, f) = (x as usize, x.fract());
            let f = f * f * (3.0 - 2.0 * f);
            let v = self.bands[a] * (1.0 - f) + self.bands[(a + 1).min(BANDS - 1)] * f;
            self.tex[i] = v;
        }
        // Waveform: start on a rising zero crossing so it stands still.
        let start = (1..N - COLS * 2).find(|&i| self.raw[i - 1] <= 0.0 && self.raw[i] > 0.0).unwrap_or(0);
        for i in 0..COLS {
            let s = (self.raw[start + i * 2] + self.raw[start + i * 2 + 1]) * 0.5;
            let w = &mut self.tex[COLS + i];
            *w += ((s / (self.peak * 2.2).max(0.08)).clamp(-1.0, 1.0) - *w) * (dt * 30.0).min(1.0);
        }
        self.liquid(dt);
    }

    /// A damped 1-D wave equation pushed by the spectrum: bass heaves the middle, highs chop the edges.
    fn liquid(&mut self, dt: f32) {
        let steps = ((dt * 240.0).ceil() as i32).clamp(1, 12);
        let h = dt / steps as f32;
        for _ in 0..steps {
            for i in 0..COLS {
                let l = self.pos[if i == 0 { 1 } else { i - 1 }];
                let r = self.pos[if i == COLS - 1 { COLS - 2 } else { i + 1 }];
                let x = (i as f32 / (COLS - 1) as f32 - 0.5).abs() * 2.0;
                let b = x * (BANDS as f32 * 0.86);
                let (a, f) = (b as usize, b.fract());
                let e = self.bands[a] * (1.0 - f) + self.bands[(a + 1).min(BANDS - 1)] * f;
                let target = (e - self.level * 0.55) * (0.30 - 0.13 * x);
                let acc = (l + r - 2.0 * self.pos[i]) * 5200.0 + (target - self.pos[i]) * 190.0 - self.vel[i] * 7.0;
                self.vel[i] += acc * h;
            }
            for i in 0..COLS {
                self.pos[i] = (self.pos[i] + self.vel[i] * h).clamp(-0.4, 0.4);
            }
        }
        self.tex[COLS * 2..].copy_from_slice(&self.pos);
    }

    /// True while anything is still visibly moving.
    pub fn lively(&self) -> bool {
        self.level > 0.004 || self.beat > 0.01 || self.vel.iter().any(|v| v.abs() > 0.004)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, amp: f32, secs: f32) -> Vec<f32> {
        (0..(48000.0 * secs) as usize).flat_map(|i| { let s = (i as f32 * hz * 2.0 * PI / 48000.0).sin() * amp; [s, s] }).collect()
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        for hz in [80.0, 440.0, 4000.0] {
            let (tap, mut a) = (Tap::default(), Analysis::default());
            for c in tone(hz, 0.5, 0.6).chunks(1600) {
                tap.push(c);
                a.update(&tap, 1.0 / 60.0, 0);
            }
            let top = (0..COLS).max_by(|x, y| a.tex[*x].total_cmp(&a.tex[*y])).unwrap() as f32 / COLS as f32;
            let want = (hz / 32.0).ln() / (15000.0f32 / 32.0).ln();
            assert!((top - want).abs() < 0.04, "{hz} Hz peaked at {top}, expected {want}");
        }
    }

    #[test]
    fn beats_are_counted_and_silence_settles() {
        let (tap, mut a) = (Tap::default(), Analysis::default());
        let mut beats = 0;
        for f in 0..60 * 8 {
            // A 120 bpm kick: 55 Hz bursts decaying over ~120 ms
            let chunk: Vec<f32> = (0..800).flat_map(|i| {
                let t = (f * 800 + i) as f32 / 48000.0;
                let p = t % 0.5;
                let s = (t * 55.0 * 2.0 * PI).sin() * (-p * 22.0).exp() * 0.8;
                [s, s]
            }).collect();
            tap.push(&chunk);
            a.update(&tap, 1.0 / 60.0, 0);
            beats += (a.onset > 0.0) as i32;
        }
        assert!((14..=17).contains(&beats), "expected ~16 beats, got {beats}");
        for _ in 0..600 {
            tap.push(&[0.0; 1600]);
            a.update(&tap, 1.0 / 60.0, 0);
        }
        assert!(a.silent && !a.lively(), "level {} should have settled", a.level);
    }
}
