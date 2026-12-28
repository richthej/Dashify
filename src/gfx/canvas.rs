//! Direct2D/DirectWrite layer. The UI records `Cmd`s; this replays them onto a texture.
use crate::prelude::*;
use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Font {
    /// Size in tenths of a logical pixel.
    pub size10: u16,
    pub weight: u16,
}
pub const fn font(size: u16, weight: u16) -> Font {
    Font { size10: size * 10, weight }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Fill { r: Rect, radius: f32, c: Color },
    Stroke { r: Rect, radius: f32, c: Color, w: f32 },
    /// Two-stop linear gradient; vertical unless `across`.
    Fade { r: Rect, radius: f32, a: Color, b: Color, across: bool },
    Text { s: String, r: Rect, f: Font, c: Color, align: Align, lines: u8 },
    Icon { code: char, r: Rect, size: f32, c: Color },
    Mark { i: usize, r: Rect, c: Color },
    Image { key: String, r: Rect, radius: f32, alpha: f32 },
    Push(Rect),
    Pop,
}

#[derive(PartialEq, Eq, Hash, Clone)]
struct TextKey {
    s: String,
    f: Font,
    w: i32,
    align: Align,
    lines: u8,
}
struct Laid {
    layout: IDWriteTextLayout,
    used: u64,
}
struct Pic {
    brush: ID2D1BitmapBrush1,
    size: f32,
    used: u64,
}

pub struct Canvas {
    ctx: ID2D1DeviceContext,
    dw: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    formats: HashMap<(Font, Align, bool), IDWriteTextFormat>,
    icon_formats: HashMap<u32, IDWriteTextFormat>,
    layouts: HashMap<TextKey, Laid>,
    images: HashMap<String, Pic>,
    marks: Vec<ID2D1PathGeometry1>,
    variable: bool,
    icon_font: &'static str,
    frame: u64,
}

const MAX_IMAGES: usize = 140;

fn d2rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}
fn d2col(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 }
}
fn rr(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    let q = radius.min(r.w / 2.0).min(r.h / 2.0);
    D2D1_ROUNDED_RECT { rect: d2rect(r), radiusX: q, radiusY: q }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn has_font(dw: &IDWriteFactory, name: &str) -> bool {
    unsafe {
        let mut coll = None;
        let _ = dw.GetSystemFontCollection(&mut coll, false);
        let (mut i, mut ok) = (0, Default::default());
        coll.map(|c| c.FindFamilyName(&HSTRING::from(name), &mut i, &mut ok).is_ok() && ok.as_bool()).unwrap_or(false)
    }
}
fn family(variable: bool, f: Font) -> &'static str {
    match (variable, f.size10) {
        (false, _) => "Segoe UI",
        (_, 0..=115) => "Segoe UI Variable Small",
        (_, 116..=195) => "Segoe UI Variable Text",
        _ => "Segoe UI Variable Display",
    }
}
/// Large type is set tighter, as display sizes should be.
fn tighten(l: &IDWriteTextLayout, f: Font, len: u32) {
    let size = f.size10 as f32 / 10.0;
    if size >= 24.0 && let Ok(l1) = l.cast::<IDWriteTextLayout1>() {
        let _ = unsafe { l1.SetCharacterSpacing(0.0, -size * 0.018, 0.0, DWRITE_TEXT_RANGE { startPosition: 0, length: len }) };
    }
}

/// Measures single lines of text; owned by the UI so layout never needs the renderer.
pub struct Measurer {
    dw: IDWriteFactory,
    variable: bool,
    formats: HashMap<Font, IDWriteTextFormat>,
    widths: HashMap<Font, HashMap<String, f32>>,
}
impl Default for Measurer {
    fn default() -> Self {
        let dw: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.expect("DirectWrite");
        Measurer { variable: has_font(&dw, "Segoe UI Variable Display"), dw, formats: HashMap::new(), widths: HashMap::new() }
    }
}
impl Measurer {
    pub fn width(&mut self, s: &str, f: Font) -> f32 {
        let seen = self.widths.entry(f).or_default();
        if let Some(w) = seen.get(s) {
            return *w;
        }
        if seen.len() > 3000 {
            seen.clear();
        }
        let (dw, variable, text) = (&self.dw, self.variable, wide(s));
        let measure = || -> Result<f32> {
            unsafe {
                if !self.formats.contains_key(&f) {
                    let t = dw.CreateTextFormat(&HSTRING::from(family(variable, f)), None, DWRITE_FONT_WEIGHT(f.weight as i32), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, f.size10 as f32 / 10.0, w!(""))?;
                    t.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    self.formats.insert(f, t);
                }
                let l = dw.CreateTextLayout(&text, &self.formats[&f], 1e5, 100.0)?;
                tighten(&l, f, text.len() as u32);
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m)?;
                Ok(m.widthIncludingTrailingWhitespace)
            }
        };
        let w = { let mut measure = measure; measure().unwrap_or(0.0) };
        self.widths.get_mut(&f).unwrap().insert(s.into(), w);
        w
    }
}

