
use std::sync::Arc;

use gpui::{IntoElement, ShaderProgram, Styled};
use image::RgbaImage;

use crate::color::Srgb;
use crate::theme::size::*;

const RESTS: [(f32, f32); 4] = [(0.2, 0.2), (0.85, 0.45), (0.3, 0.85), (0.75, 0.95)];

pub fn flow_colors(hue: f32) -> [Srgb; 5] {
    let mut out = [vivid(FLOW_BASE_L, hue); 5];
    for i in 0..4 {
        out[i + 1] = vivid(FLOW_BLOB_L[i], hue + FLOW_HUE_STEPS[i]);
    }
    out
}

fn vivid(l: f32, hue: f32) -> Srgb {
    let deg = hue.rem_euclid(360.0);
    let (lo, hi) = FLOW_MUDDY;
    let h = if (lo..=hi).contains(&deg) { if deg - lo < hi - deg { lo - 10.0 } else { hi + 10.0 } } else { deg };
    crate::color::fit_oklch(l, FLOW_CHROMA, h)
}

fn put(img: &mut RgbaImage, x: u32, y: u32, c: [f32; 3]) {
    let p = img.get_pixel_mut(x, y);
    p.0 = [(c[0].clamp(0.0, 1.0) * 255.0).round() as u8, (c[1].clamp(0.0, 1.0) * 255.0).round() as u8, (c[2].clamp(0.0, 1.0) * 255.0).round() as u8, 255];
}

pub fn flow(w: u32, h: u32, shaded: bool, colors: &[Srgb; 5]) -> RgbaImage {
    let (wf, hf) = (w as f32, h as f32);
    let blobs: Vec<((f32, f32), (f32, f32), (f32, f32), Srgb)> = (0..4)
        .map(|i| {
            let angle = i as f32 * 0.9;
            let half = (hf * FLOW_BLOB.0 / 2.0, hf * FLOW_BLOB.1 / 2.0);
            ((RESTS[i].0 * wf, RESTS[i].1 * hf), (angle.cos(), angle.sin()), half, colors[i + 1])
        })
        .collect();
    let mut img = RgbaImage::new(w.max(1), h.max(1));
    let shade_top = hf * (1.0 - FLOW_SHADE_REACH);
    for y in 0..h {
        for x in 0..w {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let mut c = [colors[0].r, colors[0].g, colors[0].b];
            for (center, (cos, sin), (ax, ay), color) in &blobs {
                let (dx, dy) = (p.0 - center.0, p.1 - center.1);
                let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
                let r = ((u / ax).powi(2) + (v / ay).powi(2)).sqrt();
                if r >= 1.0 {
                    continue;
                }
                let alpha = FLOW_STOPS.windows(2).find(|s| r <= s[1].0).map_or(0.0, |s| s[0].1 + (s[1].1 - s[0].1) * (r - s[0].0) / (s[1].0 - s[0].0));
                let col = [color.r, color.g, color.b];
                c = [0, 1, 2].map(|k| c[k] + (col[k] - c[k]) * alpha);
            }
            if shaded && p.1 > shade_top {
                let a = FLOW_SHADE * (p.1 - shade_top) / (hf - shade_top);
                c = c.map(|v| v * (1.0 - a));
            }
            put(&mut img, x, y, c);
        }
    }
    img
}

pub fn program() -> Arc<ShaderProgram> {
    ShaderProgram::new(include_str!("roundup_field.wgsl"), include_str!("roundup_field.hlsl"), ROUNDUP_FIELD_DOWN)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub colors: [Srgb; 4],
    pub quiet: [f32; 4],
    pub zoom: f32,
    pub flash: f32,
    pub t: f32,
    pub depth: f32,
}

pub fn uniforms(f: &Frame, scale: f32) -> [f32; 36] {
    let pitch = ROUNDUP_DOT_PITCH * scale;
    let base = Srgb::hex(ROUNDUP_FIELD_BASE);
    let mut u = [0.0; 36];
    u[..12].copy_from_slice(&[f.t, pitch, pitch / 2.0, (scale / 2.0).max(1.0), f.depth, ROUNDUP_STARS, ROUNDUP_FIELD_DOWN, f.zoom, f.flash, 0.0, 0.0, 0.0]);
    u[12..16].copy_from_slice(&[base.r, base.g, base.b, 1.0]);
    u[16..20].copy_from_slice(&f.quiet);
    for (i, c) in f.colors.iter().enumerate() {
        u[20 + i * 4..24 + i * 4].copy_from_slice(&[c.r, c.g, c.b, 1.0]);
    }
    u
}

