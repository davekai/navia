
use std::cell::RefCell;
use std::collections::HashMap;

use gpui::Rgba;

use crate::color::{Oklch, Srgb, from_oklch, tint_fg, tint_fg_dim, to_oklch};
use crate::theme::size::{
    PAGE_GLASS_L, PAGE_GLASS_LIGHT, PAGE_GLASS_TINT, PAGE_GLOW_BRIGHTNESS, PAGE_INK_LINE, PAGE_INK_ROW, PAGE_INK_T2, PAGE_INK_T3, PAGE_LIFT_C, PAGE_LIFT_L,
    PAGE_TONE_CHROMA_GAIN, PAGE_TONE_CHROMA_MAX, PAGE_GLOW_OPACITY, PAGE_GLOW_SATURATION, PAGE_GLOW_STEP, PAGE_TINT_TOP, PAGE_TONE_CONTRAST, PAGE_TONE_FLOOR_L, PAGE_TONE_L,
    PAGE_TONE_STEP,
};

const WHITE: Srgb = Srgb { r: 1.0, g: 1.0, b: 1.0 };
const GLASS_FILL_ALPHA: f32 = 0.98;

fn oklch(l: f32, c: f32, h: f32) -> Srgb {
    from_oklch(Oklch { l, c, h })
}

fn rgba(c: Srgb, a: f32) -> Rgba {
    Rgba { r: c.r, g: c.g, b: c.b, a }
}

