//! Direct3D 11 renderer. Each frame:
//!   visualizer (HDR) -> blur -> composite -> page content (Direct2D) -> blur -> glass -> labels
//! and once more on top (blur -> glass -> labels) while a popover is open.
pub mod canvas;
pub mod capture;

use crate::prelude::*;
use canvas::{Canvas, Cmd};
use std::mem::size_of;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

mod sh {
    include!(concat!(env!("OUT_DIR"), "/shaders.rs"));
}

pub const VIZ_COUNT: usize = 6;
pub const VIZ_NAMES: [&str; VIZ_COUNT] = ["Tide", "Ferro", "Dew", "Reed", "Pool", "Halo"];
pub const VIZ_BLURB: [&str; VIZ_COUNT] = [
    "A liquid surface that sound pushes around",
    "Magnetic glass, one spike per frequency",
    "Beads of water, each holding the cover",
    "The cover behind fluted glass",
    "Beats fall as drops. Your cursor makes waves",
    "A glass ring that splits the light",
];

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FrameCb {
    pub res: [f32; 2],
    pub time: f32,
    pub dt: f32,
    pub pal: [[f32; 4]; 5],
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub level: f32,
    pub beat: f32,
    pub energy: f32,
    pub travel: f32,
    pub art: f32,
    pub pointer: [f32; 2],
    pub pointer_force: f32,
    pub scale: f32,
    pub drops: [[f32; 4]; 8],
    pub frost: f32,
    pub dim: f32,
    pub bloom: f32,
    pub seed: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GlassCb {
    shape: [[f32; 4]; 16],
    param: [[f32; 4]; 16],
    tint: [f32; 4],
    count: f32,
    smooth: f32,
    bevel: f32,
    depth: f32,
    frost: f32,
    disperse: f32,
    alpha: f32,
    wobble: f32,
    light: [f32; 2],
    shadow: f32,
    gloss: f32,
}

/// One rounded shape in a pane, in logical pixels.
#[derive(Clone, Copy)]
pub struct Shape {
    pub rect: Rect,
    pub radius: f32,
    /// Raised lens riding on the body instead of part of the body itself.
    pub lens: bool,
    pub strength: f32,
}

/// A pane of glass: shapes that melt into each other plus its material.
#[derive(Clone)]
pub struct Pane {
    pub shapes: Vec<Shape>,
    pub smooth: f32,
    pub bevel: f32,
    pub depth: f32,
    pub frost: f32,
    pub tint: [f32; 4],
    pub alpha: f32,
    pub wobble: f32,
    pub shadow: f32,
    pub gloss: f32,
}
impl Default for Pane {
    fn default() -> Self {
        Pane {
            shapes: vec![], smooth: 18.0, bevel: 16.0, depth: 26.0, frost: 0.62,
            tint: [0.05, 0.055, 0.07, 0.30], alpha: 1.0, wobble: 0.0, shadow: 0.34, gloss: 1.0,
        }
    }
}
impl Pane {
    pub fn add(mut self, rect: Rect, radius: f32) -> Self {
        self.shapes.push(Shape { rect, radius, lens: false, strength: 1.0 });
        self
    }
    pub fn lens(mut self, rect: Rect, radius: f32, strength: f32) -> Self {
        self.shapes.push(Shape { rect, radius, lens: true, strength });
        self
    }
}

struct Target {
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
    w: u32,
    h: u32,
}

/// Dual-filter blur pyramid: `light` is a soft frost, `heavy` a deep one.
struct Blur {
    down: Vec<Target>,
    up: Vec<Target>,
    light: Target,
}

struct Sized {
    scene: Target,
    scene_blur: Blur,
    page: Target,
    under: Option<Target>,
    blur: Blur,
}

/// What one frame should show.
pub struct Scene<'a> {
    pub cb: FrameCb,
    pub viz: usize,
    pub viz_scale: f32,
    pub audio: &'a [f32; 512 * 3],
    pub content: &'a [Cmd],
    pub glass: &'a [Pane],
    pub overlay: &'a [Cmd],
    pub pop_glass: &'a [Pane],
    pub pop: &'a [Cmd],
    pub light: [f32; 2],
    pub sync: u32,
}

