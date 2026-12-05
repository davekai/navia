
use std::sync::OnceLock;

use image::RgbaImage;
use navia_core::library::roundup::RoundupCard;
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, MaskType, Paint, PathBuilder, Pattern, Pixmap, PixmapPaint, Point, Rect, SpreadMode, Stroke,
    Transform,
};
use ttf_parser::{Face, OutlineBuilder, Tag};

use gpui::SharedString;

use crate::color::Srgb;
use crate::model::{Library, RoundupPage};
use crate::roundup_field;
use crate::theme::BASE_SCALE;
use crate::theme::size::*;
use crate::roundup_slides::{Inks, Kind, Piece, Slide};
use crate::view_roundup::title_for;

#[derive(Clone)]
pub struct Labels {
    pub title: String,
    pub accent: Srgb,
    pub summary: crate::roundup_face::Choices,
    pub words: crate::roundup_face::Words,
    pub art_px: u32,
    pub listener: Option<String>,
}

impl Labels {
    pub fn now(page: &RoundupPage, name: Option<&str>, accent: Srgb, summary: crate::roundup_face::Choices, art_px: u32) -> Self {
        Self { title: title_for(page, name), accent, summary, words: crate::roundup_face::Words::now(), art_px, listener: name.map(str::to_string) }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Weight {
    Medium,
    Semi,
    Bold,
    Heavy,
    CondSemi,
    CondBold,
    Display,
}

pub(crate) fn face(w: Weight) -> Option<&'static Face<'static>> {
    static FACES: OnceLock<[Option<Face<'static>>; 7]> = OnceLock::new();
    let condensed = |weight: f32| {
        let mut f = Face::parse(include_bytes!("../assets/fonts/MonaSans.ttf"), 0).ok()?;
        f.set_variation(Tag::from_bytes(b"wght"), weight)?;
        f.set_variation(Tag::from_bytes(b"wdth"), ROUNDUP_POSTER_WIDTH)?;
        Some(f)
    };
    let faces = FACES.get_or_init(|| {
        [
            Face::parse(include_bytes!("../assets/fonts/Inter-Medium.ttf"), 0).ok(),
            Face::parse(include_bytes!("../assets/fonts/Inter-SemiBold.ttf"), 0).ok(),
            Face::parse(include_bytes!("../assets/fonts/Inter-Bold.ttf"), 0).ok(),
            Face::parse(include_bytes!("../assets/fonts/Inter-ExtraBold.otf"), 0).ok(),
            condensed(600.0),
            condensed(700.0),
            Face::parse(crate::assets::DISPLAY_FONT, 0).ok(),
        ]
    });
    faces[w as usize].as_ref()
}

pub fn text_width(text: &str, size: f32, w: Weight) -> f32 {
    let Some(f) = face(w) else { return 0.0 };
    let s = size / f.units_per_em() as f32;
    text.chars().map(|c| f.glyph_index(c).and_then(|g| f.glyph_hor_advance(g)).unwrap_or(0) as f32 * s).sum()
}

pub fn line_spacing(w: Weight) -> f32 {
    face(w).map_or(1.2, |f| (f.ascender() as f32 - f.descender() as f32 + f.line_gap() as f32) / f.units_per_em() as f32)
}

struct Outline<'a> {
    pb: &'a mut PathBuilder,
    x: f32,
    y: f32,
    s: f32,
}

impl OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.pb.move_to(self.x + x * self.s, self.y - y * self.s);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.pb.line_to(self.x + x * self.s, self.y - y * self.s);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.pb.quad_to(self.x + x1 * self.s, self.y - y1 * self.s, self.x + x * self.s, self.y - y * self.s);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.pb.cubic_to(self.x + x1 * self.s, self.y - y1 * self.s, self.x + x2 * self.s, self.y - y2 * self.s, self.x + x * self.s, self.y - y * self.s);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

pub struct Canvas {
    pub px: Pixmap,
    pub k: f32,
    pub ink: Srgb,
    pub tracking: f32,
    pub turn: Option<(f32, f32, f32)>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub fn color(c: Srgb, alpha: f32) -> Color {
    Color::from_rgba(c.r.clamp(0.0, 1.0), c.g.clamp(0.0, 1.0), c.b.clamp(0.0, 1.0), alpha.clamp(0.0, 1.0)).unwrap_or(Color::WHITE)
}

pub const WHITE: Srgb = Srgb { r: 1.0, g: 1.0, b: 1.0 };

impl Canvas {
    pub fn new(w: u32, h: u32, k: f32) -> Option<Self> {
        Some(Self { px: Pixmap::new(w.max(1), h.max(1))?, k, ink: WHITE, tracking: 0.0, turn: None })
    }

    pub fn at(&self) -> Transform {
        let base = Transform::from_scale(self.k, self.k);
        match self.turn {
            Some((deg, x, y)) => base.pre_concat(Transform::from_rotate_at(deg, x, y)),
            None => base,
        }
    }

    pub fn width(&self, text: &str, size: f32, w: Weight) -> f32 {
        let Some(f) = face(w) else { return 0.0 };
        let s = size / f.units_per_em() as f32;
        text.chars().map(|c| f.glyph_index(c).and_then(|g| f.glyph_hor_advance(g)).unwrap_or(0) as f32 * s + self.tracking * size).sum()
    }

    pub fn fit_to(&self, text: &str, size: f32, w: Weight, max: f32, floor: f32) -> f32 {
        let full = self.width(text, size, w);
        if full <= max { size } else { size * (max / full).max(floor) }
    }

    pub fn fit(&self, text: &str, size: f32, w: Weight, max: f32) -> f32 {
        self.fit_to(text, size, w, max, ROUNDUP_FIT_MIN)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, text: &str, size: f32, w: Weight, alpha: f32, x: f32, top: f32, max: f32, align: Align) {
        let Some(f) = face(w) else { return };
        let s = size / f.units_per_em() as f32;
        self.text_on(text, size, w, alpha, x, top + size * 0.1 + f.ascender() as f32 * s, max, align);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text_on(&mut self, text: &str, size: f32, w: Weight, alpha: f32, x: f32, baseline: f32, max: f32, align: Align) {
        let Some(f) = face(w) else { return };
        let mut shown = text.to_string();
        let mut kept: Vec<char> = text.chars().collect();
        while self.width(&shown, size, w) > max + 0.5 && kept.len() > 1 {
            kept.pop();
            shown = format!("{}…", kept.iter().collect::<String>().trim_end());
        }
        let width = self.width(&shown, size, w) - self.tracking * size;
        let x = match align {
            Align::Left => x,
            Align::Center => x - width / 2.0,
            Align::Right => x - width,
        };
        let s = size / f.units_per_em() as f32;
        let mut pb = PathBuilder::new();
        let mut pen = x;
        for c in shown.chars() {
            let Some(g) = f.glyph_index(c) else { continue };
            f.outline_glyph(g, &mut Outline { pb: &mut pb, x: pen, y: baseline, s });
            pen += f.glyph_hor_advance(g).unwrap_or(0) as f32 * s + self.tracking * size;
        }
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(color(self.ink, alpha));
            paint.anti_alias = true;
            self.px.fill_path(&path, &paint, FillRule::Winding, self.at(), None);
        }
    }

    pub fn baseline(size: f32, w: Weight, top: f32) -> f32 {
        face(w).map_or(top + size, |f| top + size * 0.1 + f.ascender() as f32 * size / f.units_per_em() as f32)
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, fill: Color) {
        let Some(path) = rounded(x, y, w, h, radius) else { return };
        let mut paint = Paint::default();
        paint.set_color(fill);
        paint.anti_alias = true;
        self.px.fill_path(&path, &paint, FillRule::Winding, self.at(), None);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn art(&mut self, image: Option<&Pixmap>, x: f32, y: f32, w: f32, h: f32, radius: f32, alpha: f32) {
        self.art_masked(image, x, y, w, h, radius, alpha, None);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn art_masked(&mut self, image: Option<&Pixmap>, x: f32, y: f32, w: f32, h: f32, radius: f32, alpha: f32, mask: Option<&Mask>) {
        let Some(path) = rounded(x, y, w, h, radius) else { return };
        let Some(image) = image else {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba(1.0, 1.0, 1.0, 0.15 * alpha).unwrap_or(Color::WHITE));
            paint.anti_alias = true;
            self.px.fill_path(&path, &paint, FillRule::Winding, self.at(), mask);
            return;
        };
        let scale = (w / image.width() as f32).max(h / image.height() as f32);
        let (dx, dy) = ((w - image.width() as f32 * scale) / 2.0, (h - image.height() as f32 * scale) / 2.0);
        let shader = Pattern::new(image.as_ref(), SpreadMode::Pad, FilterQuality::Bicubic, alpha, Transform::from_scale(scale, scale).post_translate(x + dx, y + dy));
        let paint = Paint { shader, anti_alias: true, ..Paint::default() };
        self.px.fill_path(&path, &paint, FillRule::Winding, self.at(), mask);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn shadow(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, (rgba, blur, drop): (u32, f32, f32)) {
        let Some(path) = rounded(x, y, w + 0.0, h, radius) else { return };
        let Some(path) = path.transform(self.at()) else { return };
        let b = path.bounds();
        // a CSS blur is two deviations, worked at half the picture's resolution.
        let sigma = blur / 2.0 * self.k / 2.0;
        let down = 2.0;
        let margin = (sigma * 3.0).ceil() + 2.0;
        let (sw, sh) = (((b.width() / down) + margin * 2.0).ceil() as u32, ((b.height() / down) + margin * 2.0).ceil() as u32);
        let Some(mut small) = Pixmap::new(sw.max(1), sh.max(1)) else { return };
        let mut paint = Paint::default();
        paint.set_color(Color::BLACK);
        paint.anti_alias = true;
        let local = Transform::from_translate(-b.left(), -b.top()).post_scale(1.0 / down, 1.0 / down).post_translate(margin, margin);
        small.fill_path(&path, &paint, FillRule::Winding, local, None);
        let mut alpha: Vec<f32> = small.pixels().iter().map(|p| p.alpha() as f32 / 255.0).collect();
        blur_alpha(&mut alpha, sw as usize, sh as usize, sigma);
        let c = [((rgba >> 24) & 255) as f32 / 255.0, ((rgba >> 16) & 255) as f32 / 255.0, ((rgba >> 8) & 255) as f32 / 255.0, (rgba & 255) as f32 / 255.0];
        for (dst, a) in small.pixels_mut().iter_mut().zip(alpha) {
            let a = a * c[3];
            let q = |v: f32| (v * a * 255.0).round() as u8;
            *dst = tiny_skia::PremultipliedColorU8::from_rgba(q(c[0]), q(c[1]), q(c[2]), (a * 255.0).round() as u8).unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
        }
        let place = Transform::from_scale(down, down).post_translate(b.left() - margin * down, b.top() - margin * down + drop * self.k);
        self.px.draw_pixmap(0, 0, small.as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() }, place, None);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn glyph(&mut self, svg: &[u8], x: f32, y: f32, w: f32, h: f32, ink: Srgb, alpha: f32) {
        let (pw, ph) = ((w * self.k).round() as u32, (h * self.k).round() as u32);
        let Some(shape) = svg_pixmap(svg, pw, ph) else { return };
        let mask = Mask::from_pixmap(shape.as_ref(), MaskType::Alpha);
        let Some(mut fill) = Pixmap::new(pw.max(1), ph.max(1)) else { return };
        fill.fill(color(ink, alpha));
        let Some(mut out) = Pixmap::new(pw.max(1), ph.max(1)) else { return };
        out.draw_pixmap(0, 0, fill.as_ref(), &PixmapPaint::default(), Transform::identity(), Some(&mask));
        let place = Transform::from_translate(x * self.k, y * self.k);
        self.px.draw_pixmap(0, 0, out.as_ref(), &PixmapPaint::default(), place, None);
    }

    pub fn lockup(&mut self, x: f32, mid: f32, mark: f32, ink: Srgb, alpha: f32) -> f32 {
        let word = mark * BRAND_WORD_RATIO;
        let word_w = word * crate::assets::BRAND_WORD_ASPECT;
        self.glyph(include_bytes!("../assets/icons/nv-brand-mark.svg"), x, mid - mark / 2.0, mark, mark, ink, alpha);
        self.glyph(include_bytes!("../assets/icons/nv-brand-word.svg"), x + mark * (1.0 + BRAND_GAP_RATIO), mid - word / 2.0, word_w, word, ink, alpha);
        Self::lockup_width(mark)
    }

    pub fn lockup_width(mark: f32) -> f32 {
        mark * (1.0 + BRAND_GAP_RATIO) + mark * BRAND_WORD_RATIO * crate::assets::BRAND_WORD_ASPECT
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, r: f32, width: f32, ink: Srgb, alpha: f32) {
        let Some(path) = PathBuilder::from_circle(cx, cy, r) else { return };
        let mut paint = Paint::default();
        paint.set_color(color(ink, alpha));
        paint.anti_alias = true;
        self.px.stroke_path(&path, &paint, &Stroke { width, ..Stroke::default() }, self.at(), None);
    }

    pub fn layer(&mut self, layer: &Pixmap, mask: Option<&Mask>, blend: BlendMode) {
        self.px.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint { blend_mode: blend, ..PixmapPaint::default() }, Transform::identity(), mask);
    }

    pub fn fade_mask(&self, top: f32, h: f32, stops: &[(f32, f32)]) -> Option<Mask> {
        let mut m = Pixmap::new(self.px.width(), self.px.height())?;
        let stops = stops.iter().map(|&(at, a)| GradientStop::new(at, Color::from_rgba(0.0, 0.0, 0.0, a).unwrap_or(Color::BLACK))).collect();
        let shader = LinearGradient::new(Point::from_xy(0.0, top * self.k), Point::from_xy(0.0, (top + h) * self.k), stops, SpreadMode::Pad, Transform::identity())?;
        m.fill_rect(Rect::from_xywh(0.0, 0.0, m.width() as f32, m.height() as f32)?, &Paint { shader, ..Paint::default() }, Transform::identity(), None);
        Some(Mask::from_pixmap(m.as_ref(), MaskType::Alpha))
    }
}

fn blur_alpha(a: &mut [f32], w: usize, h: usize, sigma: f32) {
    let box_w = ((4.0 * sigma * sigma + 1.0).sqrt()).round().max(1.0) as usize;
    let r = box_w / 2;
    if r == 0 {
        return;
    }
    let mut tmp = vec![0f32; a.len()];
    for _ in 0..3 {
        for y in 0..h {
            let row = &a[y * w..(y + 1) * w];
            let mut sum: f32 = row.iter().take(r + 1).sum();
            for x in 0..w {
                tmp[y * w + x] = sum / (2 * r + 1) as f32;
                if x + r + 1 < w {
                    sum += row[x + r + 1];
                }
                if x >= r {
                    sum -= row[x - r];
                }
            }
        }
        for x in 0..w {
            let mut sum: f32 = (0..=r.min(h - 1)).map(|y| tmp[y * w + x]).sum();
            for y in 0..h {
                a[y * w + x] = sum / (2 * r + 1) as f32;
                if y + r + 1 < h {
                    sum += tmp[(y + r + 1) * w + x];
                }
                if y >= r {
                    sum -= tmp[(y - r) * w + x];
                }
            }
        }
    }
}

pub fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    if r <= 0.0 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?));
    }
    let mut pb = PathBuilder::new();
    if gpui::corner_is_circle(r, (w / 2.0, h / 2.0), 0.5) {
        // a circle, as gpui draws it, a quarter circle as a cubic is 0.5523 of the radius.
        let c = r * 0.5523;
        pb.move_to(x + r, y);
        pb.line_to(x + w - r, y);
        pb.cubic_to(x + w - r + c, y, x + w, y + r - c, x + w, y + r);
        pb.line_to(x + w, y + h - r);
        pb.cubic_to(x + w, y + h - r + c, x + w - r + c, y + h, x + w - r, y + h);
        pb.line_to(x + r, y + h);
        pb.cubic_to(x + r - c, y + h, x, y + h - r + c, x, y + h - r);
        pb.line_to(x, y + r);
        pb.cubic_to(x, y + r - c, x + r - c, y, x + r, y);
        pb.close();
        return pb.finish();
    }
    // continuous corners, the curve gpui's renderer draws (`gpui::corner_sdf`): control points in radii from the
    // corner along each side, a side shorter than two reaches pulls its first three in.
    const M: [f32; 4] = [0.631_494, 0.372_824, 0.169_060, 0.074_911_4];
    let reach = gpui::CONTINUOUS_CORNER_REACH;
    let side = |half: f32| {
        let s = ((half / r - 1.0) / (reach - 1.0)).clamp(0.0, 1.0);
        [1.0 + (reach - 1.0) * s, 0.96 + 0.128_490 * s, 0.82 + 0.048_407 * s]
    };
    let (sx, sy) = (side(w / 2.0), side(h / 2.0));
    let corner = |pb: &mut PathBuilder, first: [f32; 3], second: [f32; 3], at: &dyn Fn(f32, f32) -> (f32, f32)| {
        let pt = |p: f32, q: f32| at(p * r, q * r);
        let (a, b, c) = (pt(first[1], 0.0), pt(first[2], 0.0), pt(M[0], M[3]));
        pb.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1);
        let (a, b, c) = (pt(M[1], M[2]), pt(M[2], M[1]), pt(M[3], M[0]));
        pb.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1);
        let (a, b, c) = (pt(0.0, second[2]), pt(0.0, second[1]), pt(0.0, second[0]));
        pb.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1);
    };
    let (right, bottom) = (x + w, y + h);
    pb.move_to(x + sx[0] * r, y);
    pb.line_to(right - sx[0] * r, y);
    corner(&mut pb, sx, sy, &|p, q| (right - p, y + q));
    pb.line_to(right, bottom - sy[0] * r);
    corner(&mut pb, sy, sx, &|p, q| (right - q, bottom - p));
    pb.line_to(x + sx[0] * r, bottom);
    corner(&mut pb, sx, sy, &|p, q| (x + p, bottom - q));
    pb.line_to(x, y + sy[0] * r);
    corner(&mut pb, sy, sx, &|p, q| (x + q, y + p));
    pb.close();
    pb.finish()
}