impl Canvas {
    pub fn new(dxgi: &IDXGIDevice1) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dev = factory.CreateDevice(dxgi)?;
            let ctx = dev.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let variable = has_font(&dw, "Segoe UI Variable Display");
            let icon_font = if has_font(&dw, "Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
            let brush = ctx.CreateSolidColorBrush(&d2col(WHITE), None)?;
            let base: ID2D1Factory = factory.cast()?;
            let round = base.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 10.0, ..Default::default()
                },
                None,
            )?;
            let marks = MARKS.iter().map(|m| path(&factory, m)).collect::<Result<_>>()?;
            Ok(Canvas {
                ctx, dw, brush, round, formats: HashMap::new(), icon_formats: HashMap::new(), layouts: HashMap::new(),
                images: HashMap::new(), marks, variable, icon_font, frame: 0,
            })
        }
    }

    pub fn ctx_release_target(&self) {
        unsafe { self.ctx.SetTarget(None) };
    }

    pub fn target_for(&self, tex: &ID3D11Texture2D, scale: f32) -> Result<ID2D1Bitmap1> {
        unsafe {
            let surf: IDXGISurface = tex.cast()?;
            let p = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0 * scale, dpiY: 96.0 * scale,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: Default::default(),
            };
            self.ctx.CreateBitmapFromDxgiSurface(&surf, Some(&p))
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
        if self.frame.is_multiple_of(240) {
            let f = self.frame;
            self.layouts.retain(|_, l| f - l.used < 480);
        }
        while self.images.len() > MAX_IMAGES {
            let k = self.images.iter().min_by_key(|(_, p)| p.used).map(|(k, _)| k.clone()).unwrap();
            self.images.remove(&k);
        }
    }

    /// Also marks the image as in use, so covers on a cached layer are not evicted.
    pub fn has_image(&mut self, key: &str) -> bool {
        let f = self.frame;
        self.images.get_mut(key).map(|p| p.used = f).is_some()
    }

    pub fn put_image(&mut self, key: &str, size: u32, px: &[u8]) -> Result<()> {
        unsafe {
            let p = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0, dpiY: 96.0, ..Default::default()
            };
            let bmp = self.ctx.CreateBitmap(D2D_SIZE_U { width: size, height: size }, Some(px.as_ptr() as _), size * 4, &p)?;
            let bp = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            };
            let brush = self.ctx.CreateBitmapBrush(&bmp, Some(&bp), None)?;
            self.images.insert(key.into(), Pic { brush, size: size as f32, used: self.frame });
        }
        Ok(())
    }

    fn format(&mut self, f: Font, align: Align, wrap: bool) -> Result<IDWriteTextFormat> {
        if let Some(t) = self.formats.get(&(f, align, wrap)) {
            return Ok(t.clone());
        }
        unsafe {
            let t = self.dw.CreateTextFormat(
                &HSTRING::from(family(self.variable, f)), None, DWRITE_FONT_WEIGHT(f.weight as i32), DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL, f.size10 as f32 / 10.0, w!(""),
            )?;
            t.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            t.SetParagraphAlignment(if wrap { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_CENTER })?;
            t.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
            let sign = self.dw.CreateEllipsisTrimmingSign(&t)?;
            t.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &sign)?;
            self.formats.insert((f, align, wrap), t.clone());
            Ok(t)
        }
    }

    fn make_layout(&mut self, s: &str, f: Font, w: f32, h: f32, align: Align, wrap: bool) -> Result<IDWriteTextLayout> {
        let fmt = self.format(f, align, wrap)?;
        let text = wide(s);
        unsafe {
            let l = self.dw.CreateTextLayout(&text, &fmt, w.max(1.0), h.max(1.0))?;
            tighten(&l, f, text.len() as u32);
            Ok(l)
        }
    }

    pub fn draw(&mut self, target: &ID2D1Bitmap1, cmds: &[Cmd], scale: f32, clear: bool) -> Result<()> {
        if cmds.is_empty() && !clear {
            return Ok(());
        }
        unsafe {
            self.ctx.SetTarget(target);
            self.ctx.SetDpi(96.0 * scale, 96.0 * scale);
            self.ctx.BeginDraw();
            if clear {
                self.ctx.Clear(None);
            }
            let mut depth = 0;
            for c in cmds {
                match c {
                    Cmd::Push(r) => {
                        self.ctx.PushAxisAlignedClip(&d2rect(*r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        depth += 1;
                    }
                    Cmd::Pop => {
                        if depth > 0 {
                            self.ctx.PopAxisAlignedClip();
                            depth -= 1;
                        }
                    }
                    Cmd::Fill { r, radius, c } => {
                        self.brush.SetColor(&d2col(*c));
                        if *radius > 0.0 {
                            self.ctx.FillRoundedRectangle(&rr(*r, *radius), &self.brush);
                        } else {
                            self.ctx.FillRectangle(&d2rect(*r), &self.brush);
                        }
                    }
                    Cmd::Stroke { r, radius, c, w } => {
                        self.brush.SetColor(&d2col(*c));
                        self.ctx.DrawRoundedRectangle(&rr(*r, *radius), &self.brush, *w, None);
                    }
                    Cmd::Fade { r, radius, a, b, across } => {
                        let stops = [
                            D2D1_GRADIENT_STOP { position: 0.0, color: d2col(*a) },
                            D2D1_GRADIENT_STOP { position: 1.0, color: d2col(*b) },
                        ];
                        let base: &ID2D1RenderTarget = &self.ctx;
                        let col = base.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
                        let end = if *across { Vector2 { X: r.right(), Y: r.y } } else { Vector2 { X: r.x, Y: r.bottom() } };
                        let g = self.ctx.CreateLinearGradientBrush(
                            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2 { X: r.x, Y: r.y }, endPoint: end }, None, &col,
                        )?;
                        self.ctx.FillRoundedRectangle(&rr(*r, *radius), &g);
                    }
                    Cmd::Text { s, r, f, c, align, lines } => self.text(s, *r, *f, *c, *align, *lines)?,
                    Cmd::Icon { code, r, size, c } => self.icon(*code, *r, *size, *c)?,
                    Cmd::Mark { i, r, c } => {
                        let s = r.w / 24.0;
                        self.brush.SetColor(&d2col(*c));
                        self.ctx.SetTransform(&Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: r.x, M32: r.y });
                        let base: &ID2D1RenderTarget = &self.ctx;
                        base.DrawGeometry(&self.marks[*i], &self.brush, 1.7, &self.round);
                        self.ctx.SetTransform(&Matrix3x2::identity());
                    }
                    Cmd::Image { key, r, radius, alpha } => {
                        if let Some(p) = self.images.get_mut(key) {
                            p.used = self.frame;
                            let s = r.w / p.size;
                            p.brush.SetTransform(&Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: r.x, M32: r.y });
                            p.brush.SetOpacity(*alpha);
                            self.ctx.FillRoundedRectangle(&rr(*r, *radius), &p.brush);
                        }
                    }
                }
            }
            while depth > 0 {
                self.ctx.PopAxisAlignedClip();
                depth -= 1;
            }
            self.ctx.EndDraw(None, None)?;
            self.ctx.SetTarget(None);
        }
        Ok(())
    }

    unsafe fn text(&mut self, s: &str, r: Rect, f: Font, c: Color, align: Align, lines: u8) -> Result<()> {
        if s.is_empty() || c.3 < 0.004 || r.w < 1.0 {
            return Ok(());
        }
        let key = TextKey { s: s.into(), f, w: (r.w * 2.0) as i32, align, lines };
        let frame = self.frame;
        if !self.layouts.contains_key(&key) {
            let line = f.size10 as f32 / 10.0 * 1.34;
            let h = if lines > 1 { line * lines as f32 } else { line };
            let layout = self.make_layout(s, f, r.w, h, align, lines > 1)?;
            self.layouts.insert(key.clone(), Laid { layout, used: frame });
        }
        let l = self.layouts.get_mut(&key).unwrap();
        l.used = frame;
        let y = if lines > 1 { r.y } else { r.cy() - f.size10 as f32 / 10.0 * 0.67 };
        unsafe {
            self.brush.SetColor(&d2col(c));
            let base: &ID2D1RenderTarget = &self.ctx;
            base.DrawTextLayout(Vector2 { X: r.x, Y: y }, &l.layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        }
        Ok(())
    }

    unsafe fn icon(&mut self, code: char, r: Rect, size: f32, c: Color) -> Result<()> {
        if c.3 < 0.004 {
            return Ok(());
        }
        unsafe {
            // Quarter-pixel buckets keep springy icon scaling smooth without unbounded formats.
            let k = (size * 4.0).round().max(4.0) as u32;
            if !self.icon_formats.contains_key(&k) {
                let t = self.dw.CreateTextFormat(
                    &HSTRING::from(self.icon_font), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL, k as f32 / 4.0, w!(""),
                )?;
                t.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                t.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                t.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                self.icon_formats.insert(k, t);
            }
            let fmt = &self.icon_formats[&k];
            self.brush.SetColor(&d2col(c));
            let mut b = [0u16; 2];
            let t = code.encode_utf16(&mut b);
            self.ctx.DrawText(t, fmt, &d2rect(r), &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
        Ok(())
    }
}

/// Visualizer marks on a 24-unit grid. M/L/C as in SVG, absolute coordinates only.
const MARKS: [&str; 6] = [
    "M 3 9.5 C 6 5.5 9 5.5 12 9.5 C 15 13.5 18 13.5 21 9.5 M 3 16 C 6 12 9 12 12 16 C 15 20 18 20 21 16",
    "M 12 3 L 13.8 8 L 18.4 5.6 L 16 10.2 L 21 12 L 16 13.8 L 18.4 18.4 L 13.8 16 L 12 21 L 10.2 16 L 5.6 18.4 L 8 13.8 L 3 12 L 8 10.2 L 5.6 5.6 L 10.2 8 L 12 3",
    "M 9 4 C 12.5 8.4 14 10.6 14 13 C 14 15.8 11.8 18 9 18 C 6.2 18 4 15.8 4 13 C 4 10.6 5.5 8.4 9 4 M 18 13 C 19.4 14.9 20.2 16 20.2 17.2 C 20.2 18.5 19.2 19.4 18 19.4 C 16.8 19.4 15.8 18.5 15.8 17.2 C 15.8 16 16.6 14.9 18 13",
    "M 5 5 L 5 19 M 9.7 8 L 9.7 16 M 14.3 4 L 14.3 20 M 19 7 L 19 17",
    "M 12 10 C 13.1 10 14 10.9 14 12 C 14 13.1 13.1 14 12 14 C 10.9 14 10 13.1 10 12 C 10 10.9 10.9 10 12 10 M 12 6 C 15.3 6 18 8.7 18 12 C 18 15.3 15.3 18 12 18 C 8.7 18 6 15.3 6 12 C 6 8.7 8.7 6 12 6 M 3.6 7.6 C 2.2 10.4 2.2 13.6 3.6 16.4 M 20.4 7.6 C 21.8 10.4 21.8 13.6 20.4 16.4",
    "M 12 3.5 C 16.7 3.5 20.5 7.3 20.5 12 C 20.5 16.7 16.7 20.5 12 20.5 C 7.3 20.5 3.5 16.7 3.5 12 C 3.5 7.3 7.3 3.5 12 3.5 M 12 8 C 14.2 8 16 9.8 16 12 C 16 14.2 14.2 16 12 16 C 9.8 16 8 14.2 8 12 C 8 9.8 9.8 8 12 8",
];

fn path(f: &ID2D1Factory1, src: &str) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let g = f.CreatePathGeometry()?;
        let s = g.Open()?;
        let toks: Vec<&str> = src.split_whitespace().collect();
        let n = |i: usize| toks[i].parse::<f32>().unwrap_or(0.0);
        let v = |i: usize| Vector2 { X: n(i), Y: n(i + 1) };
        let (mut i, mut open) = (0, false);
        while i < toks.len() {
            match toks[i] {
                "M" => {
                    if open {
                        s.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    s.BeginFigure(v(i + 1), D2D1_FIGURE_BEGIN_HOLLOW);
                    open = true;
                    i += 3;
                }
                "L" => {
                    s.AddLine(v(i + 1));
                    i += 3;
                }
                "C" => {
                    s.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v(i + 1), point2: v(i + 3), point3: v(i + 5) });
                    i += 7;
                }
                _ => i += 1,
            }
        }
        if open {
            s.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        s.Close()?;
        Ok(g)
    }
}