struct Layer {
    t: Target,
    d2d: windows::Win32::Graphics::Direct2D::ID2D1Bitmap1,
    cmds: Vec<Cmd>,
    fresh: bool,
}

pub struct Gfx {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub canvas: Canvas,
    swap: Option<IDXGISwapChain2>,
    /// Size of the swap chain's buffers; larger than the window only while its border is dragged.
    room: (u32, u32),
    pub waitable: HANDLE,
    offscreen: Option<ID3D11Texture2D>,
    back: Option<(ID3D11RenderTargetView, windows::Win32::Graphics::Direct2D::ID2D1Bitmap1)>,
    /// Page content and chrome labels, redrawn only when their commands change.
    layers: [Option<Layer>; 2],
    layer_scale: f32,
    ps_layer: ID3D11PixelShader,
    sized: Option<Sized>,
    pub w: u32,
    pub h: u32,
    scene_dims: (u32, u32),
    vs: ID3D11VertexShader,
    ps_down: ID3D11PixelShader,
    ps_up: ID3D11PixelShader,
    ps_comp: ID3D11PixelShader,
    ps_edge: ID3D11PixelShader,
    ps_blit: ID3D11PixelShader,
    ps_glass: ID3D11PixelShader,
    ps_field: ID3D11PixelShader,
    ps_sim: ID3D11PixelShader,
    ps_viz: Vec<ID3D11PixelShader>,
    cb: ID3D11Buffer,
    cb_glass: ID3D11Buffer,
    samplers: [Option<ID3D11SamplerState>; 3],
    premul: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    audio_tex: ID3D11Texture2D,
    audio_srv: ID3D11ShaderResourceView,
    art_srv: Option<ID3D11ShaderResourceView>,
    field: Target,
    pool: [Target; 2],
    pool_i: usize,
    pub adapter: String,
}