fn svg_pixmap(svg: &[u8], w: u32, h: u32) -> Option<Pixmap> {
    let text = String::from_utf8_lossy(svg).replace("#000", "#fff");
    let tree = resvg::usvg::Tree::from_data(text.as_bytes(), &resvg::usvg::Options::default()).ok()?;
    let mut pm = Pixmap::new(w.max(1), h.max(1))?;
    let size = tree.size();
    let k = (w as f32 / size.width()).min(h as f32 / size.height());
    resvg::render(&tree, Transform::from_scale(k, k), &mut pm.as_mut());
    Some(pm)
}

pub fn pixmap(img: &RgbaImage) -> Option<Pixmap> {
    let mut px = Pixmap::new(img.width(), img.height())?;
    for (dst, src) in px.pixels_mut().iter_mut().zip(img.pixels()) {
        let [r, g, b, a] = src.0;
        let pre = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
        *dst = tiny_skia::PremultipliedColorU8::from_rgba(pre(r), pre(g), pre(b), a).unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
    }
    Some(px)
}

pub fn cover_image(library: &dyn Library, key: Option<&str>, side_px: u32) -> Option<RgbaImage> {
    let bytes = library.album_thumbnail(key?, side_px.max(64))?;
    Some(image::load_from_memory(&bytes).ok()?.to_rgba8())
}

