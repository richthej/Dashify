//! A small immediate-mode toolkit. Widgets are functions that draw and report interaction in one
//! call; the only retained state is springs, scroll offsets and which widget has the pointer.
pub mod views;

use crate::gfx::canvas::{Align, Cmd, Font, Measurer, font};
use crate::gfx::{Pane};
use crate::prelude::*;
use std::collections::{HashMap, HashSet};

pub type Id = u64;
pub fn id(name: &str, n: usize) -> Id {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for b in name.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h.max(1)
}

pub const TITLE: Font = font(32, 600);
pub const HEAD: Font = font(20, 600);
pub const BODY: Font = font(14, 400);
pub const STRONG: Font = font(14, 600);
pub const SMALL: Font = font(12, 400);
pub const TINY: Font = font(11, 500);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Space, Enter, Escape, Backspace, Delete, Left, Right, Up, Down, Home, End, PageUp, PageDown, Tab, F11, Char(char),
}

#[derive(Default, Clone)]
pub struct Input {
    pub mouse: (f32, f32),
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub double: bool,
    pub right: bool,
    pub back: bool,
    pub wheel: f32,
    pub keys: Vec<(Key, bool, bool)>, // key, ctrl, shift
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Layer {
    #[default]
    Page,
    Chrome,
    Pop,
}

#[derive(Clone, Copy, Default)]
struct Spring {
    x: f32,
    v: f32,
    seen: u64,
}

#[derive(Default, Clone, Copy)]
pub struct Resp {
    pub hover: bool,
    /// Like `hover`, but also true over the controls that belong to this one.
    pub within: bool,
    pub held: bool,
    pub clicked: bool,
    pub double: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    Text,
}

#[derive(Default)]
pub struct Ui {
    pub input: Input,
    pub w: f32,
    pub h: f32,
    pub dt: f32,
    frame: u64,
    pub m: Measurer,
    pub page: Vec<Cmd>,
    pub chrome: Vec<Cmd>,
    pub pop: Vec<Cmd>,
    pub glass: Vec<Pane>,
    pub pop_glass: Vec<Pane>,
    pub layer: Layer,
    clips: Vec<Rect>,
    hits: Vec<(Layer, Id, Rect, Id)>,
    prev: Vec<(Layer, Id, Rect, Id)>,
    pub hot: Id,
    pub active: Id,
    /// Set while drawing what sits on top of a card or row, so the card knows the pointer is still on it.
    pub group: Id,
    hot_group: Id,
    active_group: Id,
    pub focus: Id,
    caret: usize,
    select_all: bool,
    springs: HashMap<Id, Spring>,
    pub scroll: HashMap<Id, (f32, f32)>,
    pub moving: bool,
    pub cursor: Cursor,
    /// Images on screen this frame (key = "size|url") and those already on the GPU.
    pub wants: Vec<String>,
    pub ready: HashSet<String>,
    pub alpha: f32,
    tip: Option<(String, Rect)>,
    pub still: bool,
    /// Seconds since start, stepped at 30 Hz, for things that shimmer while waiting.
    pub t: f32,
    clock: f32,
    /// Caret position of the focused field, for input methods.
    pub ime: Option<(f32, f32)>,
    // Remembered so things can animate out after their state is gone.
    pub last_sel: Rect,
    pub last_pop: Option<crate::app::Pop>,
    /// Where the open popover is, so messages keep clear of it.
    pub pop_at: Rect,
    pub last_toast: String,
    /// Content heights measured last frame, for pages too varied to compute up front.
    pub heights: HashMap<String, f32>,
    /// Widgets made while this is set can be clicked even with a popover open.
    pub over: bool,
}

impl Ui {
    pub fn begin(&mut self, w: f32, h: f32, dt: f32) {
        (self.w, self.h, self.dt) = (w, h, dt.min(0.05));
        self.frame += 1;
        self.clock = (self.clock + self.dt) % 3600.0;
        self.t = (self.clock * 30.0).floor() / 30.0;
        for v in [&mut self.page, &mut self.chrome, &mut self.pop] {
            v.clear();
        }
        self.glass.clear();
        self.pop_glass.clear();
        self.wants.clear();
        self.clips.clear();
        self.layer = Layer::Page;
        self.alpha = 1.0;
        self.moving = false;
        self.cursor = Cursor::Arrow;
        self.tip = None;
        self.ime = None;
        self.prev = std::mem::take(&mut self.hits);
        let m = self.input.mouse;
        // Later widgets sit on top of earlier ones; higher layers on top of lower ones.
        (self.hot, self.hot_group) = [Layer::Pop, Layer::Chrome, Layer::Page].iter()
            .find_map(|l| self.prev.iter().rev().find(|(k, _, r, _)| k == l && r.has(m)).map(|x| (x.1, x.3))).unwrap_or((0, 0));
        if self.input.pressed {
            (self.active, self.active_group) = (self.hot, self.hot_group);
            if self.focus != 0 && self.hot != self.focus {
                self.focus = 0;
            }
        }
    }
    pub fn end(&mut self) {
        if self.input.released {
            (self.active, self.active_group) = (0, 0);
        }
        let f = self.frame;
        if f.is_multiple_of(300) {
            self.springs.retain(|_, s| f - s.seen < 300);
        }
        self.input.pressed = false;
        self.input.released = false;
        self.input.double = false;
        self.input.right = false;
        self.input.back = false;
        self.input.wheel = 0.0;
        self.input.keys.clear();
        self.input.text.clear();
    }
    /// Everything the pointer can land on; the rest of the top strip drags the window.
    pub fn solids(&self) -> Vec<Rect> {
        self.hits.iter().map(|h| h.2).collect()
    }