#[cfg(test)]
thread_local!(pub static DRAW_ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

impl Gfx {
    pub fn new(hwnd: Option<HWND>, w: u32, h: u32) -> Result<Self> {
        unsafe {
            let (mut dev, mut ctx) = (None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED;
            let mut made = Err(Error::from(E_FAIL));
            for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                made = D3D11CreateDevice(
                    None, driver, HMODULE::default(), flags, Some(&[D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx),
                );
                if made.is_ok() {
                    break;
                }
            }
            made?;
            let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
            let dxgi: IDXGIDevice1 = dev.cast()?;
            dxgi.SetMaximumFrameLatency(1)?;
            let adapter = dxgi.GetAdapter()?;
            let desc = adapter.GetDesc()?;
            let adapter_name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_string();

            let (mut swap, mut waitable, mut offscreen) = (None, HANDLE::default(), None);
            if let Some(hwnd) = hwnd {
                let factory: IDXGIFactory2 = adapter.GetParent()?;
                let d = DXGI_SWAP_CHAIN_DESC1 {
                    Width: w, Height: h, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: 2,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD, Scaling: DXGI_SCALING_NONE,
                    Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
                    ..Default::default()
                };
                let sc: IDXGISwapChain2 = factory.CreateSwapChainForHwnd(&dev, hwnd, &d, None, None)?.cast()?;
                factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
                sc.SetMaximumFrameLatency(1)?;
                waitable = sc.GetFrameLatencyWaitableObject();
                swap = Some(sc);
            } else {
                offscreen = Some(tex2d(&dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, 1, D3D11_BIND_RENDER_TARGET, 0)?);
            }

            let ps = |code: &[u8]| -> Result<ID3D11PixelShader> {
                let mut s = None;
                dev.CreatePixelShader(code, None, Some(&mut s))?;
                Ok(s.unwrap())
            };
            let mut vs = None;
            dev.CreateVertexShader(sh::VS_FULL, None, Some(&mut vs))?;
            let sampler = |mode| -> Result<Option<ID3D11SamplerState>> {
                let mut s = None;
                let d = D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: mode, AddressV: mode, AddressW: mode,
                    MaxLOD: f32::MAX, ComparisonFunc: D3D11_COMPARISON_NEVER, ..Default::default()
                };
                dev.CreateSamplerState(&d, Some(&mut s))?;
                Ok(s)
            };
            let samplers = [
                sampler(D3D11_TEXTURE_ADDRESS_CLAMP)?, sampler(D3D11_TEXTURE_ADDRESS_MIRROR)?, sampler(D3D11_TEXTURE_ADDRESS_WRAP)?,
            ];
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(), SrcBlend: D3D11_BLEND_ONE, DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD, SrcBlendAlpha: D3D11_BLEND_ONE, DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD, RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut premul = None;
            dev.CreateBlendState(&bd, Some(&mut premul))?;
            let mut raster = None;
            dev.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ScissorEnable: true.into(), DepthClipEnable: true.into(), ..Default::default() },
                Some(&mut raster),
            )?;
            let audio_tex = tex2d(&dev, 512, 3, DXGI_FORMAT_R32_FLOAT, 1, D3D11_BIND_SHADER_RESOURCE, 0)?;
            let audio_srv = srv(&dev, &audio_tex)?;
            let viz = [sh::VIZ_TIDE, sh::VIZ_FERRO, sh::VIZ_DEW, sh::VIZ_REED, sh::VIZ_POOL, sh::VIZ_HALO];
            let field = target(&dev, 512, 256, DXGI_FORMAT_R16_FLOAT)?;
            let pool = [target(&dev, 640, 360, DXGI_FORMAT_R16G16_FLOAT)?, target(&dev, 640, 360, DXGI_FORMAT_R16G16_FLOAT)?];
            for t in &pool {
                ctx.ClearRenderTargetView(&t.rtv, &[0.0; 4]);
            }
            Ok(Gfx {
                canvas: Canvas::new(&dxgi)?,
                ps_down: ps(sh::DOWN)?, ps_up: ps(sh::UP)?, ps_comp: ps(sh::COMPOSITE)?, ps_edge: ps(sh::EDGE)?, ps_layer: ps(sh::LAYER)?, ps_blit: ps(sh::BLIT)?,
                ps_glass: ps(sh::GLASS)?, ps_field: ps(sh::FERRO_FIELD)?, ps_sim: ps(sh::POOL_SIM)?,
                ps_viz: viz.iter().map(|c| ps(c)).collect::<Result<_>>()?,
                vs: vs.unwrap(),
                cb: cbuffer(&dev, size_of::<FrameCb>())?, cb_glass: cbuffer(&dev, size_of::<GlassCb>())?,
                samplers, premul: premul.unwrap(), raster: raster.unwrap(), audio_tex, audio_srv, art_srv: None,
                field, pool, pool_i: 0, swap, room: (w, h), waitable, offscreen, back: None, layers: [None, None], layer_scale: 0.0, sized: None,
                w, h, scene_dims: (0, 0), adapter: adapter_name, dev, ctx,
            })
        }
    }

    /// `live` is set while the border is being dragged. Reallocating the swap chain takes about 15 ms, so it is
    /// done once, with room for the whole monitor, and each step after that only changes the part that is shown.
    pub fn resize(&mut self, w: u32, h: u32, live: Option<(u32, u32)>) -> Result<()> {
        let (w, h) = (w.max(8), h.max(8));
        if (w, h) == (self.w, self.h) && self.back.is_some() && (live.is_some() || self.room == (w, h)) {
            return Ok(());
        }
        if (w, h) != (self.w, self.h) {
            self.layers = [None, None];
            self.sized = None;
        }
        let fits = live.is_some() && self.back.is_some() && self.room.0 >= w && self.room.1 >= h;
        if !fits {
            self.room = live.map(|m| (m.0.max(w), m.1.max(h))).unwrap_or((w, h));
            self.back = None;
            self.canvas.ctx_release_target();
        }
        unsafe {
            if let Some(s) = &self.swap {
                if !fits {
                    self.ctx.ClearState();
                    self.ctx.Flush();
                    s.ResizeBuffers(0, self.room.0, self.room.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT)?;
                }
                s.SetSourceSize(w, h)?;
            } else {
                self.offscreen = Some(tex2d(&self.dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, 1, D3D11_BIND_RENDER_TARGET, 0)?);
                self.back = None;
            }
        }
        (self.w, self.h) = (w, h);
        Ok(())
    }

    fn ensure(&mut self, scale: f32, viz_scale: f32) -> Result<()> {
        let (w, h) = (self.w, self.h);
        if self.back.is_none() {
            let tex = self.back_texture()?;
            self.back = Some((rtv(&self.dev, &tex)?, self.canvas.target_for(&tex, scale)?));
        }
        let sd = (((w as f32 * viz_scale) as u32).max(16), ((h as f32 * viz_scale) as u32).max(16));
        if self.sized.is_none() || sd != self.scene_dims {
            // Reuse the full-size chain when only the scene resolution changed.
            let old = self.sized.take();
            let scene = target(&self.dev, sd.0, sd.1, DXGI_FORMAT_R11G11B10_FLOAT)?;
            let scene_blur = blur(&self.dev, sd.0, sd.1, DXGI_FORMAT_R11G11B10_FLOAT, 5)?;
            let (page, under, bl) = match old {
                Some(o) => (o.page, o.under, o.blur),
                None => (target(&self.dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM)?, None, blur(&self.dev, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, 5)?),
            };
            self.sized = Some(Sized { scene, scene_blur, page, under, blur: bl });
            self.scene_dims = sd;
        }
        Ok(())
    }

    fn back_texture(&self) -> Result<ID3D11Texture2D> {
        match (&self.swap, &self.offscreen) {
            (Some(s), _) => unsafe { s.GetBuffer(0) },
            (_, Some(t)) => Ok(t.clone()),
            _ => Err(E_FAIL.into()),
        }
    }

    /// Uploads the current cover (512x512 BGRA) for visualizers to refract.
    pub fn set_art(&mut self, px: &[u8]) -> Result<()> {
        unsafe {
            let t = tex2d(&self.dev, 512, 512, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, 0, D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET, D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32)?;
            self.ctx.UpdateSubresource(&t, 0, None, px.as_ptr() as _, 512 * 4, 0);
            let s = srv(&self.dev, &t)?;
            self.ctx.GenerateMips(&s);
            self.art_srv = Some(s);
        }
        Ok(())
    }

    fn pass(&self, dst: &Target, ps: &ID3D11PixelShader, srcs: &[Option<ID3D11ShaderResourceView>]) {
        unsafe {
            self.ctx.OMSetRenderTargets(Some(&[Some(dst.rtv.clone())]), None);
            self.viewport(dst.w, dst.h);
            self.ctx.PSSetShaderResources(2, Some(srcs));
            self.ctx.PSSetShader(ps, None);
            self.ctx.Draw(3, 0);
            self.ctx.PSSetShaderResources(2, Some(&[None, None, None]));
        }
    }

    unsafe fn viewport(&self, w: u32, h: u32) {
        unsafe {
            self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w as f32, Height: h as f32, MaxDepth: 1.0, ..Default::default() }]));
            self.ctx.RSSetScissorRects(Some(&[RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 }]));
        }
    }

    fn run_blur(&self, src: &ID3D11ShaderResourceView, b: &Blur) {
        let mut s = src.clone();
        for d in &b.down {
            self.pass(d, &self.ps_down, &[Some(s)]);
            s = d.srv.clone();
        }
        for u in &b.up {
            self.pass(u, &self.ps_up, &[Some(s)]);
            s = u.srv.clone();
        }
        self.pass(&b.light, &self.ps_up, &[Some(b.down[1].srv.clone())]);
    }

    fn bind_common(&self) {
        unsafe {
            let c = &self.ctx;
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.IASetInputLayout(None);
            c.VSSetShader(&self.vs, None);
            c.PSSetSamplers(0, Some(&self.samplers));
            c.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone()), Some(self.cb_glass.clone())]));
            c.PSSetShaderResources(0, Some(&[Some(self.audio_srv.clone()), self.art_srv.clone()]));
            c.RSSetState(&self.raster);
            c.OMSetBlendState(None, None, u32::MAX);
        }
    }

    fn upload<T>(&self, b: &ID3D11Buffer, v: &T) {
        unsafe {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if self.ctx.Map(b, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m)).is_ok() {
                std::ptr::copy_nonoverlapping(v as *const T as *const u8, m.pData as *mut u8, size_of::<T>());
                self.ctx.Unmap(b, 0);
            }
        }
    }

    fn draw_glass(&self, dst: &ID3D11RenderTargetView, panes: &[Pane], sharp: &ID3D11ShaderResourceView, b: &Blur, scale: f32, light: [f32; 2]) {
        if panes.is_empty() {
            return;
        }
        unsafe {
            let c = &self.ctx;
            c.OMSetRenderTargets(Some(&[Some(dst.clone())]), None);
            c.OMSetBlendState(&self.premul, None, u32::MAX);
            c.PSSetShader(&self.ps_glass, None);
            c.PSSetShaderResources(2, Some(&[Some(sharp.clone()), Some(b.light.srv.clone()), Some(b.up.last().unwrap().srv.clone())]));
            for p in panes.iter().filter(|p| p.alpha > 0.004 && !p.shapes.is_empty()) {
                let mut g = GlassCb {
                    tint: p.tint, count: p.shapes.len().min(16) as f32, smooth: p.smooth * scale, bevel: p.bevel * scale,
                    depth: p.depth * scale, frost: p.frost, disperse: 0.16, alpha: p.alpha, wobble: p.wobble * scale,
                    light, shadow: p.shadow, gloss: p.gloss, ..Default::default()
                };
                let mut bb = p.shapes[0].rect;
                for (i, s) in p.shapes.iter().take(16).enumerate() {
                    bb = bb.union(s.rect);
                    let r = s.rect;
                    g.shape[i] = [(r.x + r.w / 2.0) * scale, (r.y + r.h / 2.0) * scale, r.w / 2.0 * scale, r.h / 2.0 * scale];
                    g.param[i] = [s.radius * scale, s.lens as u32 as f32, s.strength, 0.0];
                }
                self.upload(&self.cb_glass, &g);
                self.viewport(self.w, self.h);
                let m = 58.0;
                c.RSSetScissorRects(Some(&[RECT {
                    left: ((bb.x - m) * scale).max(0.0) as i32, top: ((bb.y - m) * scale).max(0.0) as i32,
                    right: ((bb.x + bb.w + m) * scale).min(self.w as f32) as i32, bottom: ((bb.y + bb.h + m) * scale).min(self.h as f32) as i32,
                }]));
                c.Draw(3, 0);
            }
            c.PSSetShaderResources(2, Some(&[None, None, None]));
            c.OMSetBlendState(None, None, u32::MAX);
        }
    }

    pub fn render(&mut self, s: &Scene) -> Result<()> {
        // Build servers have no graphics card, and drawing thousands of test frames in software would take
        // them half an hour. The interface still runs every frame; one in 200 is drawn, or all for a test that
        // looks at the pixels.
        #[cfg(test)]
        if self.adapter.contains("Basic Render") && !DRAW_ALL.get() {
            thread_local!(static FRAME: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
            if FRAME.replace(FRAME.get() + 1) % 200 != 0 { return Ok(()) }
        }
        let scale = s.cb.scale;
        self.ensure(scale, s.viz_scale)?;
        self.canvas.begin_frame();
        let steps = if s.viz == 4 { ((s.cb.dt * 120.0).round() as i32).clamp(1, 6) } else { 0 };
        unsafe {
            self.ctx.UpdateSubresource(&self.audio_tex, 0, None, s.audio.as_ptr() as _, 512 * 4, 0);
        }
        self.bind_common();

        // 1. Simulation passes some visualizers need
        let mut cb = s.cb;
        for i in 0..steps {
            cb.res = [640.0, 360.0];
            if i > 0 {
                cb.drops = Default::default();
            }
            self.upload(&self.cb, &cb);
            let (a, b) = (self.pool_i, 1 - self.pool_i);
            self.pass(&self.pool[b], &self.ps_sim, &[Some(self.pool[a].srv.clone())]);
            self.pool_i = b;
        }
        let z = self.sized.as_ref().unwrap();
        cb = s.cb;
        cb.res = [z.scene.w as f32, z.scene.h as f32];
        self.upload(&self.cb, &cb);
        let viz = s.viz.min(VIZ_COUNT - 1);
        if viz == 1 {
            self.pass(&self.field, &self.ps_field, &[None]);
        }

        // 2. The scene, its blur, and the display-space page underlay
        let aux = match viz {
            1 => Some(self.field.srv.clone()),
            4 => Some(self.pool[self.pool_i].srv.clone()),
            _ => None,
        };
        self.pass(&z.scene, &self.ps_viz[viz], &[aux]);
        self.run_blur(&z.scene.srv, &z.scene_blur);
        cb.res = [self.w as f32, self.h as f32];
        self.upload(&self.cb, &cb);
        let under = [Some(z.scene.srv.clone()), Some(z.scene_blur.up.last().unwrap().srv.clone())];
        self.pass(&z.page, &self.ps_comp, &under);

        // 3. Page content, then the glass that refracts it
        self.unbind();
        self.layer(0, s.content, scale)?;
        self.layer(1, s.overlay, scale)?;
        self.bind_common();
        let z = self.sized.as_ref().unwrap();
        let blend = |on: bool| unsafe { self.ctx.OMSetBlendState(if on { Some(&self.premul) } else { None }, None, u32::MAX) };
        if !s.content.is_empty() {
            blend(true);
            self.pass(&z.page, &self.ps_layer, &[self.layers[0].as_ref().map(|l| l.t.srv.clone())]);
            self.pass(&z.page, &self.ps_edge, &under);
            blend(false);
        }
        self.run_blur(&z.page.srv, &z.blur);
        let (back, back2d) = self.back.as_ref().unwrap();
        let dst = Target { tex: z.page.tex.clone(), rtv: back.clone(), srv: z.page.srv.clone(), w: self.w, h: self.h };
        self.pass(&dst, &self.ps_blit, &[Some(z.page.srv.clone())]);
        self.draw_glass(back, s.glass, &z.page.srv, &z.blur, scale, s.light);
        blend(true);
        self.pass(&dst, &self.ps_layer, &[self.layers[1].as_ref().map(|l| l.t.srv.clone())]);
        blend(false);

        // 4. Popover layer refracts everything below it, including other glass
        if !s.pop_glass.is_empty() || !s.pop.is_empty() {
            if z.under.is_none() {
                let u = target(&self.dev, self.w, self.h, DXGI_FORMAT_B8G8R8A8_UNORM)?;
                self.sized.as_mut().unwrap().under = Some(u);
            }
            let z = self.sized.as_ref().unwrap();
            let u = z.under.as_ref().unwrap();
            let part = D3D11_BOX { left: 0, top: 0, front: 0, right: self.w, bottom: self.h, back: 1 };
            unsafe { self.ctx.CopySubresourceRegion(&u.tex, 0, 0, 0, 0, &self.back_texture()?, 0, Some(&part)) };
            self.bind_common();
            self.run_blur(&u.srv, &z.blur);
            self.draw_glass(back, s.pop_glass, &u.srv, &z.blur, scale, s.light);
            self.unbind();
            self.canvas.draw(back2d, s.pop, scale, false)?;
        }
        if let Some(sw) = &self.swap {
            unsafe { sw.Present(s.sync, DXGI_PRESENT(0)).ok()? };
        }
        Ok(())
    }

    /// Repaints a cached layer if its commands differ from what it already holds.
    fn layer(&mut self, i: usize, cmds: &[Cmd], scale: f32) -> Result<()> {
        if self.layer_scale != scale {
            self.layers = [None, None];
            self.layer_scale = scale;
        }
        if self.layers[i].is_none() {
            let t = target(&self.dev, self.w, self.h, DXGI_FORMAT_B8G8R8A8_UNORM)?;
            let d2d = self.canvas.target_for(&t.tex, scale)?;
            self.layers[i] = Some(Layer { t, d2d, cmds: vec![], fresh: true });
        }
        let l = self.layers[i].as_mut().unwrap();
        if l.fresh || l.cmds != cmds {
            self.canvas.draw(&l.d2d, cmds, scale, true)?;
            l.cmds.clear();
            l.cmds.extend_from_slice(cmds);
            l.fresh = false;
        }
        Ok(())
    }

    fn unbind(&self) {
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.ctx.PSSetShaderResources(0, Some(&[None, None, None, None, None]));
        }
    }

    /// The finished picture as BGRA rows.
    #[cfg(test)]
    pub fn pixels(&self) -> Result<Vec<u8>> {
        capture::read(&self.dev, &self.ctx, &self.back_texture()?).map(|p| p.0)
    }
    pub fn save_png(&self, path: &str) -> Result<()> {
        capture::save_png(&self.dev, &self.ctx, &self.back_texture()?, path)
    }
}