fn cover(library: &dyn Library, key: Option<&str>, side_px: u32) -> Option<Pixmap> {
    pixmap(&cover_image(library, key, side_px)?)
}

pub fn turned_art(image: &RgbaImage, side: f32, radius: f32, degrees: f32, shadow: (u32, f32, f32), k: f32) -> Option<(RgbaImage, f32)> {
    let room = (side * 0.25 + shadow.1 + shadow.2).ceil();
    let full = side + room * 2.0;
    let mut c = Canvas::new((full * k).ceil() as u32, (full * k).ceil() as u32, k)?;
    let cover = pixmap(image);
    c.turn = Some((degrees, full / 2.0, full / 2.0));
    c.shadow(room, room, side, side, radius, shadow);
    c.art(cover.as_ref(), room, room, side, side, radius, 1.0);
    Some((to_image(&c.px), room * k))
}

pub fn to_image(px: &Pixmap) -> RgbaImage {
    let mut img = RgbaImage::new(px.width(), px.height());
    for (dst, src) in img.pixels_mut().zip(px.pixels()) {
        let c = src.demultiply();
        dst.0 = [c.red(), c.green(), c.blue(), c.alpha()];
    }
    img
}

pub fn picture_colors(library: &dyn Library, key: &str) -> Option<([Srgb; 4], f32)> {
    let img = cover_image(library, Some(key), 64)?;
    let side = ROUNDUP_COLOR_SIDE;
    let small = image::imageops::resize(&img, side, side, image::imageops::FilterType::Triangle);
    let px: Vec<[f32; 3]> = small.pixels().map(|p| crate::color::oklab(Srgb { r: f32::from(p[0]) / 255.0, g: f32::from(p[1]) / 255.0, b: f32::from(p[2]) / 255.0 })).collect();
    let total = px.len().max(1) as f32;
    let clusters: Vec<(f32, f32, f32, f32)> = crate::color::picture_clusters(&px).into_iter().map(|(p, share)| (p[0], p[1].hypot(p[2]), p[2].atan2(p[1]).to_degrees().rem_euclid(360.0), share / total)).collect();
    crate::roundup_slides::picture_ring(&clusters)
}