    fn out(&mut self) -> &mut Vec<Cmd> {
        match self.layer {
            Layer::Page => &mut self.page,
            Layer::Chrome => &mut self.chrome,
            Layer::Pop => &mut self.pop,
        }
    }
    pub fn pane(&mut self, mut p: Pane) {
        p.alpha *= self.alpha;
        if self.layer == Layer::Pop { self.pop_glass.push(p) } else { self.glass.push(p) }
    }
    pub fn push(&mut self, r: Rect) {
        let c = self.clips.last().map(|c| c.clip(r)).unwrap_or(r);
        self.clips.push(c);
        self.out().push(Cmd::Push(c));
    }
    pub fn unclip(&mut self) {
        self.clips.pop();
        self.out().push(Cmd::Pop);
    }
    pub fn visible(&self, r: Rect) -> bool {
        let c = self.clips.last().copied().unwrap_or(rect(0.0, 0.0, self.w, self.h)).clip(r);
        c.w > 0.0 && c.h > 0.0
    }

    // ---- drawing ----
    pub fn fill(&mut self, r: Rect, radius: f32, c: Color) {
        let c = c.a(self.alpha);
        self.out().push(Cmd::Fill { r, radius, c });
    }
    pub fn stroke(&mut self, r: Rect, radius: f32, c: Color, w: f32) {
        let c = c.a(self.alpha);
        self.out().push(Cmd::Stroke { r, radius, c, w });
    }
    pub fn fade(&mut self, r: Rect, radius: f32, a: Color, b: Color, across: bool) {
        let (a, b) = (a.a(self.alpha), b.a(self.alpha));
        self.out().push(Cmd::Fade { r, radius, a, b, across });
    }
    pub fn text(&mut self, s: &str, r: Rect, f: Font, c: Color) {
        self.text_in(s, r, f, c, Align::Left);
    }
    pub fn text_in(&mut self, s: &str, r: Rect, f: Font, c: Color, align: Align) {
        if self.visible(r) && !s.is_empty() {
            let c = c.a(self.alpha);
            self.out().push(Cmd::Text { s: s.into(), r, f, c, align, lines: 1 });
        }
    }
    pub fn para(&mut self, s: &str, r: Rect, f: Font, c: Color, lines: u8) {
        let c = c.a(self.alpha);
        self.out().push(Cmd::Text { s: s.into(), r, f, c, align: Align::Left, lines: lines.max(2) });
    }
    pub fn icon(&mut self, code: char, r: Rect, size: f32, c: Color) {
        let c = c.a(self.alpha);
        self.out().push(Cmd::Icon { code, r, size, c });
    }
    pub fn mark(&mut self, i: usize, r: Rect, c: Color) {
        let c = c.a(self.alpha);
        self.out().push(Cmd::Mark { i, r, c });
    }
    /// A cover that fades in when it arrives, over a quiet placeholder.
    pub fn image(&mut self, url: &str, size: u32, r: Rect, radius: f32) {
        if !self.visible(r) {
            return;
        }
        let key = format!("{size}|{url}");
        let have = !url.is_empty() && self.ready.contains(&key);
        let a = self.anim(id(&key, 7), have as u32 as f32, 14.0, 1.0);
        if a < 0.99 {
            self.fill(r, radius, WHITE.a(0.07 * (1.0 - a)));
            if url.is_empty() {
                self.icon('\u{EC4F}', r, r.w * 0.34, INK.a(0.28));
            }
        }
        if !url.is_empty() {
            if have {
                let alpha = a * self.alpha;
                self.out().push(Cmd::Image { key: key.clone(), r, radius, alpha });
            }
            self.wants.push(key);
        }
    }