pub fn element(program: Arc<ShaderProgram>, frame: Frame) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scale = window.scale_factor();
            window.paint_shader_field(bounds, &program, &uniforms(&frame, scale));
        },
    )
    .absolute()
    .size_full()
}

// the same program on the CPU, line for line with the WGSL.

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash(x: f32, y: f32) -> f32 {
    let mut h = x.to_bits().wrapping_mul(0x27d4_eb2d) ^ y.to_bits().wrapping_mul(0x1656_67b1);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 / 16_777_216.0
}

fn vnoise(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let (wx, wy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (a, b, c, d) = (hash(ix, iy), hash(ix + 1.0, iy), hash(ix, iy + 1.0), hash(ix + 1.0, iy + 1.0));
    mix(mix(a, b, wx), mix(c, d, wx), wy)
}

fn fbm(mut x: f32, mut y: f32) -> f32 {
    let (mut v, mut a) = (0.0, 0.5);
    for _ in 0..3 {
        v += a * vnoise(x, y);
        (x, y) = (1.6 * x - 1.2 * y + 3.7, 1.2 * x + 1.6 * y + 3.7);
        a *= 0.5;
    }
    v
}

fn screen(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|k| 1.0 - (1.0 - a[k]) * (1.0 - b[k].clamp(0.0, 1.0)))
}

fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    a.map(|v| v * s)
}

struct Cpu {
    size: (f32, f32),
    t: f32,
    pitch: f32,
    px: f32,
    base: [f32; 3],
    quiet: [f32; 4],
    c: [[f32; 3]; 4],
}

impl Cpu {
    fn nebula(&self, p: (f32, f32), ps: (f32, f32), seed: f32) -> [f32; 3] {
        let k = self.size.1.max(self.size.0 * 0.625);
        let q = (p.0 / k * 2.4 + seed * 17.3, p.1 / k * 2.4 + seed * 9.1);
        let t = self.t;
        let c = (ps.0 / self.size.0 - 0.5, ps.1 / self.size.1 - 0.5);
        let edge = 0.04 + 0.96 * smoothstep(0.3, 0.85, c.0.hypot(c.1 * 1.45));
        let w = (fbm(q.0 * 0.8 + t * 0.015, q.1 * 0.8 + t * 0.015), fbm(q.0 * 0.8 + 4.4 - t * 0.01, q.1 * 0.8 + 4.4 - t * 0.01));
        let cloud = fbm(q.0 + 2.2 * w.0, q.1 + 2.2 * w.1);
        let ridge = 1.0 - (2.0 * fbm(q.0 * 1.3 + 1.6 * w.0 + 7.0, q.1 * 1.3 + 1.6 * w.1 + 7.0) - 1.0).abs();
        let fil = ridge.powi(5);
        let dust = smoothstep(0.5, 0.8, fbm(q.0 * 2.2 + 11.0 + w.0, q.1 * 2.2 + 11.0 + w.1));
        let m = fbm(q.0 * 0.5 + w.0 + 3.0, q.1 * 0.5 + w.1 + 3.0);
        let tint = mix3(mix3(self.c[2], self.c[1], smoothstep(0.3, 0.6, m)), self.c[3], smoothstep(0.6, 0.85, m));
        let dens = (0.65 * smoothstep(0.3, 0.9, cloud) + 0.7 * fil) * edge * (1.0 - 0.6 * dust);
        let col = screen(self.base, scale3(tint, dens));
        let col = screen(col, scale3(self.c[0], fil * fil * edge * 0.35));
        screen(col, scale3(tint, 0.04 * fbm(q.0 * 3.5, q.1 * 3.5)))
    }