pub fn draw_pieces(c: &mut Canvas, pieces: &[Piece], inks: &Inks, library: &dyn Library) {
    for p in pieces {
        match &p.kind {
            Kind::Text { text, font, size, ink, opacity, .. } => {
                let w = font.weight();
                let Some(f) = face(w) else { continue };
                let k = size / f.units_per_em() as f32;
                let (asc, desc) = (f.ascender() as f32 * k, f.descender() as f32 * k);
                c.ink = inks.of(*ink);
                c.text_on(text, *size, w, p.alpha * opacity, p.x, p.y + (p.h - (asc - desc)) / 2.0 + asc, f32::MAX, Align::Left);
            }
            Kind::Art { key, round, radius, turn, .. } => {
                let img = cover(library, key.as_deref(), (p.w * c.k).round() as u32);
                let r = if *round { p.w / 2.0 } else { *radius };
                if *turn != 0.0 {
                    c.turn = Some((*turn, p.x + p.w / 2.0, p.y + p.h / 2.0));
                }
                c.art(img.as_ref(), p.x, p.y, p.w, p.h, r, p.alpha);
                c.turn = None;
            }
            Kind::Rule => c.rect(p.x, p.y, p.w, p.h.max(1.0), 0.0, color(inks.dim, ROUNDUP_RULE * p.alpha)),
            Kind::Mark { trim, .. } => {
                let mut pb = PathBuilder::new();
                const STEPS: usize = 192;
                let end = (STEPS as f32 * trim.clamp(0.0, 1.0)).round() as usize;
                for i in 0..=end {
                    let (x, y) = crate::roundup_slides::mark_point(i as f32 / STEPS as f32 * std::f32::consts::TAU, p.w, crate::roundup_slides::MARK_STROKE);
                    if i == 0 { pb.move_to(p.x + x, p.y + y) } else { pb.line_to(p.x + x, p.y + y) }
                }
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color(color(inks.display, p.alpha));
                    paint.anti_alias = true;
                    let stroke = Stroke { width: 4.0, line_join: tiny_skia::LineJoin::Round, ..Stroke::default() };
                    c.px.stroke_path(&path, &paint, &stroke, c.at(), None);
                }
            }
            Kind::Laps { globe, station } => {
                let side = p.w;
                let (left, top) = (p.x, p.y + (p.h - side) / 2.0);
                let g = side * ROUNDUP_LAPS_GLOBE;
                c.glyph(include_bytes!("../assets/icons/globe-hemisphere-west-regular.svg"), left + (side - g) / 2.0, top + (side - g) / 2.0, g, g, inks.display, p.alpha * globe);
                let st = side * ROUNDUP_LAPS_STATION;
                let (sx, sy) = ROUNDUP_LAPS_STATION_AT;
                c.glyph(include_bytes!("../assets/icons/tabler-satellite.svg"), left + side * (0.5 + sx) - st / 2.0, top + side * (0.5 + sy) - st / 2.0, st, st, inks.display, p.alpha * station);
            }
            Kind::Bars(heights) => {
                let bar = p.w * 3.0 / 13.0;
                for (i, h) in heights.iter().enumerate() {
                    let bh = p.h * h;
                    c.rect(p.x + i as f32 * (bar + p.w * 2.0 / 13.0), p.y + p.h - bh, bar, bh, bar / 2.0, color(inks.display, p.alpha));
                }
            }
        }
    }
}