    // ---- motion ----
    /// Springs a value towards `target`. `freq` is stiffness in rad/s, `damp` 1.0 never overshoots.
    pub fn anim(&mut self, k: Id, target: f32, freq: f32, damp: f32) -> f32 {
        let (dt, frame) = (self.dt, self.frame);
        let still = self.still;
        let s = self.springs.entry(k).or_insert(Spring { x: target, v: 0.0, seen: frame });
        // Off-screen for a while: no stale motion on return.
        if frame - s.seen > 2 || still {
            (s.x, s.v) = (target, 0.0);
        }
        s.seen = frame;
        let n = ((dt * freq * 2.0).ceil() as i32).clamp(1, 16);
        let h = dt / n as f32;
        for _ in 0..n {
            s.v += (-(s.x - target) * freq * freq - 2.0 * damp * freq * s.v) * h;
            s.x += s.v * h;
        }
        let eps = 0.001 * target.abs().max(1.0);
        if (s.x - target).abs() < eps && s.v.abs() < eps * 8.0 {
            (s.x, s.v) = (target, 0.0);
        } else {
            self.moving = true;
        }
        s.x
    }
    /// Puts a spring somewhere at rest, so it eases from there.
    pub fn place(&mut self, k: Id, x: f32) {
        self.springs.insert(k, Spring { x, v: 0.0, seen: self.frame });
    }
    /// A rectangle whose leading edge outruns its trailing edge, so it stretches like a droplet.
    pub fn droplet(&mut self, k: Id, r: Rect) -> Rect {
        let was = self.springs.get(&(k ^ 0x51)).map(|s| s.x).unwrap_or(r.y);
        let wasx = self.springs.get(&(k ^ 0x53)).map(|s| s.x).unwrap_or(r.x);
        let (fast, slow) = (30.0, 17.0);
        let (ft, fb) = if r.y < was { (fast, slow) } else { (slow, fast) };
        let (fl, fr) = if r.x < wasx { (fast, slow) } else { (slow, fast) };
        let t = self.anim(k ^ 0x51, r.y, ft, 0.82);
        let b = self.anim(k ^ 0x52, r.bottom(), fb, 0.82);
        let l = self.anim(k ^ 0x53, r.x, fl, 0.82);
        let rr = self.anim(k ^ 0x54, r.right(), fr, 0.82);
        // Conserve volume a little: stretched drops get thinner.
        let sy = ((b - t).max(1.0) / r.h.max(1.0)).max(1.0);
        let sx = ((rr - l).max(1.0) / r.w.max(1.0)).max(1.0);
        let (px, py) = ((1.0 - 1.0 / sy.sqrt()) * r.w * 0.16, (1.0 - 1.0 / sx.sqrt()) * r.h * 0.30);
        rect(l + px, t + py, (rr - l - 2.0 * px).max(2.0), (b - t - 2.0 * py).max(2.0))
    }

