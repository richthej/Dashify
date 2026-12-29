#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod audio;
mod claude;
mod config;
mod demo;
mod genre;
mod gfx;
mod media;
mod model;
mod palette;
mod prelude;
mod run;
mod spotify;
#[cfg(test)]
mod tests;
mod ui;
mod win;

use app::{Act, App, Pop, Solo, View};
use audio::{analysis::Analysis, capture::{Capture, OFF}};
use gfx::{FrameCb, Gfx, Scene, VIZ_COUNT};
use palette::Palette;
use prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use ui::{Key, Ui, views::{self, Local}};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::*;

struct Args(Vec<String>);
impl Args {
    fn has(&self, k: &str) -> bool {
        self.0.iter().any(|a| a == k)
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().position(|a| a == k).and_then(|i| self.0.get(i + 1)).map(String::as_str)
    }
    fn num(&self, k: &str, d: f32) -> f32 {
        self.get(k).and_then(|v| v.parse().ok()).unwrap_or(d)
    }
}

struct Shell {
    app: App,
    ui: Ui,
    l: Local,
    gfx: Option<Gfx>,
    an: Analysis,
    capture: Option<Capture>,
    aimed: u32,
    media: Option<media::Media>,
    told: (String, bool),
    last: Instant,
    time: f32,
    /// How fast the scene's own time runs: 1 while music plays, easing to 0 when it stops.
    flow: f32,
    pal: Palette,
    pal_to: Palette,
    art: f32,
    art_next: Option<Vec<u8>>,
    has_art: bool,
    ptr: (f32, f32),
    force: f32,
    drops: Vec<[f32; 4]>,
    rng: u32,
    hz: u32,
    light: [f32; 2],
    settling: u32,
    dirty: bool,
    bars_due: f32,
    /// Frame times in ms, collected only with --bench.
    times: Option<Vec<f32>>,
}