fn tex2d(dev: &ID3D11Device, w: u32, h: u32, f: DXGI_FORMAT, mips: u32, bind: D3D11_BIND_FLAG, misc: u32) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w, Height: h, MipLevels: mips, ArraySize: 1, Format: f, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT, BindFlags: bind.0 as u32, CPUAccessFlags: 0, MiscFlags: misc,
    };
    let mut t = None;
    unsafe { dev.CreateTexture2D(&d, None, Some(&mut t))? };
    Ok(t.unwrap())
}
fn srv(dev: &ID3D11Device, t: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
    let mut s = None;
    unsafe { dev.CreateShaderResourceView(t, None, Some(&mut s))? };
    Ok(s.unwrap())
}
fn rtv(dev: &ID3D11Device, t: &ID3D11Texture2D) -> Result<ID3D11RenderTargetView> {
    let mut s = None;
    unsafe { dev.CreateRenderTargetView(t, None, Some(&mut s))? };
    Ok(s.unwrap())
}
fn target(dev: &ID3D11Device, w: u32, h: u32, f: DXGI_FORMAT) -> Result<Target> {
    let tex = tex2d(dev, w.max(1), h.max(1), f, 1, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, 0)?;
    Ok(Target { rtv: rtv(dev, &tex)?, srv: srv(dev, &tex)?, tex, w: w.max(1), h: h.max(1) })
}
fn blur(dev: &ID3D11Device, w: u32, h: u32, f: DXGI_FORMAT, n: u32) -> Result<Blur> {
    let mut down = vec![];
    for i in 1..=n {
        down.push(target(dev, w >> i, h >> i, f)?);
    }
    let mut up = vec![];
    for i in (1..n).rev() {
        up.push(target(dev, w >> i, h >> i, f)?);
    }
    Ok(Blur { down, up, light: target(dev, w >> 1, h >> 1, f)? })
}
fn cbuffer(dev: &ID3D11Device, size: usize) -> Result<ID3D11Buffer> {
    let d = D3D11_BUFFER_DESC {
        ByteWidth: (size as u32).next_multiple_of(16), Usage: D3D11_USAGE_DYNAMIC, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32, ..Default::default()
    };
    let mut b = None;
    unsafe { dev.CreateBuffer(&d, None, Some(&mut b))? };
    Ok(b.unwrap())
}