    fn starfield(&self, p: (f32, f32)) -> [f32; 3] {
        let k = self.size.0 / 1400.0;
        let cell = 46.0 * k;
        let q = (p.0 + self.t * 1.2 * k, p.1 + self.t * 0.35 * k);
        let mut sum = [0.0f32; 3];
        for oy in -1..=1 {
            for ox in -1..=1 {
                let id = ((q.0 / cell).floor() + ox as f32, (q.1 / cell).floor() + oy as f32);
                let h = hash(id.0, id.1);
                if h > 0.42 {
                    continue;
                }
                let at = ((id.0 + hash(id.0 + 3.1, id.1 + 3.1)) * cell, (id.1 + hash(id.0 + 7.7, id.1 + 7.7)) * cell);
                let d = (q.0 - at.0, q.1 - at.1);
                let dd = d.0 * d.0 + d.1 * d.1;
                let big = hash(id.0 + 11.3, id.1 + 11.3);
                if big <= 0.86 && dd > 36.0 * k * k {
                    continue;
                }
                let tw = 0.65 + 0.35 * (self.t * (0.6 + 1.4 * hash(id.0 + 5.0, id.1 + 5.0)) + 6.28 * h).sin();
                let bright = (0.3 + 0.7 * big * big) * tw;
                let r = (0.9 + 1.8 * big * big) * k;
                let mut s = (-dd / (r * r)).exp();
                if big > 0.86 {
                    s += 0.35 * (-dd / (40.0 * k * k)).exp();
                    let (len, w) = (28.0 * k * tw, 0.8 * k);
                    s += 0.9 * ((-d.0.abs() / (len * 0.25)).exp() * (-d.1 * d.1 / (w * w)).exp() + (-d.1.abs() / (len * 0.25)).exp() * (-d.0 * d.0 / (w * w)).exp());
                }
                let tint = mix3([1.0; 3], mix3(self.c[0], self.c[1], hash(id.0 + 2.0, id.1 + 2.0)), 0.35 * hash(id.0 + 9.0, id.1 + 9.0));
                for i in 0..3 {
                    sum[i] += tint[i] * s * bright;
                }
            }
        }
        let sh = (p.0 / self.size.0, p.1 / self.size.1);
        let lo = (smoothstep(self.quiet[0] - 0.06, self.quiet[0], sh.0), smoothstep(self.quiet[1] - 0.06, self.quiet[1], sh.1));
        let hi = (1.0 - smoothstep(self.quiet[2], self.quiet[2] + 0.06, sh.0), 1.0 - smoothstep(self.quiet[3], self.quiet[3] + 0.06, sh.1));
        scale3(sum, 1.0 - 0.8 * lo.0 * lo.1 * hi.0 * hi.1)
    }
}