pub fn contrast(a: Srgb, b: Srgb) -> f32 {
    let (x, y) = (a.luminance(), b.luminance());
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageInk {
    pub t2: Rgba,
    pub t3: Rgba,
    pub line: Rgba,
    pub row: Rgba,
    pub glass: Rgba,
    pub glass_fill: Rgba,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageLegibility {
    inks: [Srgb; 3],
    glass: Option<Srgb>,
}

impl PageLegibility {
    pub const NEUTRAL: PageLegibility = PageLegibility { inks: [WHITE; 3], glass: None };

    pub fn holds(&self, backdrop: Srgb) -> bool {
        let tinted = self.glass.map_or(backdrop, |glass| glass.mix(backdrop, PAGE_GLASS_TINT));
        let pill = WHITE.mix(tinted, PAGE_GLASS_LIGHT);
        [backdrop, pill].iter().all(|&bg| self.inks.iter().all(|&ink| contrast(ink, bg) >= PAGE_TONE_CONTRAST))
    }

    pub fn glow_brightness(&self, peak: Srgb, page: Srgb) -> f32 {
        let gray = 0.2126 * peak.r + 0.7152 * peak.g + 0.0722 * peak.b;
        let saturated = |c: f32| (gray + (c - gray) * PAGE_GLOW_SATURATION).clamp(0.0, 1.0);
        let lit = Srgb { r: saturated(peak.r), g: saturated(peak.g), b: saturated(peak.b) };
        let mut m = PAGE_GLOW_BRIGHTNESS;
        while m > 0.0 && !self.holds(Srgb { r: lit.r * m, g: lit.g * m, b: lit.b * m }.mix(page, PAGE_GLOW_OPACITY)) {
            m -= PAGE_GLOW_STEP;
        }
        m.max(0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageTone {
    pub art: Srgb,
    pub page: Srgb,
    pub lift: Srgb,
    pub ink: PageInk,
    pub header: Srgb,
    pub legibility: PageLegibility,
}

thread_local! {
    static KNOWN: RefCell<HashMap<[u32; 3], PageTone>> = RefCell::new(HashMap::new());
}

impl PageTone {
    pub fn of(art: Srgb) -> PageTone {
        let key = [art.r.to_bits(), art.g.to_bits(), art.b.to_bits()];
        KNOWN.with(|known| *known.borrow_mut().entry(key).or_insert_with(|| PageTone::new(art)))
    }

    fn new(art: Srgb) -> PageTone {
        let o = to_oklch(art);
        let (cc, h) = ((o.c * PAGE_TONE_CHROMA_GAIN).min(PAGE_TONE_CHROMA_MAX), o.h);
        let t3 = oklch(PAGE_INK_T3.0, (cc * PAGE_INK_T3.1).min(PAGE_INK_T3.2), h);
        let lift = |page: Srgb| {
            let top = to_oklch(page);
            oklch(top.l + PAGE_LIFT_L, top.c * PAGE_LIFT_C, top.h)
        };
        let glass = |l: f32| oklch(l + PAGE_GLASS_L, cc, h);
        let reading = |l: f32| PageLegibility { inks: [t3, tint_fg_dim(art), tint_fg(art)], glass: Some(glass(l)) };
        let mut l = PAGE_TONE_L;
        let mut page = oklch(l, cc, h);
        while l > PAGE_TONE_FLOOR_L && !reading(l).holds(lift(page)) {
            l -= PAGE_TONE_STEP;
            page = oklch(l, cc, h);
        }
        let legibility = reading(l);
        let top = lift(page);
        let glass_a = 1.0 - (1.0 - PAGE_GLASS_LIGHT) * (1.0 - PAGE_GLASS_TINT);
        let g = glass(l);
        let lit = |w: f32, c: f32| (PAGE_GLASS_LIGHT * w + (1.0 - PAGE_GLASS_LIGHT) * PAGE_GLASS_TINT * c) / glass_a;
        let glass_color = Srgb { r: lit(1.0, g.r), g: lit(1.0, g.g), b: lit(1.0, g.b) };
        let ink = PageInk {
            t2: rgba(oklch(PAGE_INK_T2.0, (cc * PAGE_INK_T2.1).min(PAGE_INK_T2.2), h), 1.0),
            t3: rgba(t3, 1.0),
            line: rgba(oklch(PAGE_INK_LINE.0, cc * PAGE_INK_LINE.1, h), PAGE_INK_LINE.2),
            row: rgba(oklch(PAGE_INK_ROW.0, cc * PAGE_INK_ROW.1, h), PAGE_INK_ROW.2),
            glass: rgba(glass_color, glass_a),
            glass_fill: rgba(glass_color.mix(page, glass_a), GLASS_FILL_ALPHA),
        };
        let mut hl = o.l;
        let mut header = art;
        while hl > 0.0 && !legibility.holds(header.mix(top, PAGE_TINT_TOP)) {
            hl -= PAGE_TONE_STEP;
            header = oklch(hl.max(0.0), o.c, o.h);
        }
        PageTone { art, page, lift: top, ink, header, legibility }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque(c: Rgba) -> Srgb {
        Srgb { r: c.r, g: c.g, b: c.b }
    }

    #[test]
    fn a_toned_page_keeps_its_dimmest_text_readable() {
        for hex in [0xf2d21b, 0x1b8cf2, 0xe0306a, 0x34506b, 0x808080, 0xfafafa, 0x0a0a0a] {
            let tone = PageTone::of(Srgb::hex(hex));
            assert!(tone.legibility.holds(tone.lift) || to_oklch(tone.page).l <= PAGE_TONE_FLOOR_L + 0.001, "{hex:06x}");
            assert!(contrast(opaque(tone.ink.t3), tone.lift) >= PAGE_TONE_CONTRAST, "{hex:06x}");
            assert!(tone.legibility.holds(tone.header.mix(tone.lift, PAGE_TINT_TOP)), "{hex:06x}");
        }
    }

    const MAC: [(u32, u32, u32, u32, u32, u32, u32, f32); 9] = [
        (0xf2d21b, 0x2d1c00, 0x3a2705, 0x482800, 0xd9d2b1, 0xc0b894, 0x473600, 0.16),
        (0x1b8cf2, 0x002051, 0x052b62, 0x002787, 0xbcd4ee, 0xa1bad7, 0x003b6f, 0.18),
        (0xe0306a, 0x4c021d, 0x5d0b27, 0x6e0016, 0xecc5cc, 0xd5abb2, 0x6b2236, 0.16),
        (0x34506b, 0x00203d, 0x062c4c, 0x153049, 0xbdd4eb, 0xa0bbd5, 0x183a59, 0.18),
        (0x808080, 0x1f1f1f, 0x2a2a2a, 0x2b2b2b, 0xd1d1d1, 0xb7b7b7, 0x383838, 0.16),
        (0xfafafa, 0x1f1f1f, 0x2a2a2a, 0x2c2c2c, 0xd1d1d1, 0xb7b7b7, 0x383838, 0.16),
        (0x0a0a0a, 0x1f1f1f, 0x2a2a2a, 0x0a0a0a, 0xd1d1d1, 0xb7b7b7, 0x383838, 0.16),
        (0x5a2a10, 0x460d00, 0x561705, 0x4b1d02, 0xebc9b9, 0xd3ae9d, 0x642905, 0.16),
        (0x6b3fa0, 0x2c0e4a, 0x38185a, 0x481677, 0xd6cbea, 0xbdb0d3, 0x452a67, 0.16),
    ];

    #[test]
    fn a_tone_matches_the_macs() {
        let near = |a: Srgb, hex: u32, what: &str, art: u32| {
            let b = Srgb::hex(hex);
            let d = (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs());
            assert!(d <= 1.5 / 255.0, "{art:06x} {what}: {:06x} vs mac {hex:06x}", crate::color::to_hex(a));
        };
        for (art, page, lift, header, t2, t3, glass, glow) in MAC {
            let tone = PageTone::of(Srgb::hex(art));
            near(tone.page, page, "page", art);
            near(tone.lift, lift, "lift", art);
            near(tone.header, header, "header", art);
            near(opaque(tone.ink.t2), t2, "t2", art);
            near(opaque(tone.ink.t3), t3, "t3", art);
            near(tone.legibility.glass.expect("a toned page has its glass"), glass, "glass", art);
            let ours = tone.legibility.glow_brightness(WHITE, tone.lift);
            assert!((ours - glow).abs() < 0.011, "{art:06x} glow {ours} vs mac {glow}");
        }
    }

    #[test]
    fn a_gray_cover_gives_a_gray_page() {
        let tone = PageTone::of(Srgb::hex(0x808080));
        assert!(to_oklch(tone.page).c < 0.005, "{:?}", tone.page);
        let tone = PageTone::of(Srgb::hex(0x1b8cf2));
        assert!(to_oklch(tone.page).c > 0.05);
    }

    #[test]
    fn the_glow_dims_until_text_over_its_brightest_part_reads() {
        let tone = PageTone::of(Srgb::hex(0x1b8cf2));
        let dark = tone.legibility.glow_brightness(Srgb::hex(0x101010), tone.lift);
        assert_eq!(dark, PAGE_GLOW_BRIGHTNESS);
        let white = tone.legibility.glow_brightness(Srgb::hex(0xffffff), tone.lift);
        assert!(white < PAGE_GLOW_BRIGHTNESS);
        let lit = Srgb { r: white, g: white, b: white }.mix(tone.lift, PAGE_GLOW_OPACITY);
        assert!(white <= 0.0 || tone.legibility.holds(lit));
    }
}