impl Shell {
    fn new(app: App) -> Self {
        Shell {
            app, ui: Ui::default(), l: Local::default(), gfx: None, an: Analysis::default(), capture: None, aimed: OFF, media: None, told: Default::default(),
            last: Instant::now(), time: 40.0, flow: 0.0, pal: Palette::default(), pal_to: Palette::default(), art: 0.0, art_next: None, has_art: false,
            ptr: (0.5, 0.5), force: 0.0, drops: vec![], rng: 1, hz: 60, light: [-0.48, -0.88], settling: 0, dirty: true, bars_due: 0.0, times: None,
        }
    }
    fn rnd(&mut self) -> f32 {
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.rng >> 8) as f32 / 16_777_216.0
    }

    /// True while anything on screen is still in motion.
    fn moving(&self) -> bool {
        self.app.playing || self.ui.moving || self.flow > 0.002 || self.an.lively() || self.settling > 0 || self.app.view == View::Welcome || self.dirty
    }

    fn keys(&mut self, acts: &mut Vec<Act>) {
        let typing = self.ui.focus != 0;
        if self.ui.input.back {
            acts.push(Act::Back);
        }
        for (k, ctrl, shift) in self.ui.input.keys.clone() {
            match (k, ctrl) {
                (Key::F11, _) => {
                    let on = !win::is_full();
                    win::fullscreen(on);
                    if on != self.app.immersive { acts.push(Act::Immersive(on)) }
                }
                (Key::Char('F'), true) => self.focus_search(if shift { "find" } else { "search" }),
                (Key::Left, true) if !typing => acts.push(Act::Prev),
                (Key::Right, true) if !typing => acts.push(Act::Next),
                (Key::Up, true) => acts.push(Act::Volume(self.app.volume.saturating_add(5), true)),
                (Key::Down, true) => acts.push(Act::Volume(self.app.volume.saturating_sub(5), true)),
                _ if typing || ctrl => {}
                (Key::Escape, _) => {
                    if self.app.pop.is_some() { acts.push(Act::Close) }
                    else if win::is_full() { win::fullscreen(false); acts.push(Act::Immersive(false)) }
                    else if self.app.immersive { acts.push(Act::Immersive(false)) }
                    else { self.l.edit = false }
                }
                _ if self.app.view == View::Welcome => {}
                (Key::Space, _) => acts.push(Act::Toggle),
                (Key::Left, _) => acts.push(Act::Seek(self.app.position().saturating_sub(5000))),
                (Key::Right, _) => acts.push(Act::Seek(self.app.position() + 5000)),
                (Key::Char('F'), _) => acts.push(Act::Immersive(!self.app.immersive)),
                (Key::Char('Q'), _) => acts.push(Act::Open(Pop::Queue)),
                (Key::Char('V'), _) => acts.push(Act::Viz(self.app.cfg.viz + 1)),
                (Key::Char(c @ '1'..='6'), _) => acts.push(Act::Viz(c as usize - '1' as usize)),
                _ => {}
            }
        }
        if !typing && self.ui.input.text == "/" && self.app.view != View::Welcome {
            self.ui.input.text.clear();
            self.focus_search("search");
        }
    }
    fn focus_search(&mut self, field: &str) {
        if self.app.view != View::Welcome {
            self.app.immersive = false;
            self.ui.focus = ui::id(field, 0);
        }
    }

    fn frame(&mut self, w: u32, h: u32, scale: f32, dt: f32, hwnd: Option<HWND>) -> Result<()> {
        if self.gfx.is_none() {
            let g = Gfx::new(hwnd, w, h)?;
            log!("renderer: {} {w}x{h} @{scale}", g.adapter);
            self.gfx = Some(g);
            self.ui.ready.clear();
            self.has_art = false;
            self.app.forget_images();
        }
        self.dirty = false;
        let (lw, lh) = (w as f32 / scale, h as f32 / scale);

        // Interface
        let mut acts = vec![];
        self.keys(&mut acts);
        self.ui.begin(lw, lh, dt);
        // The small equalisers move at 30 Hz, so the page behind them is repainted no more often than that.
        self.bars_due -= dt;
        if self.bars_due <= 0.0 {
            self.bars_due = 1.0 / 30.0;
            self.l.bands = std::array::from_fn(|i| (self.an.tex[[24, 96, 210, 340][i]].clamp(0.0, 1.0) * 24.0).round() / 24.0);
        }
        self.l.accent = Some(self.pal.accent);
        views::draw(&mut self.ui, &self.app, &mut self.l, &mut acts);
        self.ui.end();
        for a in acts {
            self.app.act(a);
            // Show the result on the next frame even if nothing else moves.
            self.settling = 2;
        }
        self.settling = self.settling.saturating_sub(1);
        if self.app.view != View::Search && self.app.query.is_empty() {
            self.l.query.clear();
        }
        if self.app.view == View::Welcome {
            self.l.find.clear();
            self.l.chips = Default::default();
        }

        // Covers
        let gfx = self.gfx.as_mut().unwrap();
        for (k, size, px) in self.app.uploads.drain(..) {
            gfx.canvas.put_image(&k, size, &px)?;
            self.settling = 3;
        }
        for k in &self.ui.wants {
            if gfx.canvas.has_image(k) {
                self.ui.ready.insert(k.clone());
            } else {
                if self.ui.ready.remove(k) {
                    self.app.forget_image(k);
                }
                self.app.want_image(k);
            }
        }
        if let Some((px, p)) = self.app.art.take() {
            self.art_next = Some(px);
            self.pal_to = p;
        }
        // The old cover melts into plain colour, then the new one surfaces.
        let want_art = self.art_next.is_none() && self.has_art;
        self.art += (want_art as u32 as f32 - self.art) * (1.0 - (-dt * 7.0).exp());
        if self.art_next.is_some() && (self.art < 0.03 || !self.has_art) {
            gfx.set_art(&self.art_next.take().unwrap())?;
            self.has_art = true;
        }
        let k = 1.0 - (-dt * 2.6).exp();
        for (c, t) in self.pal.c.iter_mut().flatten().zip(self.pal_to.c.iter().flatten()) {
            *c += (t - *c) * k;
        }
        let (a, b) = (self.pal.accent, self.pal_to.accent);
        let near = (a.0 - b.0).abs() + (a.1 - b.1).abs() + (a.2 - b.2).abs() < 0.004;
        self.pal.accent = if near { b } else { a.mix(b, k) };
        if self.art_next.is_some() || (self.art - want_art as u32 as f32).abs() > 0.01 {
            self.settling = self.settling.max(2);
        }

        // Sound
        let at = self.app.listen_to();
        if at != self.aimed {
            self.aimed = at;
            let tap = self.app.tap.clone();
            self.capture.get_or_insert_with(|| Capture::start(tap)).aim(at);
        }
        // The demo synth writes about 30 ms ahead of the speakers.
        self.an.update(&self.app.tap, dt, if self.app.demo() { 1200 } else { 0 });
        let drift = if self.app.playing { 1.0 } else if self.app.view == View::Welcome { 0.5 } else { 0.0 };
        self.flow += (drift - self.flow) * (1.0 - (-dt * 2.2).exp());
        self.time = (self.time + dt * self.flow) % 7200.0;

        // Pointer, in 0..1 of the window
        let m = self.ui.input.mouse;
        let p = (m.0 / lw, m.1 / lh);
        let inside = (0.0..1.0).contains(&p.0) && (0.0..1.0).contains(&p.1);
        let moved = if inside { ((p.0 - self.ptr.0).powi(2) + (p.1 - self.ptr.1).powi(2)).sqrt() } else { 0.0 };
        self.force += ((moved / dt.max(1e-3) * 0.6).min(1.0) - self.force) * (1.0 - (-dt * 14.0).exp());
        if inside {
            self.ptr = p;
        }
        self.l.idle = if moved > 0.0005 || self.ui.input.down { 0.0 } else { self.l.idle + dt };
        let tilt = if inside { ((p.0 - 0.5) * 0.7, (p.1 - 0.5) * 0.3) } else { (0.0, 0.0) };
        let (tx, ty) = (-0.48 + tilt.0, -0.88 + tilt.1);
        let n = (tx * tx + ty * ty).sqrt();
        let k = 1.0 - (-dt * 5.0).exp();
        self.light = [self.light[0] + (tx / n - self.light[0]) * k, self.light[1] + (ty / n - self.light[1]) * k];

        // Beats fall into the pool
        if self.an.onset > 0.0 {
            for _ in 0..2 {
                let d = [0.08 + 0.84 * self.rnd(), 0.10 + 0.80 * self.rnd(), 0.35 + 0.65 * self.an.onset.min(1.0), 0.030 + 0.03 * self.rnd()];
                self.drops.push(d);
            }
        }
        let mut drops = [[0.0f32; 4]; 8];
        for (s, d) in drops.iter_mut().zip(self.drops.drain(..)) {
            *s = d;
        }

        let deep = if self.app.view == View::Welcome { 1.0 } else { self.l.deep };
        let frost = self.app.cfg.frost;
        let pal = std::array::from_fn(|i| { let c = self.pal.c[i]; [c[0], c[1], c[2], 1.0] });
        let cb = FrameCb {
            res: [w as f32, h as f32], time: self.time, dt, pal, bass: self.an.bass, mid: self.an.mid, treble: self.an.treble, level: self.an.level,
            beat: self.an.beat, energy: self.an.energy, travel: self.an.travel, art: self.art, pointer: [self.ptr.0, self.ptr.1],
            pointer_force: self.force, scale, drops, frost: lerp(lerp(0.30, 1.0, frost), 0.0, deep), dim: lerp(lerp(0.62, 0.42, frost), 1.0, deep), bloom: 0.16, seed: 0.0,
        };
        let cap = if self.app.cfg.fps == 0 { self.hz } else { self.app.cfg.fps };
        // Behind a page nobody is touching, half the rate looks the same and costs half the power.
        let resting = !self.app.immersive && self.l.idle > 2.0 && !self.ui.moving;
        let cap = if !win::S.with(|s| s.borrow().focused) { cap.min(60) } else if resting { cap.min((self.hz / 2).max(60)) } else { cap };
        // While the border is dragged, a queued frame would hold up the next size; the compositor still prevents tearing.
        let sync = if win::sizing() { 0 } else { ((self.hz as f32 / cap.max(1) as f32).round() as u32).clamp(1, 4) };
        let gfx = self.gfx.as_mut().unwrap();
        gfx.resize(w, h, win::sizing().then(win::monitor))?;
        gfx.render(&Scene {
            cb, viz: self.app.cfg.viz, viz_scale: [0.4, 0.62, 1.0][self.app.cfg.quality], audio: &self.an.tex, content: &self.ui.page, glass: &self.ui.glass,
            overlay: &self.ui.chrome, pop_glass: &self.ui.pop_glass, pop: &self.ui.pop, light: self.light, sync,
        })
    }

    /// One frame for the real window, including recovery from a lost graphics device.
    fn window_frame(&mut self) {
        let (w, h, scale) = win::S.with(|s| {
            let mut s = s.borrow_mut();
            let later = s.later.take();
            let keep = ui::Input { mouse: later.unwrap_or(s.input.mouse), down: s.input.down, ..Default::default() };
            self.ui.input = std::mem::replace(&mut s.input, keep);
            s.dirty = later.is_some();
            if std::mem::take(&mut s.display_changed) {
                self.hz = 0;
            }
            (s.size.0, s.size.1, s.scale)
        });
        if self.hz == 0 {
            self.hz = win::refresh_hz();
        }
        let t = Instant::now();
        let dt = (t - self.last).as_secs_f32().clamp(0.0005, 0.1);
        self.last = t;
        if let Some(v) = &mut self.times {
            v.push(dt * 1000.0);
        }
        if let Err(e) = self.frame(w, h, scale, dt, Some(win::hwnd())) {
            log!("renderer lost: {e}");
            self.gfx = None;
            self.dirty = true;
            std::thread::sleep(Duration::from_millis(200));
        }
        let (solid, w) = (self.ui.solids(), w as f32 / scale);
        let deep = self.app.immersive || self.app.view == View::Welcome;
        win::S.with(|s| {
            let mut s = s.borrow_mut();
            s.cursor = self.ui.cursor;
            s.solid = solid;
            s.drag = vec![rect(0.0, 0.0, w, if deep { h as f32 / scale - 130.0 } else { 76.0 })];
            s.max_button = views::max_button(w);
        });
        if let Some((x, y)) = self.ui.ime {
            win::caret(x, y);
        }
        let now = (self.app.now.as_ref().map(|t| t.uri.clone()).unwrap_or_default(), self.app.playing);
        if now != self.told {
            if let Some(m) = &self.media { m.show(self.app.now.as_ref(), self.app.playing) }
            win::title(&self.app.now.as_ref().map(|t| format!("{} · {}", t.name, t.by())).unwrap_or("Dashify".into()));
            self.told = now;
        }
    }
}