struct Low {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

impl Low {
    fn sample(&self, p: (f32, f32)) -> [f32; 3] {
        let x = (p.0 / ROUNDUP_FIELD_DOWN - 0.5).clamp(0.0, (self.w - 1) as f32);
        let y = (p.1 / ROUNDUP_FIELD_DOWN - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| self.px[y * self.w + x];
        mix3(mix3(at(x0, y0), at(x1, y0), fx), mix3(at(x0, y1), at(x1, y1), fx), fy)
    }
}

pub fn still(f: &Frame, w: u32, h: u32, scale: f32) -> RgbaImage {
    let base = Srgb::hex(ROUNDUP_FIELD_BASE);
    let cpu = Cpu {
        size: (w as f32, h as f32),
        t: f.t,
        pitch: ROUNDUP_DOT_PITCH * scale,
        px: (scale / 2.0).max(1.0),
        base: [base.r, base.g, base.b],
        quiet: f.quiet,
        c: f.colors.map(|c| [c.r, c.g, c.b]),
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    let (lw, lh) = (((w as f32 / ROUNDUP_FIELD_DOWN).ceil() as usize).max(1), ((h as f32 / ROUNDUP_FIELD_DOWN).ceil() as usize).max(1));
    let n = f.zoom.floor();
    let frac = f.zoom - n;
    let center = (cpu.size.0 * 0.5, cpu.size.1 * 0.5);
    let mut low = vec![[0.0f32; 3]; lw * lh];
    let rows = lh.div_ceil(threads);
    std::thread::scope(|s| {
        for (band, chunk) in low.chunks_mut(rows * lw).enumerate() {
            let cpu = &cpu;
            s.spawn(move || {
                for (i, out) in chunk.iter_mut().enumerate() {
                    let (x, y) = (i % lw, band * rows + i / lw);
                    let p = ((x as f32 + 0.5) * ROUNDUP_FIELD_DOWN, (y as f32 + 0.5) * ROUNDUP_FIELD_DOWN);
                    let at = |by: f32| (center.0 + (p.0 - center.0) / by, center.1 + (p.1 - center.1) / by);
                    let a = cpu.nebula(at(frac.exp2()), p, n);
                    *out = if frac < 0.001 { a } else { mix3(a, cpu.nebula(at((frac - 1.0).exp2()), p, n + 1.0), smoothstep(0.0, 1.0, frac)) };
                }
            });
        }
    });
    let low = Low { w: lw, h: lh, px: low };
    let mut img = RgbaImage::new(w.max(1), h.max(1));
    let rows = (h as usize).div_ceil(threads);
    let luma = |c: [f32; 3]| c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722;
    let base_l = luma(cpu.base);
    std::thread::scope(|s| {
        for (band, chunk) in img.chunks_mut(rows * w as usize * 4).enumerate() {
            let (cpu, low) = (&cpu, &low);
            s.spawn(move || {
                for (i, px) in chunk.chunks_mut(4).enumerate() {
                    let (x, y) = (i % w as usize, band * rows + i / w as usize);
                    let pos = (x as f32 + 0.5, y as f32 + 0.5);
                    let uv = (pos.0 / cpu.size.0 * 2.0 - 1.0, pos.1 / cpu.size.1 * 2.0 - 1.0);
                    let bend = 1.0 + 0.035 * (uv.0 * uv.0 + uv.1 * uv.1);
                    let q = ((uv.0 * bend * 0.5 + 0.5) * cpu.size.0, (uv.1 * bend * 0.5 + 0.5) * cpu.size.1);
                    let pitch = cpu.pitch;
                    let ctr = (((q.0 / pitch).floor() + 0.5) * pitch, ((q.1 / pitch).floor() + 0.5) * pitch);
                    let near = low.sample(ctr);
                    let v = ((luma(near) - base_l) / (1.0 - base_l)).clamp(0.0, 1.0);
                    let r = pitch * 0.5 * (0.22 + 0.78 * v.sqrt());
                    let m = 1.0 - smoothstep(r - cpu.px, r + cpu.px, (q.0 - ctr.0).hypot(q.1 - ctr.1));
                    let lit = mix3([0.13; 3], scale3(near, 1.12), smoothstep(0.0, 0.3, v));
                    let glow = low.sample(q);
                    let under = [0, 1, 2].map(|k| cpu.base[k] * 0.8 + 0.28 * (glow[k] - cpu.base[k]));
                    let mut col = mix3(under, lit, m);
                    col = screen(col, scale3(cpu.starfield(q), ROUNDUP_STARS));
                    let scan = 1.0 - f.depth * (1.0 - (std::f32::consts::PI * q.1 / (pitch / 2.0)).sin().abs().powf(0.7));
                    let rim = 1.0 - 0.45 * smoothstep(0.55, 1.45, uv.0.hypot(uv.1 * 0.85));
                    let grain = (hash(pos.0 + fract(cpu.t) * 97.0, pos.1 + fract(cpu.t) * 97.0) - 0.5) * 0.035;
                    let out = col.map(|c| c * scan * rim + f.flash * 0.35 + grain);
                    let [r, g, b] = out.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
                    px.copy_from_slice(&[r, g, b, 255]);
                }
            });
        }
    });
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_stay_vivid_and_in_gamut() {
        for hue in ROUNDUP_HUES {
            let c = flow_colors(hue);
            assert!(c.iter().all(|c| (0.0..=1.0).contains(&c.r) && (0.0..=1.0).contains(&c.g) && (0.0..=1.0).contains(&c.b)));
            assert_ne!(c[0], c[1]);
        }
    }

    #[test]
    fn uniforms_follow_the_shader_struct() {
        let frame = Frame { colors: [Srgb::hex(0x102030); 4], quiet: [0.1, 0.2, 0.3, 0.4], zoom: 2.0, flash: 0.5, t: 7.0, depth: ROUNDUP_SCAN_DEPTH };
        let u = uniforms(&frame, 2.0);
        assert_eq!(u[0], 7.0);
        assert_eq!(u[1], ROUNDUP_DOT_PITCH * 2.0);
        assert_eq!(u[7], 2.0);
        assert_eq!(&u[16..20], &[0.1, 0.2, 0.3, 0.4]);
        assert_eq!(u[20], Srgb::hex(0x102030).r);
        let src = include_str!("roundup_field.wgsl");
        let fields = src.split("struct U {").nth(1).and_then(|s| s.split('}').next()).unwrap_or_default();
        assert_eq!(fields.matches(':').count(), 2 + 12 + 3);
    }
}
