//! Demo mode's band: a tiny generative synth, so the whole app can be tried without an account.
//! Every demo track is composed from its seed at playback time; nothing is sampled.
use super::Tap;
use super::capture::float_stereo;
use crate::prelude::*;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;

const SR: f32 = 48000.0;

#[derive(Default)]
pub struct Shared {
    pub playing: AtomicBool,
    pub seed: AtomicU32,
    /// Playhead in samples; writing it seeks.
    pub pos: AtomicU64,
    /// f32 bits, 0..1
    pub volume: AtomicU32,
    pub muted: AtomicBool,
    pub quit: AtomicBool,
}

pub struct Synth {
    pub shared: Arc<Shared>,
}
impl Drop for Synth {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Relaxed);
    }
}

fn rnd(seed: u32, i: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9) ^ i.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}
fn midi(n: f32) -> f32 {
    440.0 * ((n - 69.0) / 12.0).exp2()
}

struct Song {
    seed: u32,
    beat: f32,
    root: f32,
    prog: [[i32; 4]; 4],
    swing: f32,
    drive: f32,
}
impl Song {
    fn new(seed: u32) -> Self {
        // Diatonic seventh chords in a natural minor or dorian mode, four bars picked by seed.
        let minor = [0, 2, 3, 5, 7, 8, 10];
        let dorian = [0, 2, 3, 5, 7, 9, 10];
        let mode = if rnd(seed, 1) > 0.5 { minor } else { dorian };
        let deg = |d: i32| mode[(d.rem_euclid(7)) as usize] + 12 * d.div_euclid(7);
        let mut prog = [[0; 4]; 4];
        let picks = [0, 5, 3, 6, 2, 4];
        for (b, c) in prog.iter_mut().enumerate() {
            let d = if b == 0 { 0 } else { picks[(rnd(seed, 10 + b as u32) * 5.99) as usize] };
            *c = [deg(d), deg(d + 2), deg(d + 4), deg(d + 6)];
        }
        Song {
            seed, beat: 60.0 / (84.0 + (rnd(seed, 2) * 44.0).round()), root: 45.0 + (rnd(seed, 3) * 7.0).floor(),
            prog, swing: rnd(seed, 4) * 0.12, drive: rnd(seed, 5),
        }
    }