fn view(s: &str) -> View {
    match s.split_once(':') {
        Some(("album", i)) => View::Detail(model::Kind::Album, i.into()),
        Some(("playlist", i)) => View::Detail(model::Kind::Playlist, i.into()),
        Some(("artist", i)) => View::Detail(model::Kind::Artist, i.into()),
        _ => match s { "liked" => View::Liked, "albums" => View::Albums, "artists" => View::Artists, "settings" => View::Settings, "picks" => View::Picks, "welcome" => View::Welcome, _ => View::Home },
    }
}

/// Renders demo mode off screen after a few simulated seconds and saves a PNG.
fn shot(a: &Args, path: &str) -> Result<()> {
    let mut cfg = config::Config::default();
    cfg.viz = a.num("--viz", 0.0) as usize % VIZ_COUNT;
    cfg.quality = a.num("--quality", 2.0) as usize;
    cfg.frost = a.num("--frost", cfg.frost);
    let mut s = Shell::new(App::new(cfg, true));
    let v = view(a.get("--view").unwrap_or("home"));
    if v != View::Welcome {
        s.app.enter_demo();
        let songs = demo::liked();
        s.app.act(Act::Play { tracks: songs, at: a.num("--track", 0.0) as usize, context: None });
        if v != View::Home { s.app.act(Act::Go(v)) }
        if let Some(q) = a.get("--query") { s.l.query = q.into(); s.app.act(Act::Query(q.into())) }
        if a.has("--immersive") { s.app.act(Act::Immersive(true)) }
        if a.has("--pair") { s.app.solo = Solo::Pair }
        if a.has("--rekey") { s.app.act(Act::AskSoloKey(true)) }
        s.app.devices = (0..a.num("--devices", 0.0) as usize).map(|i| model::Device { id: i.to_string(), name: format!("Speaker {}", i + 1), kind: "Speaker".into(), active: i == 0, ..Default::default() }).collect();
        match a.get("--pop") { Some("viz") => s.app.act(Act::Open(Pop::Viz)), Some("queue") => s.app.act(Act::Open(Pop::Queue)), Some("devices") => s.app.act(Act::Open(Pop::Devices)),
            Some("menu") => s.app.act(Act::Open(Pop::Menu(Box::new(app::Menu { t: demo::track(3), at: (600.0, 400.0), page: app::Sheet::All, queue: None })))), Some("add") => s.app.act(Act::Open(Pop::AddTo(Box::new(demo::track(3)), (600.0, 200.0)))), _ => {} }
        if a.has("--paused") { s.app.act(Act::Toggle) }
    }
    s.l.steps = a.has("--steps");
    s.l.find = a.get("--find").unwrap_or("").into();
    s.l.chips.on = a.get("--genre").and_then(|g| genre::NAMES.iter().position(|n| *n == g));
    s.l.chips.all = a.has("--genres");
    s.l.edit = a.has("--edit");
    if let Some(h) = a.get("--home") {
        s.app.cfg.home = h.split(',').filter_map(|m| {
            let (w, z) = m.split_once('/').unwrap_or((m, "Wide"));
            Some(model::Module { what: model::What::parse(w)?, size: match z { "Half" => model::Size::Half, "Tall" => model::Size::Tall, _ => model::Size::Wide } })
        }).collect();
    }
    let scale = a.num("--scale", 1.5);
    let (w, h) = a.get("--size").and_then(|s| s.split_once('x')).map(|(w, h)| (w.parse().unwrap_or(1320.0), h.parse().unwrap_or(840.0))).unwrap_or((1320.0f32, 840.0f32));
    let (w, h) = ((w * scale) as u32, (h * scale) as u32);
    let mouse = a.get("--mouse").and_then(|s| s.split_once(',')).map(|(x, y)| (x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0))).unwrap_or(win::AWAY);
    let scroll = a.num("--scroll", 0.0);
    // --drag x0,y0,x1,y1 picks something up and holds it in the air.
    let drag: Vec<f32> = a.get("--drag").unwrap_or("").split(',').filter_map(|v| v.parse().ok()).collect();
    let (t0, secs) = (Instant::now(), a.num("--at", 2.5));
    let (mut last, mut n) = (t0, 0);
    while t0.elapsed().as_secs_f32() < secs {
        s.app.update(true);
        let t = Instant::now();
        let dt = (t - last).as_secs_f32().max(0.001);
        last = t;
        n += 1;
        s.ui.input = ui::Input { mouse, ..Default::default() };
        if n == 20 && scroll != 0.0 { (s.ui.input.mouse, s.ui.input.wheel) = ((w as f32 / scale * 0.6, h as f32 / scale * 0.5), -scroll) }
        if let &[x0, y0, x1, y1] = drag.as_slice() && n >= 40 {
            let k = ((n - 40) as f32 / 30.0).min(1.0);
            (s.ui.input.mouse, s.ui.input.down, s.ui.input.pressed) = ((x0 + (x1 - x0) * k, y0 + (y1 - y0) * k), true, n == 40);
        }
        s.frame(w, h, scale, dt, None)?;
        std::thread::sleep(Duration::from_millis(8));
    }
    s.gfx.as_ref().unwrap().save_png(path)
}