    // ---- interaction ----
    /// Where a control could be clicked in the last frame, for tests.
    #[cfg(test)]
    pub fn zone(&self, k: Id) -> Option<Rect> {
        self.hits.iter().chain(&self.prev).find(|z| z.1 == k).map(|z| z.2)
    }
    pub fn hit(&mut self, k: Id, r: Rect) -> Resp {
        let c = self.clips.last().map(|c| c.clip(r)).unwrap_or(r);
        if self.alpha > 0.35 {
            self.hits.push((if self.over { Layer::Pop } else { self.layer }, k, c, self.group));
        }
        let hover = self.hot == k && (self.active == 0 || self.active == k);
        let own = self.active == k;
        Resp {
            hover,
            within: (self.hot == k || self.hot_group == k) && (self.active == 0 || own || self.active_group == k),
            held: own && self.input.down,
            clicked: own && self.input.released && self.hot == k,
            double: hover && self.input.double,
        }
    }
    pub fn button(&mut self, k: Id, r: Rect) -> Resp {
        let h = self.hit(k, r);
        if h.hover {
            self.cursor = Cursor::Hand;
        }
        h
    }
    /// Icon button. Returns the response; `on` tints it with the accent.
    pub fn icon_button(&mut self, name: &str, code: char, r: Rect, size: f32, c: Color, tip: &str) -> Resp {
        let k = id(name, 0);
        let h = self.button(k, r);
        let a = self.anim(k ^ 1, h.hover as u32 as f32, 24.0, 1.0);
        let s = self.anim(k ^ 2, if h.held { 0.86 } else { 1.0 }, 34.0, 0.55);
        let side = r.w.min(r.h);
        self.fill(rect(r.cx() - side / 2.0, r.cy() - side / 2.0, side, side), side / 2.0, WHITE.a(0.11 * a));
        self.icon(code, r, size * s, c.mix(WHITE.a(c.3.max(0.92)), a * 0.6));
        self.tooltip(k, h.hover, tip, r);
        h
    }
    pub fn tooltip(&mut self, k: Id, hover: bool, tip: &str, r: Rect) {
        // Waits before showing: a slow spring crossing a threshold.
        let t = self.anim(k ^ 3, hover as u32 as f32, 4.5, 1.0);
        if hover && t > 0.86 && !tip.is_empty() {
            self.tip = Some((tip.into(), r));
        }
    }
    pub fn draw_tooltip(&mut self) {
        let Some((s, r)) = self.tip.take() else { return };
        let w = self.m.width(&s, SMALL) + 22.0;
        let x = (r.cx() - w / 2.0).clamp(8.0, (self.w - w - 8.0).max(8.0));
        let y = if r.y > 60.0 { r.y - 38.0 } else { r.bottom() + 8.0 };
        let b = rect(x, y, w, 28.0);
        let was = std::mem::replace(&mut self.layer, Layer::Pop);
        self.fill(b, 14.0, Color(0.07, 0.08, 0.10, 0.92));
        self.stroke(b.inset(0.5), 13.5, WHITE.a(0.14), 1.0);
        self.text_in(&s, b, SMALL, INK, Align::Center);
        self.layer = was;
    }
    /// Solid pill for the one main action in a place; quiet pill otherwise.
    pub fn pill(&mut self, name: &str, label: &str, icon: Option<char>, x: f32, y: f32, main: bool) -> (Resp, f32) {
        let k = id(name, 0);
        let tw = self.m.width(label, STRONG);
        let w = tw + if icon.is_some() { 26.0 } else { 0.0 } + 40.0;
        let r = rect(x, y, w, 42.0);
        let h = self.button(k, r);
        let a = self.anim(k ^ 1, h.hover as u32 as f32, 24.0, 1.0);
        let s = self.anim(k ^ 2, if h.held { 0.955 } else { 1.0 }, 34.0, 0.55);
        let b = r.scaled(s);
        let fg = if main {
            self.fill(b, 21.0, INK.a(0.92 + 0.08 * a));
            Color(0.05, 0.06, 0.08, 1.0)
        } else {
            self.fill(b, 21.0, WHITE.a(0.10 + 0.07 * a));
            self.stroke(b.inset(0.5), 20.5, WHITE.a(0.10 + 0.08 * a), 1.0);
            INK
        };
        let mut tx = x + 20.0;
        if let Some(i) = icon {
            self.icon(i, rect(tx - 2.0, y, 20.0, 42.0), 14.0, fg);
            tx += 26.0;
        }
        self.text(label, rect(tx, y, tw + 4.0, 42.0), STRONG, fg);
        (h, w)
    }
    /// A choice above a list. The one that is on carries a cross: pressing it again turns it off.
    pub fn chip(&mut self, name: &str, label: &str, x: f32, y: f32, on: bool) -> Resp {
        let k = id(name, 0);
        let r = rect(x, y, self.chip_w(label, on), 34.0);
        let h = self.button(k, r);
        let a = self.anim(k ^ 1, h.hover as u32 as f32, 24.0, 1.0);
        let v = self.anim(k ^ 4, on as u32 as f32, 26.0, 1.0);
        let s = self.anim(k ^ 2, if h.held { 0.955 } else { 1.0 }, 34.0, 0.55);
        let b = r.scaled(s);
        self.fill(b, 17.0, WHITE.a(0.09 + 0.07 * a).mix(INK.a(0.92 + 0.08 * a), v));
        self.stroke(b.inset(0.5), 16.5, WHITE.a((0.10 + 0.08 * a) * (1.0 - v)), 1.0);
        let fg = INK.mix(Color(0.05, 0.06, 0.08, 1.0), v);
        self.text(label, rect(x + 15.0, y, r.w - 26.0, 34.0), BODY, fg);
        if on { self.icon('\u{E711}', rect(r.right() - 27.0, y, 14.0, 34.0), 9.0, fg) }
        h
    }
    pub fn chip_w(&mut self, label: &str, on: bool) -> f32 {
        self.m.width(label, BODY) + if on { 48.0 } else { 30.0 }
    }
    /// Horizontal slider; returns a new 0..1 value while dragged. `bead` receives the thumb centre.
    pub fn slider(&mut self, name: &str, r: Rect, v: f32, c: Color) -> (Option<f32>, bool, (f32, f32), f32) {
        let k = id(name, 0);
        let h = self.button(k, rect(r.x - 8.0, r.cy() - 12.0, r.w + 16.0, 24.0));
        let live = h.held || (self.active == k && self.input.released);
        let nv = ((self.input.mouse.0 - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
        let shown = if live { nv } else { v.clamp(0.0, 1.0) };
        // Quarter-pixel steps: a finer creep can't be seen but would repaint the whole layer every frame.
        let at = (r.w * shown * 4.0).round() / 4.0;
        let grow = self.anim(k ^ 1, (h.hover || h.held) as u32 as f32, 26.0, 0.7);
        let th = 4.0 + 1.5 * grow;
        let t = rect(r.x, r.cy() - th / 2.0, r.w, th);
        self.fill(t, th / 2.0, WHITE.a(0.20));
        self.fill(rect(t.x, t.y, at.max(th), th), th / 2.0, c);
        (live.then_some(nv), h.held, (r.x + at, r.cy()), grow)
    }
    /// Segmented choice with a liquid selection; `None` until something else is picked.
    pub fn segmented(&mut self, name: &str, x: f32, y: f32, labels: &[&str], at: usize) -> Option<usize> {
        let ws: Vec<f32> = labels.iter().map(|l| self.m.width(l, STRONG) + 34.0).collect();
        let bar = rect(x, y, ws.iter().sum::<f32>() + 8.0, 40.0);
        self.fill(bar, 20.0, WHITE.a(0.08));
        self.stroke(bar.inset(0.5), 19.5, WHITE.a(0.08), 1.0);
        let sx = x + 4.0 + ws[..at].iter().sum::<f32>();
        let d = self.droplet(id(name, 999), rect(sx, y + 4.0, ws[at], 32.0));
        self.fill(d, 16.0, WHITE.a(0.20));
        self.stroke(d.inset(0.5), 15.5, WHITE.a(0.16), 1.0);
        let (mut cx, mut hit) = (x + 4.0, None);
        for (i, l) in labels.iter().enumerate() {
            let r = rect(cx, y, ws[i], 40.0);
            let h = self.button(id(name, i), r);
            if h.clicked && i != at {
                hit = Some(i);
            }
            self.text_in(l, r, STRONG, if i == at { INK } else { INK2.a(if h.hover { 1.25 } else { 1.0 }) }, Align::Center);
            cx += ws[i];
        }
        hit
    }

    /// Single-line text field. Returns true when Enter was pressed.
    pub fn field(&mut self, name: &str, r: Rect, value: &mut String, hint: &str) -> bool {
        self.field_as(name, r, value, hint, false)
    }
    /// A `secret` field shows dots and never puts its contents on the clipboard.
    pub fn field_as(&mut self, name: &str, r: Rect, value: &mut String, hint: &str, secret: bool) -> bool {
        let k = id(name, 0);
        let show = |s: &str| if secret { "•".repeat(s.chars().count()) } else { s.to_string() };
        let h = self.hit(k, r);
        if h.hover {
            self.cursor = Cursor::Text;
        }
        let (mut enter, focused) = (false, self.focus == k);
        if self.active == k && self.input.pressed {
            self.focus = k;
            let mut at = value.len();
            for (i, _) in value.char_indices() {
                if r.x + self.m.width(&show(&value[..i]), BODY) + 4.0 > self.input.mouse.0 {
                    at = i;
                    break;
                }
            }
            self.caret = at;
            self.select_all = false;
        }
        if focused {
            self.caret = self.caret.min(value.len());
            while !value.is_char_boundary(self.caret) {
                self.caret -= 1;
            }
            let back = |s: &str, c: usize| s[..c].char_indices().next_back().map(|x| x.0).unwrap_or(0);
            for (key, ctrl, _) in std::mem::take(&mut self.input.keys) {
                match key {
                    Key::Enter => enter = true,
                    Key::Escape => self.focus = 0,
                    Key::Backspace | Key::Delete if self.select_all => { value.clear(); self.caret = 0; self.select_all = false; }
                    Key::Backspace if self.caret > 0 => {
                        let p = if ctrl { value[..self.caret].trim_end().rfind(' ').map(|i| i + 1).unwrap_or(0) } else { back(value, self.caret) };
                        value.replace_range(p..self.caret, "");
                        self.caret = p;
                    }
                    Key::Delete if self.caret < value.len() => { value.remove(self.caret); }
                    Key::Left => { self.caret = back(value, self.caret); self.select_all = false; }
                    Key::Right => { self.caret += value[self.caret..].chars().next().map(char::len_utf8).unwrap_or(0); self.select_all = false; }
                    Key::Home => { self.caret = 0; self.select_all = false; }
                    Key::End => { self.caret = value.len(); self.select_all = false; }
                    Key::Char('A') if ctrl => self.select_all = !value.is_empty(),
                    Key::Char('C') if ctrl => if !secret { crate::win::copy(value) },
                    Key::Char('V') if ctrl => self.input.text = crate::win::paste().lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(", "),
                    _ => {}
                }
            }
            let t: String = std::mem::take(&mut self.input.text).chars().filter(|c| !c.is_control()).collect();
            if !t.is_empty() && value.len() + t.len() < 4000 {
                if self.select_all { value.clear(); self.caret = 0; self.select_all = false; }
                value.insert_str(self.caret, &t);
                self.caret += t.len();
            }
        }
        self.push(r);
        if value.is_empty() {
            self.text(hint, r, BODY, INK3);
        }
        let shown = show(value);
        let cx = if focused { self.m.width(&show(&value[..self.caret.min(value.len())]), BODY) } else { 0.0 };
        let slide = if focused { (cx + 6.0 - r.w).max(0.0) } else { 0.0 };
        if focused && self.select_all {
            let w = self.m.width(&shown, BODY);
            self.fill(rect(r.x - slide, r.cy() - 11.0, w, 22.0), 4.0, WHITE.a(0.25));
        }
        let tw = self.m.width(&shown, BODY) + 8.0;
        self.text(&shown, rect(r.x - slide, r.y, tw.max(r.w), r.h), BODY, INK);
        if focused && !self.select_all {
            self.fill(rect(r.x - slide + cx + 0.5, r.cy() - 9.0, 1.5, 18.0), 0.7, INK);
            self.ime = Some((r.x - slide + cx, r.cy() + 9.0));
        }
        self.unclip();
        enter
    }

    /// Scroll area: returns the eased offset. Call before drawing its contents.
    pub fn scroller(&mut self, name: &str, r: Rect, content: f32) -> f32 {
        let k = id(name, 0);
        let max = (content - r.h).max(0.0);
        let over = r.has(self.input.mouse) && self.layer_at(self.input.mouse) <= self.layer as u8;
        let wheel = if over { self.input.wheel } else { 0.0 };
        let paged: f32 = if self.focus == 0 && self.layer == Layer::Page {
            self.input.keys.iter().map(|k| match k.0 { Key::PageDown => r.h * 0.8, Key::PageUp => -r.h * 0.8, Key::Home => -1e7, Key::End => 1e7, _ => 0.0 }).sum()
        } else { 0.0 };
        let e = self.scroll.entry(k).or_insert((0.0, 0.0));
        e.1 = (e.1 - wheel * 108.0 + paged).clamp(0.0, max);
        let t = e.1;
        let x = self.anim(k ^ 5, t, 20.0, 1.0);
        self.scroll.insert(k, (x, t));
        x
    }
    fn layer_at(&self, p: (f32, f32)) -> u8 {
        [Layer::Pop, Layer::Chrome].iter().find(|l| self.prev.iter().any(|(k, _, r, _)| k == *l && r.has(p))).map(|l| *l as u8).unwrap_or(0)
    }
    pub fn scrollbar(&mut self, name: &str, r: Rect, content: f32) {
        if content <= r.h + 1.0 {
            return;
        }
        let k = id(name, 0);
        let (x, _) = self.scroll.get(&k).copied().unwrap_or_default();
        let track = rect(r.right() - 10.0, r.y, 10.0, r.h);
        let h = (r.h * r.h / content).max(36.0);
        let g = self.hit(k ^ 9, track);
        let max = content - r.h;
        if g.held {
            let t = ((self.input.mouse.1 - r.y - h / 2.0) / (r.h - h).max(1.0)).clamp(0.0, 1.0) * max;
            self.scroll.insert(k, (x, t));
            self.moving = true;
        }
        let near = r.has(self.input.mouse) && self.input.mouse.0 > r.right() - 60.0;
        let a = self.anim(k ^ 10, (near || g.held) as u32 as f32, 10.0, 1.0);
        let w = 3.0 + 3.0 * a;
        self.fill(rect(track.right() - w - 2.0, r.y + (r.h - h) * (x / max).clamp(0.0, 1.0), w, h), w / 2.0, WHITE.a(0.16 + 0.22 * a));
    }
}