    fn sample(&self, n: u64, lp: &mut [f32; 4]) -> [f32; 2] {
        let t = n as f32 / SR;
        // f64 time keeps oscillators in tune minutes into a track.
        let td = n as f64 / SR as f64;
        let osc = |f: f32, ph: f32| ((td * f as f64).fract() as f32 * TAU + ph).sin();
        let saw = |f: f32| (td * f as f64).fract() as f32 * 2.0 - 1.0;
        let beats = t / self.beat;
        let bar = (beats / 4.0) as usize;
        let chord = &self.prog[bar % 4];
        let section = (bar / 8) % 4; // 0 sparse, 1 full, 2 breakdown, 3 full
        let drums = section % 2 == 1;
        let bt = beats.fract() * self.beat;
        let bi = beats as usize;

        let kick_on = drums || (section == 0 && bar % 8 >= 4);
        let kick = if kick_on && (self.drive > 0.35 || bi.is_multiple_of(2)) {
            let f = 48.0 + 110.0 * (-bt * 38.0).exp();
            (TAU * f * bt).sin() * (-bt * 9.0).exp() * 0.85
        } else { 0.0 };
        let duck = if kick_on { 1.0 - 0.55 * (-bt * 9.0).exp() } else { 1.0 };

        let noise = |k: u64| rnd(self.seed ^ 77, (n ^ k) as u32) * 2.0 - 1.0;
        let eighth = beats * 2.0;
        let ei = eighth as usize;
        let ht = (eighth.fract() - if ei % 2 == 1 { self.swing } else { 0.0 }).max(0.0) * self.beat / 2.0;
        let hat = if drums { noise(1) * (-ht * if ei % 4 == 3 { 18.0 } else { 60.0 }).exp() * 0.10 } else { 0.0 };
        let snare = if drums && bi % 2 == 1 { (noise(2) * 0.20 + (TAU * 190.0 * bt).sin() * 0.16) * (-bt * 17.0).exp() } else { 0.0 };

        let bn = midi(self.root - 12.0 + chord[0] as f32);
        let gate = if self.drive > 0.5 && ei % 2 == 1 { 1.0 } else { 0.8 };
        let bass = (osc(bn, 0.0) * 0.34 + (osc(bn * 2.0, 0.0) * 1.8).tanh() * 0.09) * duck * gate;

        let (mut pl, mut pr) = (0.0, 0.0);
        for (i, c) in chord.iter().enumerate() {
            let f = midi(self.root + 12.0 + *c as f32);
            pl += saw(f * 0.9975) + saw(f * 1.0021);
            pr += saw(f * 1.0028) + saw(f * 0.9983) * if i == 3 { 0.6 } else { 1.0 };
        }
        let open = 0.030 + 0.045 * (0.5 + 0.5 * (t * 0.17 + self.drive * 5.0).sin()) + if section == 3 { 0.05 } else { 0.0 };
        lp[0] += (pl - lp[0]) * open;
        lp[1] += (pr - lp[1]) * open;
        lp[2] += (lp[0] - lp[2]) * open * 2.0;
        lp[3] += (lp[1] - lp[3]) * open * 2.0;
        let pad = 0.062 * duck;

        // Plucked arpeggio with two echoes
        let mut arp = [0.0f32; 2];
        if section != 0 || bar % 8 >= 2 {
            for (e, g) in [(0.0f32, 1.0f32), (0.75, 0.42), (1.5, 0.22)] {
                let s = beats * 4.0 - e * 4.0;
                if s < 0.0 { continue; }
                let si = s as u32;
                if rnd(self.seed, 100 + si % 32) < 0.38 { continue; }
                let st = s.fract() * self.beat / 4.0;
                let c = &self.prog[(s / 16.0) as usize % 4];
                let note = c[(rnd(self.seed, 200 + si % 32) * 3.99) as usize] + if rnd(self.seed, 300 + si % 16) > 0.6 { 24 } else { 12 };
                let f = midi(self.root + 12.0 + note as f32);
                let v = (osc(f, 0.0) + 0.35 * osc(f * 2.0, 0.4) + 0.12 * osc(f * 3.01, 0.0)) * (-st * 15.0).exp() * (st * 700.0).min(1.0) * g * 0.13;
                let p = 0.5 + 0.35 * (si as f32 * 1.7).sin();
                arp[0] += v * (1.0 - p) * 1.6;
                arp[1] += v * p * 1.6;
            }
        }
        let mono = kick + snare + bass;
        [((mono + hat * 0.8 + lp[2] * pad + arp[0]) * 0.9).tanh(), ((mono + hat * 1.1 + lp[3] * pad + arp[1]) * 0.9).tanh()]
    }
}

impl Synth {
    pub fn start(tap: Arc<Tap>, mute: bool) -> Self {
        let shared = Arc::new(Shared::default());
        shared.volume.store(0.7f32.to_bits(), Ordering::Relaxed);
        shared.muted.store(mute, Ordering::Relaxed);
        let s = shared.clone();
        std::thread::Builder::new().name("synth".into()).spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            while !s.quit.load(Ordering::Relaxed) {
                let r = if s.muted.load(Ordering::Relaxed) { Err(E_ABORT.into()) } else { device(&s, &tap) };
                if let Err(e) = r {
                    if !s.muted.load(Ordering::Relaxed) {
                        crate::log!("audio output unavailable: {e}");
                    }
                    clock(&s, &tap, Duration::from_secs(3)); // keep time without a device
                }
            }
        }).expect("synth thread");
        Synth { shared }
    }
}