fn run(a: &Args) -> Result<()> {
    unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
    if a.has("--log") {
        if let Ok(f) = std::fs::File::create(config::dir().join("dashify.log")) {
            let _ = config::LOG.set(std::sync::Mutex::new(f));
        }
        std::panic::set_hook(Box::new(|p| log!("panic: {p}")));
    }
    if let Some(p) = a.get("--shot") {
        return shot(a, p);
    }
    if !a.has("--bench") && !win::first_instance() {
        return Ok(());
    }
    let mut cfg = config::Config::load();
    if a.has("--viz") { cfg.viz = a.num("--viz", 0.0) as usize % VIZ_COUNT }
    if a.has("--fps") { cfg.fps = a.num("--fps", 120.0) as u32 }
    if a.has("--quality") { cfg.quality = (a.num("--quality", 1.0) as usize).min(2) }
    let hwnd = win::create(cfg.size)?;
    let mut sh = Shell::new(App::new(cfg, a.has("--mute")));
    sh.app.start(a.has("--demo"));
    sh.media = media::Media::new(hwnd, sh.app.media_sink()).map_err(|e| log!("media controls unavailable: {e}")).ok();
    let bench = a.has("--bench").then(|| (Instant::now(), a.num("--bench", 10.0)));
    if bench.is_some() {
        sh.times = Some(vec![]);
        if !a.has("--paused") { sh.app.act(Act::Toggle) }
        if a.has("--immersive") { sh.app.act(Act::Immersive(true)) }
    }
    // Draw once before showing, so the window never flashes empty.
    sh.window_frame();
    win::show();
    let sh = Rc::new(RefCell::new(sh));
    let inner = sh.clone();
    win::on_tick(move || if let Ok(mut s) = inner.try_borrow_mut() {
        s.app.update(true);
        if let Some(g) = &s.gfx {
            unsafe { WaitForSingleObject(g.waitable, 20); }
        }
        s.window_frame();
    });

    while win::pump() {
        let (visible, dirty) = win::S.with(|s| { let s = s.borrow(); (!s.minimized, s.dirty) });
        let mut s = sh.borrow_mut();
        s.dirty |= s.app.update(visible) || dirty;
        if bench.as_ref().is_some_and(|b| b.0.elapsed().as_secs_f32() > b.1) {
            win::close();
        }
        let wait = MWMO_INPUTAVAILABLE;
        if visible && s.moving() {
            let ready = s.gfx.as_ref().map(|g| g.waitable);
            let r = match ready {
                Some(h) => unsafe { MsgWaitForMultipleObjectsEx(Some(&[h]), 100, QS_ALLINPUT, wait) },
                None => WAIT_OBJECT_0,
            };
            if r == WAIT_OBJECT_0 || r == WAIT_TIMEOUT {
                s.window_frame();
            }
        } else {
            let mut ms = s.app.due().map(|t| t.saturating_duration_since(Instant::now()).as_millis() as u32 + 1).unwrap_or(INFINITE);
            if !visible && s.app.playing { ms = ms.min(500) } // demo tracks still have to end
            if let Some(b) = &bench { ms = ms.min(((b.1 - b.0.elapsed().as_secs_f32()).max(0.0) * 1000.0) as u32 + 5) }
            drop(s);
            unsafe { MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, wait); }
            sh.borrow_mut().last = Instant::now();
        }
    }
    let mut s = sh.borrow_mut();
    if let Some(v) = &mut s.times {
        report(v);
    } else {
        let (size, scale) = win::S.with(|s| { let s = s.borrow(); (s.size, s.scale) });
        if !win::zoomed() && !win::is_full() { s.app.cfg.size = ((size.0 as f32 / scale) as i32, (size.1 as f32 / scale) as i32) }
        s.app.cfg.save();
    }
    s.app.leave();
    // The tick closure keeps the shell alive past this point, so let go of the window's resources here.
    s.media = None;
    s.capture = None;
    s.gfx = None;
    Ok(())
}