pub fn banner(year: i32, accent: Srgb, size: (u32, u32), scale: f32, k: f32) -> Option<RgbaImage> {
    let hue = crate::roundup_slides::hue(Slide::Card(RoundupCard::Intro), accent);
    let ring = crate::roundup_slides::ring(hue);
    let ink = Inks::new(hue, &ring).display;
    let frame = roundup_field::Frame { colors: ring, quiet: ROUNDUP_BANNER_QUIET, zoom: ROUNDUP_BANNER_REGION, flash: 0.0, t: ROUNDUP_FIELD_STILL, depth: ROUNDUP_BANNER_SCAN_DEPTH };
    let mut img = roundup_field::still(&frame, size.0, size.1, scale);
    let (w, h) = (size.0 as f32, size.1 as f32);
    let text = year.to_string();
    let pad = ROUNDUP_BANNER_PAD_X * BASE_SCALE;
    let title_w = (ROUNDUP_BANNER_TITLE_W * BASE_SCALE).min((w / k - 2.0 * pad).max(1.0));
    let room = w / k - pad - title_w - ROUNDUP_BANNER_YEAR_GAP * BASE_SCALE - ROUNDUP_BANNER_YEAR_PAD * BASE_SCALE;
    let full = ROUNDUP_BANNER_YEAR * BASE_SCALE;
    let natural = text_width(&text, full, Weight::Display);
    let points = if natural <= room { full } else { (full * ROUNDUP_FIT_MIN).max((full * room / natural).floor()) };
    let mut layer = Canvas::new(size.0, size.1, k)?;
    let tw = text_width(&text, points, Weight::Display);
    let right = w / k - ROUNDUP_BANNER_YEAR_PAD * BASE_SCALE;
    let lh = crate::roundup_slides::line_height(crate::roundup_slides::Font::Display, points);
    let top = (h / k - lh) / 2.0;
    if room >= ROUNDUP_BANNER_YEAR_MIN_W * BASE_SCALE
        && let Some(f) = face(Weight::Display)
    {
        let s = points / f.units_per_em() as f32;
        let (asc, desc) = (f.ascender() as f32 * s, f.descender() as f32 * s);
        layer.text_on(&text, points, Weight::Display, 1.0, right - tw, top + (lh - (asc - desc)) / 2.0 + asc, f32::MAX, Align::Left);
    }
    let (x0, y0, x1, y1) = ((right - tw) * k, top * k, right * k, (top + lh) * k);
    let pitch = ROUNDUP_DOT_PITCH * scale;
    let base = Srgb::hex(ROUNDUP_FIELD_BASE);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let across = fx / w;
        let wash = ROUNDUP_BANNER_SCRIM.windows(2).find(|s| across <= s[1].1).map_or(0.0, |s| s[0].0 + (s[1].0 - s[0].0) * (across - s[0].1) / (s[1].1 - s[0].1));
        let mut c = [0, 1, 2].map(|i| f32::from(p.0[i]) / 255.0);
        c = [c[0] + (base.r - c[0]) * wash, c[1] + (base.g - c[1]) * wash, c[2] + (base.b - c[2]) * wash];
        let a = layer.px.pixel(x, y).map_or(0.0, |q| f32::from(q.alpha()) / 255.0);
        if a > 0.0 {
            let along = (((fx - x0) / (x1 - x0).max(1.0) + (fy - y0) / (y1 - y0).max(1.0)) / 2.0).clamp(0.0, 1.0);
            let fade = 1.0 - (1.0 - ROUNDUP_BANNER_YEAR_FADE) * along;
            let (cx, cy) = (((fx / pitch).floor() + 0.5) * pitch, ((fy / pitch).floor() + 0.5) * pitch);
            let r = pitch * ROUNDUP_BANNER_YEAR_DOT / 2.0;
            let dot = (r + 0.5 - (fx - cx).hypot(fy - cy)).clamp(0.0, 1.0);
            let add = a * fade * dot * ROUNDUP_BANNER_YEAR_ALPHA;
            c = [c[0] + ink.r * add, c[1] + ink.g * add, c[2] + ink.b * add];
        }
        let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        p.0 = [r, g, b, 255];
    }
    Some(img)
}

