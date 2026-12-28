//! Pulls five colours for the scene and one readable accent out of a cover.
use crate::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Linear RGB, ordered dark to light.
    pub c: [[f32; 3]; 5],
    /// Display-space accent, light enough for text on dark glass.
    pub accent: Color,
}
impl Default for Palette {
    fn default() -> Self {
        Palette {
            c: [[0.010, 0.030, 0.085], [0.020, 0.130, 0.300], [0.050, 0.420, 0.520], [0.620, 0.360, 0.420], [0.900, 0.560, 0.300]],
            accent: Color(0.55, 0.86, 0.95, 1.0),
        }
    }
}
fn lin(v: u8) -> f32 { (v as f32 / 255.0).powf(2.2) }
fn oklab(c: [f32; 3]) -> [f32; 3] {
    let l = (0.41222147 * c[0] + 0.53633254 * c[1] + 0.05144599 * c[2]).cbrt();
    let m = (0.2119035 * c[0] + 0.6806995 * c[1] + 0.10739696 * c[2]).cbrt();
    let s = (0.08830246 * c[0] + 0.28171884 * c[1] + 0.6299787 * c[2]).cbrt();
    [0.21045426 * l + 0.7936178 * m - 0.004072047 * s, 1.9779985 * l - 2.4285922 * m + 0.4505937 * s, 0.025904037 * l + 0.78277177 * m - 0.80867577 * s]
}
fn from_oklab(c: [f32; 3]) -> [f32; 3] {
    let l = (c[0] + 0.39633778 * c[1] + 0.21580376 * c[2]).powi(3);
    let m = (c[0] - 0.105561346 * c[1] - 0.06385417 * c[2]).powi(3);
    let s = (c[0] - 0.08948418 * c[1] - 1.2914855 * c[2]).powi(3);
    [4.0767417 * l - 3.3077116 * m + 0.23096994 * s, -1.268438 * l + 2.6097574 * m - 0.34131938 * s, -0.0041960863 * l - 0.7034186 * m + 1.7076147 * s]
}

pub fn extract(px: &[u8]) -> Palette {
    let n = px.len() / 4;
    let pts: Vec<[f32; 3]> = (0..n).step_by((n / 3000).max(1)).map(|i| oklab([lin(px[i * 4 + 2]), lin(px[i * 4 + 1]), lin(px[i * 4])])).collect();
    if pts.is_empty() {
        return Palette::default();
    }
    let d = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2) * if k == 0 { 0.6 } else { 1.6 }).sum::<f32>();
    // Farthest-point seeding is deterministic and never misses a small vivid area.
    let mut c = vec![pts[pts.len() / 2]];
    while c.len() < 5 {
        let near = |p: &[f32; 3]| c.iter().map(|q| d(p, q)).fold(f32::MAX, f32::min);
        c.push(*pts.iter().max_by(|a, b| near(a).total_cmp(&near(b))).unwrap());
    }
    for _ in 0..8 {
        let mut sum = [[0.0f32; 4]; 5];
        for p in &pts {
            let k = (0..5).min_by(|a, b| d(p, &c[*a]).total_cmp(&d(p, &c[*b]))).unwrap();
            for j in 0..3 { sum[k][j] += p[j]; }
            sum[k][3] += 1.0;
        }
        for k in 0..5 { if sum[k][3] > 0.0 { c[k] = [sum[k][0] / sum[k][3], sum[k][1] / sum[k][3], sum[k][2] / sum[k][3]]; } }
    }
    c.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let chroma = |p: &[f32; 3]| (p[1] * p[1] + p[2] * p[2]).sqrt();
    let vivid = *c.iter().max_by(|a, b| (chroma(a) * (0.4 + a[0])).total_cmp(&(chroma(b) * (0.4 + b[0])))).unwrap();
    let out: Vec<[f32; 3]> = c.iter().map(|p| {
        // A little more colour than the print, and never blown out or fully black.
        let l = p[0].clamp(0.16, 0.86);
        let k = 1.12f32.min(0.26 / chroma(p).max(1e-3));
        from_oklab([l, p[1] * k, p[2] * k]).map(|v| v.clamp(0.0, 1.0))
    }).collect();
    let k = (0.115 / chroma(&vivid).max(1e-3)).min(2.2).min(if chroma(&vivid) < 0.02 { 1.0 } else { 9.0 });
    let a = from_oklab([0.86, vivid[1] * k, vivid[2] * k]).map(|v| v.clamp(0.0, 1.0).powf(1.0 / 2.2));
    Palette { c: [out[0], out[1], out[2], out[3], out[4]], accent: Color(a[0], a[1], a[2], 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accents_always_read_on_dark_glass() {
        for i in 0..28 {
            let p = extract(&crate::demo::paint(i, 128));
            let l = 0.2126 * p.accent.0.powf(2.2) + 0.7152 * p.accent.1.powf(2.2) + 0.0722 * p.accent.2.powf(2.2);
            let contrast = (l + 0.05) / (0.045 + 0.05); // against the brightest tone panes settle to behind text
            assert!(contrast > 4.5, "cover {i}: accent contrast {contrast}");
            assert!(p.c.iter().flatten().all(|v| v.is_finite()));
        }
    }
    #[test]
    fn grey_and_empty_covers_are_fine() {
        extract(&[128; 64 * 64 * 4]);
        assert_eq!(extract(&[]), Palette::default());
    }
}