struct Render {
    song: Song,
    lp: [f32; 4],
    gain: f32,
}
impl Render {
    fn new() -> Self {
        Render { song: Song::new(0), lp: [0.0; 4], gain: 0.0 }
    }
    /// Fills interleaved stereo at full level; returns it for the tap, volume applied separately.
    fn fill(&mut self, s: &Shared, out: &mut [f32]) {
        let seed = s.seed.load(Ordering::Relaxed);
        if seed != self.song.seed {
            self.song = Song::new(seed);
            self.gain = 0.0;
        }
        let on = s.playing.load(Ordering::Relaxed);
        let start = s.pos.load(Ordering::Relaxed);
        let mut p = start;
        for f in out.chunks_exact_mut(2) {
            // 15 ms ramps: no clicks on pause, seek or track change
            self.gain += ((on as u32 as f32) - self.gain) * 0.0014;
            if !on && self.gain < 0.001 {
                f.fill(0.0);
                continue;
            }
            let v = self.song.sample(p, &mut self.lp);
            f[0] = v[0] * self.gain;
            f[1] = v[1] * self.gain;
            p += 1;
        }
        if on {
            // If the UI moved the playhead meanwhile, the UI wins.
            let _ = s.pos.compare_exchange(start, p, Ordering::Relaxed, Ordering::Relaxed);
        }
    }
}

fn clock(s: &Shared, tap: &Tap, dur: Duration) {
    tap.rate.store(SR as u64, Ordering::Relaxed);
    let (mut r, t0, mut done) = (Render::new(), Instant::now(), 0usize);
    let mut buf = vec![0.0; 960];
    while t0.elapsed() < dur && !s.quit.load(Ordering::Relaxed) {
        while done < (t0.elapsed().as_secs_f32() * SR) as usize {
            r.fill(s, &mut buf);
            tap.push(&buf);
            done += 480;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

unsafe fn device(s: &Shared, tap: &Tap) -> Result<()> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let c: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        c.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            300_000, 0, &float_stereo(SR as u32), None,
        )?;
        let ev = CreateEventW(None, false, false, None)?;
        c.SetEventHandle(ev)?;
        let size = c.GetBufferSize()?;
        let rc: IAudioRenderClient = c.GetService()?;
        c.Start()?;
        tap.rate.store(SR as u64, Ordering::Relaxed);
        let mut r = Render::new();
        let mut buf = vec![0.0f32; size as usize * 2];
        let res = (|| -> Result<()> {
            while !s.quit.load(Ordering::Relaxed) && !s.muted.load(Ordering::Relaxed) {
                WaitForSingleObject(ev, 200);
                let n = size - c.GetCurrentPadding()?;
                if n == 0 { continue; }
                let b = &mut buf[..n as usize * 2];
                r.fill(s, b);
                tap.push(b);
                let v = f32::from_bits(s.volume.load(Ordering::Relaxed)).powi(2);
                let p = rc.GetBuffer(n)? as *mut f32;
                for (i, x) in b.iter().enumerate() {
                    *p.add(i) = x * v;
                }
                rc.ReleaseBuffer(n, 0)?;
            }
            Ok(())
        })();
        let _ = c.Stop();
        let _ = CloseHandle(ev);
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn songs_are_clean_and_distinct() {
        let rms = |seed: u32| -> f32 {
            let (s, mut lp, mut sum) = (Song::new(seed), [0.0; 4], 0.0);
            for n in 0..48000 * 20 {
                let v = s.sample(n, &mut lp);
                assert!(v[0].is_finite() && v[0].abs() <= 1.0 && v[1].abs() <= 1.0);
                sum += v[0] * v[0];
            }
            (sum / (48000.0 * 20.0)).sqrt()
        };
        let (a, b) = (rms(1), rms(2));
        assert!(a > 0.05 && b > 0.05, "too quiet: {a} {b}");
        assert!((a - b).abs() > 1e-4);
    }
}
