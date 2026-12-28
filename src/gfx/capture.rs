//! WIC helpers: decode cover images, save screenshots.
use crate::prelude::*;
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Decodes any image Windows understands into a square, centre-cropped, premultiplied BGRA buffer.
pub fn decode_square(bytes: &[u8], size: u32) -> Result<Vec<u8>> {
    unsafe {
        let f = factory()?;
        let stream = f.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let dec = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let side = w.min(h).max(1);
        let clip = f.CreateBitmapClipper()?;
        clip.Initialize(&frame, &WICRect { X: ((w - side) / 2) as i32, Y: ((h - side) / 2) as i32, Width: side as i32, Height: side as i32 })?;
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&clip, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let sc = f.CreateBitmapScaler()?;
        sc.Initialize(&conv, size, size, WICBitmapInterpolationModeFant)?;
        let mut out = vec![0u8; (size * size * 4) as usize];
        sc.CopyPixels(std::ptr::null(), size * 4, &mut out)?;
        Ok(out)
    }
}

/// Copies a texture back from the GPU: opaque BGRA rows, width and height.
pub fn read(dev: &ID3D11Device, ctx: &ID3D11DeviceContext, tex: &ID3D11Texture2D) -> Result<(Vec<u8>, u32, u32)> {
    unsafe {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut d);
        let (w, h) = (d.Width, d.Height);
        d.Usage = D3D11_USAGE_STAGING;
        d.BindFlags = 0;
        d.MiscFlags = 0;
        d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut st = None;
        dev.CreateTexture2D(&d, None, Some(&mut st))?;
        let st = st.unwrap();
        ctx.CopyResource(&st, tex);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            let src = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w as usize * 4);
            px[y * w as usize * 4..][..w as usize * 4].copy_from_slice(src);
        }
        ctx.Unmap(&st, 0);
        px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        Ok((px, w, h))
    }
}

pub fn save_png(dev: &ID3D11Device, ctx: &ID3D11DeviceContext, tex: &ID3D11Texture2D, path: &str) -> Result<()> {
    let (px, w, h) = read(dev, ctx, tex)?;
    unsafe {
        let f = factory()?;
        let stream = f.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut fr = None;
        enc.CreateNewFrame(&mut fr, std::ptr::null_mut())?;
        let fr = fr.unwrap();
        fr.Initialize(None)?;
        fr.SetSize(w, h)?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        fr.SetPixelFormat(&mut fmt)?;
        fr.WritePixels(h, w * 4, &px)?;
        fr.Commit()?;
        enc.Commit()?;
    }
    Ok(())
}