fn report(v: &mut [f32]) {
    use windows::Win32::System::{ProcessStatus::*, Threading::*};
    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
    let (mut t, mut k, mut u) = Default::default();
    let mut cr = Default::default();
    unsafe {
        let _ = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as _, size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32);
        let _ = GetProcessTimes(GetCurrentProcess(), &mut cr, &mut t, &mut k, &mut u);
    }
    let cpu = |f: FILETIME| (((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64) as f64 / 1e7;
    let n = v.len().max(1);
    let secs: f32 = v.iter().sum::<f32>() / 1000.0;
    v.sort_by(f32::total_cmp);
    let q = |p: f32| v.get(((n - 1) as f32 * p) as usize).copied().unwrap_or(0.0);
    let s = format!(
        "frames {n} over {secs:.1}s = {:.1} fps | frame ms p50 {:.2} p95 {:.2} p99 {:.2} max {:.2} | cpu {:.2}s | working set {:.0} MB, private {:.0} MB",
        n as f32 / secs, q(0.5), q(0.95), q(0.99), q(1.0), cpu(k) + cpu(u), c.WorkingSetSize as f64 / 1048576.0, c.PrivateUsage as f64 / 1048576.0
    );
    let _ = std::fs::write(config::dir().join("bench.txt"), &s);
    println!("{s}");
}

fn main() {
    let a = Args(std::env::args().skip(1).collect());
    if let Err(e) = run(&a) {
        log!("fatal: {e}");
        eprintln!("{e}");
        let text = HSTRING::from(format!("Dashify couldn't start.\n\n{e}"));
        if a.get("--shot").is_none() {
            unsafe { MessageBoxW(None, &text, w!("Dashify"), MB_OK | MB_ICONERROR); }
        }
        std::process::exit(1);
    }
}