pub fn render_png(slide: Slide, page: &RoundupPage, labels: &Labels, library: &dyn Library) -> Option<Vec<u8>> {
    render(slide, page, labels, library)?.encode_png().ok()
}

pub fn render(slide: Slide, page: &RoundupPage, labels: &Labels, library: &dyn Library) -> Option<Pixmap> {
    if slide == Slide::Card(RoundupCard::Summary) {
        let (pw, _) = ROUNDUP_EXPORT_PX;
        return crate::roundup_face::render(page, labels, library, pw as f32 / ROUNDUP_EXPORT_POINTS.0);
    }
    let k = ROUNDUP_SLIDE_EXPORT_SCALE;
    let (w, h) = (ROUNDUP_SLIDE.0 * BASE_SCALE, ROUNDUP_SLIDE.1 * BASE_SCALE);
    let end = ROUNDUP_BUILD_END;
    let picture = |key: &SharedString| picture_colors(library, key);
    let colors = crate::roundup_slides::colors(slide, page, labels.accent, end, true, &picture);
    let inks = crate::roundup_slides::inks(slide, page, labels.accent, end, true, &picture);
    let frame = roundup_field::Frame { colors, quiet: crate::view_roundup::quiet(slide), zoom: 0.0, flash: 0.0, t: ROUNDUP_FIELD_STILL, depth: ROUNDUP_SCAN_DEPTH };
    let field = roundup_field::still(&frame, (w * k).round() as u32, (h * k).round() as u32, k);
    let mut c = Canvas { px: pixmap(&field)?, k, ink: WHITE, tracking: 0.0, turn: None };
    let pieces = crate::roundup_slides::layout(slide, &crate::roundup_slides::Moment { page, s: end, reduced: true, clock: 0.0, listener: labels.listener.as_deref() });
    draw_pieces(&mut c, &pieces, &inks, library);
    let edge = ROUNDUP_EXPORT_EDGE * BASE_SCALE;
    let title = TEXT_LG * BASE_SCALE;
    c.ink = WHITE;
    c.text(&labels.title, title, Weight::Semi, 0.9, w / 2.0, edge - title * 0.6, w - 2.0 * edge, Align::Center);
    let mark = ROUNDUP_EXPORT_MARK * BASE_SCALE;
    c.lockup((w - Canvas::lockup_width(mark)) / 2.0, h - edge - mark / 2.0, mark, inks.display, 1.0);
    Some(c.px)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::RoundupItem;

    fn item(title: &str, plays: u32) -> RoundupItem {
        RoundupItem { id: format!("s-{title}-{plays}").into(), title: title.into(), sub: "Someone With A Very Long Artist Name Indeed".into(), art: None, plays, minutes: plays * 3, duration: 200 }
    }

    pub(crate) fn busy_page() -> RoundupPage {
        let long = "A Song Title Long Enough That It Never Fits On One Line Of The Card At All";
        RoundupPage {
            year: 2026,
            banner: true,
            complete: false,
            plays: 3000,
            minutes: 12000,
            songs: 900,
            artists: 300,
            cards: crate::view_roundup::ORDER.to_vec(),
            top_songs: (0..5).map(|i| item(long, 80 - i)).collect(),
            top_artists: (0..5).map(|i| item("Artist", 400 - i)).collect(),
            top_albums: (0..5).map(|i| item(long, 200 - i)).collect(),
            months: (1..=11).map(|m| (m, item(long, 0))).collect(),
            biggest_day: Some((20500, 90, 360, item(long, 4))),
            first: Some((item(long, 0), 1_767_300_000)),
            last: Some((item(long, 0), 1_795_300_000)),
            genres: vec![("Pop".into(), 0.28), ("Rock".into(), 0.2), ("Electronic Dance Music And More".into(), 0.1)],
            new_artists: 100,
            top_new_artists: (0..3).map(|i| item(long, 70 - i)).collect(),
            streak: (15, 20520, 20534, 300),
            active_days: 200,
            laps: 150,
            top_artist_song: Some(item("Artist's song", 50)),
            top_album_song: Some(item("Album's song", 40)),
            top_genre_song: Some(item("Genre's song", 30)),
            top_new_artist_song: Some(item("New song", 20)),
        }
    }

    #[test]
    fn every_card_and_summary_draws_with_long_names_and_no_pictures() {
        let page = busy_page();
        let library = crate::sample::empty();
        for summary in crate::roundup_face::Choices::every() {
            let labels = Labels::now(&page, Some("Someone With A Long Name"), Srgb::hex(0x5a93f5), summary, 512);
            let only_summary = summary != crate::roundup_face::Choices::default();
            for slide in crate::roundup_slides::slides(&page) {
                if slide == Slide::Landed || (only_summary && slide != Slide::Card(RoundupCard::Summary)) {
                    continue;
                }
                let png = render_png(slide, &page, &labels, library.as_ref()).expect("a picture");
                let img = image::load_from_memory(&png).unwrap();
                let want = if slide == Slide::Card(RoundupCard::Summary) {
                    ROUNDUP_EXPORT_PX
                } else {
                    ((ROUNDUP_SLIDE.0 * BASE_SCALE * ROUNDUP_SLIDE_EXPORT_SCALE).round() as u32, (ROUNDUP_SLIDE.1 * BASE_SCALE * ROUNDUP_SLIDE_EXPORT_SCALE).round() as u32)
                };
                assert_eq!((img.width(), img.height()), want);
            }
        }
    }
}
