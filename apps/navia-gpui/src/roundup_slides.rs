
use gpui::SharedString;
use navia_core::library::roundup::RoundupCard;

use crate::color::{Srgb, fit_oklch, to_oklch, warmed};
use crate::i18n::{fmt_dec, fmt_int, fmt_day_month, fmt_month, tr, trf, trn, trnf};
use crate::model::RoundupPage;
use crate::roundup_export::Weight;
use crate::theme::BASE_SCALE;
use crate::theme::size::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slide {
    Card(RoundupCard),
    Landed,
}

pub fn slides(page: &RoundupPage) -> Vec<Slide> {
    page.cards.iter().map(|c| Slide::Card(*c)).chain([Slide::Landed]).collect()
}

fn px(v: f32) -> f32 {
    v * BASE_SCALE
}

fn pt(token: f32) -> f32 {
    token * BASE_SCALE
}

pub fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

pub fn smooth(x: f32) -> f32 {
    let x = clamp01(x);
    x * x * (3.0 - 2.0 * x)
}

pub fn ease_out(x: f32) -> f32 {
    1.0 - (1.0 - clamp01(x)).powi(4)
}

fn at(step: f32) -> f32 {
    ROUNDUP_RESULT + step * ROUNDUP_STEP
}

fn rank_at(i: usize, n: usize) -> f32 {
    if i == 0 { opens(n) + ROUNDUP_STEP / 2.0 } else { ROUNDUP_RANK_FIRST + (n - 1 - i) as f32 * ROUNDUP_RANK_GAP }
}

fn opens(n: usize) -> f32 {
    ROUNDUP_RANK_FIRST + n.saturating_sub(1) as f32 * ROUNDUP_RANK_GAP + ROUNDUP_STEP / 2.0
}

pub fn rank_landed(n: usize) -> f32 {
    rank_at(0, n) + ROUNDUP_RANK_LAND
}

pub fn picture_landed() -> f32 {
    at(0.0) + ROUNDUP_ARRIVE
}

fn count(value: u32, s: f32, from: f32, length: f32, reduced: bool) -> u32 {
    if reduced { value } else { (value as f32 * ease_out((s - from) / length)).floor() as u32 }
}

pub struct Fly {
    pub zoom: f32,
    pub flash: f32,
    pub mix: f32,
}

impl Fly {
    pub fn at(x: Option<f32>, reduced: bool) -> Self {
        let Some(x) = x else { return Self { zoom: 0.0, flash: 0.0, mix: 1.0 } };
        if reduced {
            return Self { zoom: 0.0, flash: 0.0, mix: smooth(x) };
        }
        let bell = (std::f32::consts::PI * x).sin().powi(2);
        Self { zoom: smooth(x), flash: ROUNDUP_FLY_FLASH * bell, mix: smooth((x - 0.25) / 0.5) }
    }
}

fn flicker(t: f32) -> f32 {
    let t = f64::from(t);
    let hash = |x: f64| {
        let v = (x * 127.1 + 311.7).sin() * 43758.5453;
        v - v.floor()
    };
    let mut f = 1.0 - 0.03 * (0.5 + 0.5 * (t * 2.3).sin()) * (0.5 + 0.5 * (t * 0.71 + 1.3).sin());
    let r = hash((t / 0.11).floor());
    if r > 0.95 {
        f *= 0.62;
    } else if r > 0.88 {
        f *= 0.82;
    }
    let window = (t / 3.3).floor();
    let into = t - window * 3.3;
    if hash(window + 17.0) > 0.66 {
        let d = into - (0.4 + 2.0 * hash(window + 5.0));
        if (0.0..0.06).contains(&d) || (0.13..0.18).contains(&d) {
            f *= 0.45;
        }
    }
    f as f32
}

pub fn warming(d: f32) -> bool {
    d >= 0.0 && d < ROUNDUP_GLOW_WARM + ROUNDUP_GLOW_FADE
}

fn warm_up(d: f32, clock: f32) -> f32 {
    if !warming(d) {
        return 0.0;
    }
    if d < ROUNDUP_GLOW_WARM {
        return clamp01(d / 0.15) * flicker(clock);
    }
    1.0 - smooth((d - ROUNDUP_GLOW_WARM) / ROUNDUP_GLOW_FADE)
}

pub fn ring(hue: f32) -> [Srgb; 4] {
    ROUNDUP_RING.map(|(l, c, step)| fit_oklch(l, c, warmed(hue + step)))
}

pub fn hue(slide: Slide, accent: Srgb) -> f32 {
    match slide {
        Slide::Card(RoundupCard::Intro) => to_oklch(accent).h,
        Slide::Landed => ROUNDUP_LANDED_HUE,
        Slide::Card(card) => ROUNDUP_HUES[crate::view_roundup::ORDER.iter().position(|c| *c == card).unwrap_or(0)],
    }
}

fn contrast(a: Srgb, b: Srgb) -> f32 {
    let (la, lb) = (a.luminance(), b.luminance());
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inks {
    pub display: Srgb,
    pub body: Srgb,
    pub dim: Srgb,
}

impl Inks {
    pub fn new(hue: f32, field: &[Srgb; 4]) -> Self {
        let b = Srgb::hex(ROUNDUP_FIELD_BASE);
        let k = ROUNDUP_UNDER_TEXT;
        let mut under = vec![b];
        under.extend(field.iter().map(|c| Srgb { r: 1.0 - (1.0 - b.r) * (1.0 - c.r * k), g: 1.0 - (1.0 - b.g) * (1.0 - c.g * k), b: 1.0 - (1.0 - b.b) * (1.0 - c.b * k) }));
        let lightest = |from: f32, chroma: f32, wanted: f32| {
            let mut l = from;
            while l < 0.99 {
                let c = fit_oklch(l, chroma, hue);
                if under.iter().all(|u| contrast(c, *u) >= wanted) {
                    return Some(c);
                }
                l += 0.01;
            }
            None
        };
        Self {
            display: lightest(ROUNDUP_INK_FROM, ROUNDUP_INK_CHROMA, ROUNDUP_INK_CONTRAST).unwrap_or_else(|| fit_oklch(0.97, 0.05, hue)),
            body: lightest(ROUNDUP_BODY_INK.0, ROUNDUP_BODY_INK.1, ROUNDUP_BODY_INK.2).unwrap_or(WHITE),
            dim: lightest(ROUNDUP_DIM_INK.0, ROUNDUP_DIM_INK.1, ROUNDUP_DIM_INK.2).unwrap_or(WHITE),
        }
    }

    pub fn toward(&self, other: &Inks, m: f32) -> Inks {
        Inks { display: other.display.mix(self.display, m), body: other.body.mix(self.body, m), dim: other.dim.mix(self.dim, m) }
    }

    pub fn of(&self, ink: Ink) -> Srgb {
        match ink {
            Ink::Display => self.display,
            Ink::Body => self.body,
            Ink::Dim => self.dim,
        }
    }
}

const WHITE: Srgb = Srgb { r: 1.0, g: 1.0, b: 1.0 };

pub fn picture_ring(clusters: &[(f32, f32, f32, f32)]) -> Option<([Srgb; 4], f32)> {
    let mut ranked: Vec<&(f32, f32, f32, f32)> = clusters.iter().filter(|c| c.1 >= ROUNDUP_PICTURE_CHROMA).collect();
    ranked.sort_by(|a, b| (b.1 * b.3.sqrt()).total_cmp(&(a.1 * a.3.sqrt())));
    let mut hues: Vec<f32> = Vec::new();
    for c in ranked {
        let h = c.2.rem_euclid(360.0);
        if hues.iter().all(|x| (((h - x + 540.0).rem_euclid(360.0)) - 180.0).abs() >= ROUNDUP_PICTURE_HUE_GAP) {
            hues.push(h);
        }
        if hues.len() == 2 {
            break;
        }
    }
    let lead = *hues.first()?;
    let h = [lead, lead, hues.get(1).copied().unwrap_or(lead + ROUNDUP_RING[2].2), lead + ROUNDUP_RING[3].2];
    Some((std::array::from_fn(|i| fit_oklch(ROUNDUP_RING[i].0, ROUNDUP_RING[i].1, warmed(h[i]))), warmed(lead)))
}

pub fn lead(slide: Slide, page: &RoundupPage) -> Option<(Option<SharedString>, f32)> {
    let first = |list: &[crate::model::RoundupItem]| list.first().and_then(|a| a.art.clone());
    match slide {
        Slide::Card(RoundupCard::TopArtists) => Some((first(&page.top_artists), rank_landed(page.top_artists.len()))),
        Slide::Card(RoundupCard::TopSongs) => Some((first(&page.top_songs), rank_landed(page.top_songs.len()))),
        Slide::Card(RoundupCard::TopAlbums) => Some((first(&page.top_albums), rank_landed(page.top_albums.len()))),
        Slide::Card(RoundupCard::TopArtist) => Some((first(&page.top_artists), picture_landed())),
        Slide::Card(RoundupCard::TopSong) => Some((first(&page.top_songs), picture_landed())),
        Slide::Card(RoundupCard::TopAlbum) => Some((first(&page.top_albums), picture_landed())),
        _ => None,
    }
}

fn shift(slide: Slide, page: &RoundupPage, s: f32, reduced: bool, picture: &dyn Fn(&SharedString) -> Option<([Srgb; 4], f32)>) -> Option<(([Srgb; 4], f32), f32)> {
    let (key, from) = lead(slide, page)?;
    let colors = picture(key.as_ref()?)?;
    let x = s - from;
    let m = if reduced { clamp01(x / ROUNDUP_REVEAL_REDUCED) } else { smooth(x / ROUNDUP_COLOR_SHIFT) };
    (m > 0.0).then_some((colors, m))
}

pub fn colors(slide: Slide, page: &RoundupPage, accent: Srgb, s: f32, reduced: bool, picture: &dyn Fn(&SharedString) -> Option<([Srgb; 4], f32)>) -> [Srgb; 4] {
    let own = ring(hue(slide, accent));
    match shift(slide, page, s, reduced, picture) {
        Some(((to, _), m)) => std::array::from_fn(|i| to[i].mix(own[i], m)),
        None => own,
    }
}

pub fn inks(slide: Slide, page: &RoundupPage, accent: Srgb, s: f32, reduced: bool, picture: &dyn Fn(&SharedString) -> Option<([Srgb; 4], f32)>) -> Inks {
    let h = hue(slide, accent);
    let own = Inks::new(h, &ring(h));
    match shift(slide, page, s, reduced, picture) {
        Some(((to, to_hue), m)) => own.toward(&Inks::new(to_hue, &to), m),
        None => own,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    Display,
    Body,
    Dim,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Font {
    Display,
    Medium,
    Bold,
}

impl Font {
    pub fn weight(self) -> Weight {
        match self {
            Font::Display => Weight::Display,
            Font::Medium => Weight::Medium,
            Font::Bold => Weight::Bold,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Kind {
    Text { text: String, font: Font, size: f32, ink: Ink, opacity: f32, glow: f32 },
    Art { key: Option<SharedString>, round: bool, radius: f32, turn: f32, side: f32 },
    Rule,
    Mark { trim: f32, halo: f32 },
    Laps { globe: f32, station: f32 },
    Bars([f32; 3]),
}

#[derive(Clone, Debug)]
pub struct Piece {
    pub kind: Kind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub alpha: f32,
}

fn width(text: &str, font: Font, size: f32) -> f32 {
    crate::roundup_export::text_width(text, size, font.weight())
}

fn wrap(text: &str, font: Font, size: f32, max: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let next = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if line.is_empty() || width(&next, font, size) <= max {
            line = next;
        } else {
            lines.push(std::mem::replace(&mut line, word.to_string()));
        }
    }
    lines.push(line);
    lines
}

pub fn line_height(font: Font, size: f32) -> f32 {
    let natural = crate::roundup_export::line_spacing(font.weight()) * size;
    if font == Font::Display { natural - ROUNDUP_LINE_GAP * size } else { natural }
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Start,
    Center,
}

enum Node {
    Text { lines: Vec<String>, font: Font, size: f32, ink: Ink, opacity: f32, align: Align, glow: f32 },
    Leaf { kind: Kind, w: f32, h: f32 },
    V { items: Vec<Node>, gap: f32, align: Align },
    H { items: Vec<Node>, gap: f32, align: Align },
    Z(Vec<Node>),
    Spacer(f32),
    Frame { child: Box<Node>, w: Option<f32>, h: Option<f32>, align: Align },
    Pad { child: Box<Node>, top: f32, bottom: f32 },
    Fx { child: Box<Node>, alpha: f32, dy: f32, scale: f32 },
    Move { child: Box<Node>, dx: f32 },
}

impl Node {
    fn size(&self) -> (f32, f32) {
        match self {
            Node::Text { lines, font, size, .. } => (lines.iter().map(|l| width(l, *font, *size)).fold(0.0, f32::max), lines.len() as f32 * line_height(*font, *size)),
            Node::Leaf { w, h, .. } => (*w, *h),
            Node::V { items, gap, .. } => {
                let sized: Vec<(f32, f32)> = items.iter().filter(|i| !matches!(i, Node::Spacer(_))).map(Node::size).collect();
                (sized.iter().map(|s| s.0).fold(0.0, f32::max), sized.iter().map(|s| s.1).sum::<f32>() + gap * sized.len().saturating_sub(1) as f32)
            }
            Node::H { items, gap, .. } => {
                let sized: Vec<(f32, f32)> = items.iter().map(|i| if let Node::Spacer(m) = i { (*m, 0.0) } else { i.size() }).collect();
                (sized.iter().map(|s| s.0).sum::<f32>() + gap * sized.len().saturating_sub(1) as f32, sized.iter().map(|s| s.1).fold(0.0, f32::max))
            }
            Node::Z(items) => items.iter().map(Node::size).fold((0.0, 0.0), |a, b| (a.0.max(b.0), a.1.max(b.1))),
            Node::Spacer(m) => (*m, 0.0),
            Node::Frame { child, w, h, .. } => {
                let c = child.size();
                (w.unwrap_or(c.0), h.unwrap_or(c.1))
            }
            Node::Pad { child, top, bottom } => {
                let c = child.size();
                (c.0, c.1 + top + bottom)
            }
            Node::Fx { child, .. } | Node::Move { child, .. } => child.size(),
        }
    }

    fn place(&self, x: f32, y: f32, w: f32, h: f32, out: &mut Vec<Piece>) {
        let along = |align: Align, room: f32, used: f32| match align {
            Align::Start => 0.0,
            Align::Center => (room - used) / 2.0,
        };
        match self {
            Node::Text { lines, font, size, ink, opacity, align, glow } => {
                let lh = line_height(*font, *size);
                for (i, line) in lines.iter().enumerate() {
                    let lw = width(line, *font, *size);
                    out.push(Piece {
                        kind: Kind::Text { text: line.clone(), font: *font, size: *size, ink: *ink, opacity: *opacity, glow: *glow },
                        x: x + along(*align, w, lw),
                        y: y + i as f32 * lh,
                        w: lw,
                        h: lh,
                        alpha: 1.0,
                    });
                }
            }
            Node::Leaf { kind, w: lw, h: lh } => out.push(Piece { kind: kind.clone(), x: x + (w - lw) / 2.0, y: y + (h - lh) / 2.0, w: *lw, h: *lh, alpha: 1.0 }),
            Node::V { items, gap, align } => {
                let mut top = y + (h - self.size().1) / 2.0;
                for item in items.iter().filter(|i| !matches!(i, Node::Spacer(_))) {
                    let (iw, ih) = item.size();
                    item.place(x + along(*align, w, iw), top, iw, ih, out);
                    top += ih + gap;
                }
            }
            Node::H { items, gap, align } => {
                let natural = self.size();
                let spacers = items.iter().filter(|i| matches!(i, Node::Spacer(_))).count();
                let extra = if spacers > 0 { (w - natural.0).max(0.0) / spacers as f32 } else { 0.0 };
                let mut left = x + if spacers > 0 { 0.0 } else { (w - natural.0) / 2.0 };
                for item in items {
                    if let Node::Spacer(m) = item {
                        left += m + extra + gap;
                        continue;
                    }
                    let (iw, ih) = item.size();
                    item.place(left, y + along(*align, h, ih), iw, ih, out);
                    left += iw + gap;
                }
            }
            Node::Z(items) => {
                for item in items {
                    let (iw, ih) = item.size();
                    item.place(x + (w - iw) / 2.0, y + (h - ih) / 2.0, iw, ih, out);
                }
            }
            Node::Spacer(_) => {}
            Node::Frame { child, align, .. } => {
                let (cw, ch) = child.size();
                let cw = if matches!(**child, Node::H { .. }) { w.max(cw) } else { cw };
                child.place(x + along(*align, w, cw), y + (h - ch) / 2.0, cw, ch, out);
            }
            Node::Pad { child, top, bottom } => child.place(x, y + top, w, h - top - bottom, out),
            Node::Move { child, dx } => {
                let start = out.len();
                child.place(x, y, w, h, out);
                for p in &mut out[start..] {
                    p.x += dx;
                }
            }
            Node::Fx { child, alpha, dy, scale } => {
                let start = out.len();
                child.place(x, y, w, h, out);
                let (cx, cy) = (x + w / 2.0, y + h / 2.0);
                for p in &mut out[start..] {
                    p.alpha *= alpha;
                    if (*scale - 1.0).abs() > 1e-4 {
                        p.x = cx + (p.x - cx) * scale;
                        p.y = cy + (p.y - cy) * scale;
                        p.w *= scale;
                        p.h *= scale;
                        if let Kind::Text { size, .. } = &mut p.kind {
                            *size *= scale;
                        }
                    }
                    p.y += dy;
                }
            }
        }
    }
}

fn v(items: Vec<Node>, gap: f32, align: Align) -> Node {
    Node::V { items, gap, align }
}

fn h(items: Vec<Node>, gap: f32, align: Align) -> Node {
    Node::H { items, gap, align }
}

fn frame(child: Node, w: Option<f32>, hh: Option<f32>, align: Align) -> Node {
    Node::Frame { child: Box::new(child), w, h: hh, align }
}

fn pad(child: Node, top: f32) -> Node {
    Node::Pad { child: Box::new(child), top, bottom: 0.0 }
}

fn fx(child: Node, alpha: f32, dy: f32, scale: f32) -> Node {
    Node::Fx { child: Box::new(child), alpha, dy, scale }
}

fn art(key: Option<SharedString>, side: (f32, f32), round: bool, radius: f32) -> Node {
    Node::Leaf { kind: Kind::Art { key, round, radius, turn: 0.0, side: side.0 }, w: side.0, h: side.1 }
}

pub struct Moment<'a> {
    pub page: &'a RoundupPage,
    pub s: f32,
    pub reduced: bool,
    pub clock: f32,
    pub listener: Option<&'a str>,
}

impl Moment<'_> {
    fn display(&self, text: &str, size: f32, wide: f32, align: Align, fit: bool, opacity: f32) -> Node {
        let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        let size = if fit {
            let widest = lines.iter().map(|l| width(l, Font::Display, size)).fold(0.0, f32::max);
            if widest <= wide { size } else { (size * ROUNDUP_FIT_MIN).max((size * wide / widest).floor()) }
        } else {
            size
        };
        if fit && lines.iter().any(|l| width(l, Font::Display, size) > wide) {
            lines = lines.iter().flat_map(|l| wrap(l, Font::Display, size, wide)).collect();
        }
        Node::Text { lines, font: Font::Display, size, ink: Ink::Display, opacity, align, glow: 0.0 }
    }

    fn display_at(&self, text: &str, size: f32, align: Align) -> Node {
        self.display(text, size, pt(ROUNDUP_MAX_W), align, true, 1.0)
    }

    fn fact(&self, text: &str, dim: bool, size: f32, max: f32, align: Align) -> Node {
        let lines = wrap(text, Font::Medium, size, max);
        Node::Text { lines, font: Font::Medium, size, ink: if dim { Ink::Dim } else { Ink::Body }, opacity: 1.0, align, glow: 0.0 }
    }

    fn fact_line(&self, text: &str, dim: bool, size: f32, max: f32) -> Node {
        let mut shown = text.to_string();
        let mut kept: Vec<char> = text.chars().collect();
        while width(&shown, Font::Medium, size) > max && kept.len() > 1 {
            kept.pop();
            shown = format!("{}…", kept.iter().collect::<String>().trim_end());
        }
        Node::Text { lines: vec![shown], font: Font::Medium, size, ink: if dim { Ink::Dim } else { Ink::Body }, opacity: 1.0, align: Align::Start, glow: 0.0 }
    }

    fn reveal(&self, node: Node, from: f32, length: f32) -> Node {
        let a = if self.reduced { clamp01((self.s - from) / ROUNDUP_REVEAL_REDUCED) } else { ease_out((self.s - from) / length) };
        fx(node, a, if self.reduced { 0.0 } else { (1.0 - a) * pt(ROUNDUP_RISE) }, 1.0)
    }

    fn rev(&self, node: Node, from: f32) -> Node {
        self.reveal(node, from, ROUNDUP_REVEAL)
    }

    fn arrive(&self, node: Node, from: f32) -> Node {
        if self.reduced {
            return fx(node, clamp01((self.s - from) / ROUNDUP_REVEAL_REDUCED), 0.0, 1.0);
        }
        let a = ease_out((self.s - from) / ROUNDUP_ARRIVE);
        fx(node, a, (1.0 - a) * pt(ROUNDUP_ARRIVE_RISE), ROUNDUP_ARRIVE_SCALE + (1.0 - ROUNDUP_ARRIVE_SCALE) * a)
    }

    fn glow(&self, mut node: Node, from: f32) -> Node {
        let level = if self.reduced { 0.0 } else { warm_up(self.s - from, self.clock + 1.7) };
        if let Node::Text { glow, .. } = &mut node {
            *glow = level;
        }
        node
    }

    fn opacity(&self, node: Node, a: f32) -> Node {
        fx(node, a, 0.0, 1.0)
    }

    fn teaser(&self, text: &str) -> Node {
        let a = if self.reduced { 0.0 } else { clamp01((self.s - ROUNDUP_TEASER_IN) / 0.5) * (1.0 - clamp01((self.s - ROUNDUP_TEASER_OUT) / 0.4)) };
        self.opacity(self.display(text, pt(ROUNDUP_HEAD), pt(ROUNDUP_WIDE), Align::Center, true, 1.0), a)
    }

    fn num(&self, value: u32, from: f32, length: f32) -> String {
        fmt_int(i64::from(count(value, self.s, from, length, self.reduced)))
    }

    fn tube_mark(&self) -> Node {
        let s = self.s;
        let trim = if self.reduced { 1.0 } else { ease_out((s - ROUNDUP_TEASER_IN) / (ROUNDUP_RESULT - ROUNDUP_TEASER_IN)) };
        let halo = if self.reduced { 0.0 } else { warm_up(s - ROUNDUP_TEASER_IN, self.clock) };
        let side = pt(ROUNDUP_MARK);
        self.opacity(Node::Leaf { kind: Kind::Mark { trim, halo }, w: side, h: side }, clamp01((s - ROUNDUP_TEASER_IN) / ROUNDUP_REVEAL_REDUCED))
    }

    fn stat(&self, label: &str, value: String) -> Node {
        v(
            vec![
                Node::Text { lines: vec![label.to_uppercase()], font: Font::Bold, size: pt(ROUNDUP_LABEL), ink: Ink::Dim, opacity: 1.0, align: Align::Start, glow: 0.0 },
                self.display(&value, pt(ROUNDUP_STAT), 0.0, Align::Start, false, 1.0),
            ],
            px(6.0),
            Align::Start,
        )
    }
}

struct Ranked {
    title: String,
    sub: Option<String>,
    key: Option<SharedString>,
    plays: u32,
    round: bool,
}

pub fn layout(slide: Slide, m: &Moment) -> Vec<Piece> {
    let root = match slide {
        Slide::Landed => landed(m),
        Slide::Card(card) => match card {
            RoundupCard::Intro => intro(m),
            RoundupCard::Minutes => minutes(m),
            RoundupCard::TopArtist => top_artist(m),
            RoundupCard::TopArtists => ranked(m, tr("Your top artists"), m.page.top_artists.iter().map(|a| Ranked { title: a.title.to_string(), sub: None, key: a.art.clone(), plays: a.plays, round: true }).collect()),
            RoundupCard::TopSong => top_song(m),
            RoundupCard::TopSongs => ranked(m, tr("Your top songs"), m.page.top_songs.iter().map(|a| Ranked { title: a.title.to_string(), sub: Some(a.sub.to_string()), key: a.art.clone(), plays: a.plays, round: false }).collect()),
            RoundupCard::TopAlbum => top_album(m),
            RoundupCard::TopAlbums => ranked(m, tr("Your top albums"), m.page.top_albums.iter().map(|a| Ranked { title: a.title.to_string(), sub: Some(a.sub.to_string()), key: a.art.clone(), plays: a.plays, round: false }).collect()),
            RoundupCard::Months => months(m),
            RoundupCard::BiggestDay => biggest_day(m),
            RoundupCard::Genres => genres(m),
            RoundupCard::NewArtists => new_artists(m),
            RoundupCard::Bookends => bookends(m),
            RoundupCard::Streak => streak(m),
            RoundupCard::Laps => laps(m),
            RoundupCard::Summary => None,
        },
    };
    let mut out = Vec::new();
    if let Some(root) = root {
        let (sw, sh) = (pt(ROUNDUP_SLIDE.0), pt(ROUNDUP_SLIDE.1));
        let (w, hh) = root.size();
        root.place((sw - w) / 2.0, (sh - hh) / 2.0, w, hh, &mut out);
    }
    out.retain(|p| p.alpha > 0.002);
    out
}

fn intro(m: &Moment) -> Option<Node> {
    let name = m.listener.filter(|n| !n.is_empty());
    let hello = match name {
        Some(name) => trf("Strap in, {name}", &[("name", name)]),
        None => tr("Strap in").to_string(),
    };
    Some(v(
        vec![
            m.tube_mark(),
            m.reveal(m.display(&hello, pt(ROUNDUP_HERO), pt(ROUNDUP_WIDE), Align::Center, true, 1.0), ROUNDUP_TEASER_IN + ROUNDUP_STEP * 1.7, ROUNDUP_REVEAL * 1.5),
            m.rev(m.display(&crate::view_roundup::title(m.page), pt(ROUNDUP_LEAD_LINE), pt(ROUNDUP_MAX_W), Align::Center, true, 0.85), at(-0.5)),
        ],
        px(22.0),
        Align::Center,
    ))
}

fn minutes(m: &Moment) -> Option<Node> {
    let p = m.page;
    let mut lines = vec![
        m.rev(m.display_at(tr("You kept the music going"), pt(ROUNDUP_LEAD_LINE), Align::Center), at(-0.3)),
        m.opacity(m.display(&m.num(p.minutes, at(0.0), ROUNDUP_COUNT_LONG), pt(ROUNDUP_NUMBER), 0.0, Align::Center, false, 1.0), clamp01((m.s - at(0.0)) / 0.2)),
        m.rev(m.display_at(&trn("minute listened", "minutes listened", p.minutes as usize), pt(ROUNDUP_NUMBER_LABEL), Align::Center), at(4.0)),
    ];
    if p.songs > 1 && p.artists > 1 {
        let text = trf("{plays} plays of {songs} songs by {artists} artists.", &[("plays", &m.num(p.plays, at(4.7), ROUNDUP_COUNT)), ("songs", &fmt_int(i64::from(p.songs))), ("artists", &fmt_int(i64::from(p.artists)))]);
        lines.push(m.rev(pad(m.fact(&text, false, pt(ROUNDUP_FACT), pt(ROUNDUP_WIDE), Align::Center), px(26.0)), at(4.7)));
    }
    Some(Node::Z(vec![m.teaser(tr("Logging your flight time…")), v(lines, px(10.0), Align::Center)]))
}

fn top_artist(m: &Moment) -> Option<Node> {
    let p = m.page;
    let a = p.top_artists.first()?;
    let share = ((a.plays as f32 / p.plays.max(1) as f32) * 100.0).round() as u32;
    let stats = h(
        vec![
            m.stat(tr("Plays"), m.num(a.plays, at(3.0), ROUNDUP_COUNT)),
            m.stat(tr("Minutes"), m.num(a.minutes, at(3.3), ROUNDUP_COUNT)),
            m.stat(tr("Of All Your Plays"), trf("{percent}%", &[("percent", &m.num(share, at(3.6), ROUNDUP_COUNT))])),
        ],
        px(44.0),
        Align::Start,
    );
    let column = frame(
        v(
            vec![
                m.rev(m.display_at(tr("#1 artist"), pt(ROUNDUP_LEAD_LINE), Align::Start), at(1.0)),
                m.reveal(m.glow(m.display(&a.title, pt(ROUNDUP_NAME), pt(ROUNDUP_COLUMN), Align::Start, true, 1.0), at(2.0)), at(2.0), ROUNDUP_REVEAL * 1.3),
                m.rev(pad(stats, px(12.0)), at(3.0)),
            ],
            px(14.0),
            Align::Start,
        ),
        Some(pt(ROUNDUP_COLUMN)),
        None,
        Align::Start,
    );
    let side = pt(ROUNDUP_ART);
    Some(Node::Z(vec![m.teaser(tr("Scanning for your top artist…")), h(vec![m.arrive(art(a.art.clone(), (side, side), true, 0.0), at(0.0)), column], pt(ROUNDUP_GAP), Align::Center)]))
}

fn top_song(m: &Moment) -> Option<Node> {
    let x = m.page.top_songs.first()?;
    let column = frame(
        v(
            vec![
                m.rev(m.display_at(tr("#1 song"), pt(ROUNDUP_LEAD_LINE), Align::Start), at(1.0)),
                m.reveal(m.glow(m.display(&x.title, pt(ROUNDUP_NAME), pt(ROUNDUP_COLUMN), Align::Start, true, 1.0), at(2.0)), at(2.0), ROUNDUP_REVEAL * 1.3),
                m.rev(m.display(&x.sub, pt(ROUNDUP_LEAD_LINE), pt(ROUNDUP_COLUMN), Align::Start, true, 0.85), at(2.6)),
                m.rev(pad(m.fact(&trn("{count} play all year.", "{count} plays all year.", count(x.plays, m.s, at(3.5), ROUNDUP_COUNT, m.reduced) as usize), false, pt(ROUNDUP_FACT), pt(ROUNDUP_COLUMN), Align::Start), px(24.0)), at(3.5)),
            ],
            px(6.0),
            Align::Start,
        ),
        Some(pt(ROUNDUP_COLUMN)),
        None,
        Align::Start,
    );
    let side = pt(ROUNDUP_ART);
    Some(Node::Z(vec![m.teaser(tr("Tracing your song of the year…")), h(vec![m.arrive(art(x.art.clone(), (side, side), false, px(R_MD)), at(0.0)), column], pt(ROUNDUP_GAP), Align::Center)]))
}

fn top_album(m: &Moment) -> Option<Node> {
    let p = m.page;
    let a = p.top_albums.first()?;
    let fan_at = picture_landed() + ROUNDUP_STEP;
    let spread = if m.reduced { 1.0 } else { ease_out((m.s - fan_at) / ROUNDUP_ARRIVE) };
    let (side, fan) = (pt(ROUNDUP_ART), pt(ROUNDUP_FAN_ART));
    let mut stack = Vec::new();
    for (i, al) in p.top_albums.iter().skip(1).take(2).enumerate() {
        let dir = if i == 0 { -1.0 } else { 1.0 };
        let leaf = Node::Leaf { kind: Kind::Art { key: al.art.clone(), round: false, radius: px(R_MD), turn: 10.0 * dir, side: fan }, w: fan, h: fan };
        let moved = Node::Move { child: Box::new(leaf), dx: dir * fan * 0.4 * spread };
        stack.push(m.opacity(moved, 0.55 * clamp01((m.s - fan_at) / ROUNDUP_REVEAL_REDUCED)));
    }
    stack.push(m.arrive(art(a.art.clone(), (side, side), false, px(R_MD)), at(0.0)));
    let pictures = frame(Node::Z(stack), Some(side + fan * 0.5), Some(side), Align::Center);
    let text = trf("{artist} · {plays} plays", &[("artist", &a.sub), ("plays", &m.num(a.plays, at(3.0), ROUNDUP_COUNT))]);
    let column = frame(
        v(
            vec![
                m.rev(m.display_at(tr("The album you lived in"), pt(ROUNDUP_LEAD_LINE), Align::Start), at(1.0)),
                m.reveal(m.glow(m.display(&a.title, pt(ROUNDUP_HERO), pt(ROUNDUP_COLUMN), Align::Start, true, 1.0), at(2.0)), at(2.0), ROUNDUP_REVEAL * 1.3),
                m.rev(m.fact(&text, false, pt(ROUNDUP_FACT), pt(ROUNDUP_COLUMN), Align::Start), at(3.0)),
            ],
            px(10.0),
            Align::Start,
        ),
        Some(pt(ROUNDUP_COLUMN)),
        None,
        Align::Start,
    );
    Some(Node::Z(vec![m.teaser(tr("Locating the album you lived in…")), h(vec![pictures, column], pt(ROUNDUP_GAP), Align::Center)]))
}

fn ranked(m: &Moment, title: &str, rows: Vec<Ranked>) -> Option<Node> {
    let n = rows.len();
    let row_h = pt(ROUNDUP_ROW) + px(6.0);
    let open = if m.reduced { 1.0 } else { ease_out((m.s - opens(n)) / ROUNDUP_RANK_OPEN) };
    let mut list = Vec::new();
    for (i, x) in rows.into_iter().enumerate() {
        let from = rank_at(i, n);
        let number = m.opacity(frame(m.display(&fmt_int(i as i64 + 1), pt(ROUNDUP_RANK), 0.0, Align::Center, false, 1.0), Some(px(34.0)), None, Align::Center), clamp01((m.s - from - if m.reduced { 0.0 } else { ROUNDUP_STEP * 0.8 }) / ROUNDUP_REVEAL_REDUCED));
        let side = pt(ROUNDUP_ROW);
        let picture = m.arrive(art(x.key.clone(), (side, side), x.round, px(R_SM)), from);
        let mut names = vec![{
            let name = m.display(&x.title, if i == 0 { pt(ROUNDUP_RANK_LEAD) } else { pt(ROUNDUP_ROW_NAME) }, pt(ROUNDUP_LIST_NAME), Align::Start, true, 1.0);
            if i == 0 { m.glow(name, rank_landed(n)) } else { name }
        }];
        if let Some(sub) = &x.sub {
            names.push(m.fact_line(sub, true, pt(ROUNDUP_FACT) * 0.8, pt(ROUNDUP_LIST_NAME)));
        }
        let names = m.reveal(v(names, px(4.0), Align::Start), from + if m.reduced { 0.0 } else { ROUNDUP_STEP }, ROUNDUP_REVEAL * 0.8);
        let plays = m.reveal(m.fact(&trn("{count} play", "{count} plays", count(x.plays, m.s, from + ROUNDUP_STEP, ROUNDUP_COUNT * 0.7, m.reduced) as usize), true, pt(ROUNDUP_FACT) * 0.9, f32::MAX, Align::Start), from + ROUNDUP_STEP, ROUNDUP_REVEAL * 0.8);
        let row = h(vec![number, picture, names, Node::Spacer(px(10.0)), plays], px(22.0), Align::Center);
        list.push(frame(row, Some(pt(ROUNDUP_MAX_W)), Some(if i == 0 { row_h * open } else { row_h }), Align::Start));
    }
    Some(v(vec![m.rev(m.display(title, pt(ROUNDUP_HEAD), pt(ROUNDUP_MAX_W), Align::Center, true, 1.0), ROUNDUP_TEASER_IN), frame(v(list, px(14.0), Align::Start), Some(pt(ROUNDUP_MAX_W)), None, Align::Start)], px(26.0), Align::Center))
}

fn months(m: &Moment) -> Option<Node> {
    let tile = (pt(ROUNDUP_MONTH_ART.0), pt(ROUNDUP_MONTH_ART.1));
    let gap = 22.0;
    let mut rows = Vec::new();
    for (r, chunk) in m.page.months.chunks(4).enumerate() {
        let mut cells = Vec::new();
        for (c, (month, artist)) in chunk.iter().enumerate() {
            let t = ROUNDUP_MONTH_FIRST + (r * 4 + c) as f32 * ROUNDUP_MONTH_GAP;
            let words = v(vec![m.fact(fmt_month(*month), true, pt(TEXT_SM), tile.0, Align::Start), m.display(&artist.title, pt(ROUNDUP_SMALL_NAME), tile.0, Align::Start, true, 1.0)], px(6.0), Align::Start);
            cells.push(frame(v(vec![m.arrive(art(artist.art.clone(), tile, false, px(R_SM)), t), m.reveal(words, t + ROUNDUP_STEP, ROUNDUP_REVEAL * 0.7)], px(6.0), Align::Start), Some(tile.0), None, Align::Start));
        }
        let mut row = h(cells, gap, Align::Start);
        if chunk.len() < 4 {
            row = frame(h(vec![row, Node::Spacer(0.0)], 0.0, Align::Start), Some(4.0 * tile.0 + 3.0 * gap), None, Align::Start);
        }
        rows.push(row);
    }
    let grid = v(rows, 18.0, Align::Start);
    Some(frame(v(vec![m.rev(m.display_at(tr("Month by month"), pt(ROUNDUP_HEAD), Align::Start), ROUNDUP_TEASER_IN), grid], px(22.0), Align::Start), Some(4.0 * tile.0 + 3.0 * gap), None, Align::Start))
}

fn biggest_day(m: &Moment) -> Option<Node> {
    let (day, plays, minutes, song) = m.page.biggest_day.as_ref()?;
    let w = pt(ROUNDUP_MAX_W) + 160.0;
    let facts = trf("{plays} plays, {minutes} minutes of music.", &[("plays", &m.num(*plays, at(-0.5), ROUNDUP_COUNT)), ("minutes", &m.num(*minutes, at(-0.5), ROUNDUP_COUNT))]);
    let side = pt(ROUNDUP_DAY_ART);
    let names = v(
        vec![
            m.fact(tr("On repeat that day"), true, pt(TEXT_MD), pt(ROUNDUP_COLUMN), Align::Start),
            m.display(&song.title, pt(ROUNDUP_RANK), pt(ROUNDUP_COLUMN), Align::Start, true, 1.0),
            m.fact_line(&trnf("{artist} · {count} time", "{artist} · {count} times", song.plays as usize, &[("artist", &song.sub)]), true, pt(ROUNDUP_FACT) * 0.8, pt(ROUNDUP_COLUMN)),
        ],
        px(4.0),
        Align::Start,
    );
    let repeat = pad(h(vec![m.arrive(art(song.art.clone(), (side, side), false, px(R_SM)), at(1.2)), m.rev(names, at(2.2))], px(22.0), Align::Center), px(26.0));
    Some(frame(
        v(
            vec![
                m.rev(m.display_at(tr("Your biggest day"), pt(ROUNDUP_LEAD_LINE), Align::Start), ROUNDUP_TEASER_IN),
                m.reveal(m.glow(m.display(&fmt_day_month(*day), pt(ROUNDUP_NUMBER), pt(ROUNDUP_WIDE) * 0.9, Align::Start, true, 1.0), at(-1.8)), at(-1.8), ROUNDUP_REVEAL * 1.5),
                m.rev(m.fact(&facts, false, pt(ROUNDUP_FACT), w, Align::Start), at(-0.5)),
                repeat,
            ],
            px(10.0),
            Align::Start,
        ),
        Some(w),
        None,
        Align::Start,
    ))
}

fn genres(m: &Moment) -> Option<Node> {
    let p = m.page;
    let (top, share) = p.genres.first()?;
    let list: Vec<&(SharedString, f64)> = p.genres.iter().take(ROUNDUP_RUNNERS_UP + 1).collect();
    let n = list.len();
    let at_row = |i: usize| ROUNDUP_RANK_FIRST + (n - 1 - i) as f32 * ROUNDUP_RANK_GAP + if i == 0 { ROUNDUP_STEP } else { 0.0 };
    let percent = |s: f64| ((s * 100.0).round()) as u32;
    let headline = frame(
        v(
            vec![
                m.rev(m.display(tr("Your top\ngenres"), pt(ROUNDUP_GENRE_TITLE), 380.0, Align::Start, true, 1.0), ROUNDUP_TEASER_IN),
                m.rev(m.fact(&trf("{genre} made up {percent}% of your plays.", &[("genre", top), ("percent", &m.num(percent(*share), at_row(0) + ROUNDUP_STEP, ROUNDUP_COUNT))]), false, pt(ROUNDUP_FACT), 400.0, Align::Start), at_row(0) + ROUNDUP_STEP),
            ],
            px(16.0),
            Align::Start,
        ),
        Some(400.0),
        None,
        Align::Start,
    );
    let rule = || Node::Leaf { kind: Kind::Rule, w: 560.0, h: 1.0 };
    let mut rows = Vec::new();
    for (i, (name, s)) in list.iter().enumerate() {
        let rank = frame(m.fact(&fmt_int(i as i64 + 1), true, pt(ROUNDUP_LEAD), f32::MAX, Align::Start), Some(px(26.0)), None, Align::Start);
        let mut title = m.display(name, if i == 0 { pt(ROUNDUP_HEAD) } else { pt(ROUNDUP_RANK) }, pt(ROUNDUP_LIST_NAME), Align::Start, true, 1.0);
        if i == 0 {
            title = m.glow(title, at_row(0) + ROUNDUP_STEP / 2.0);
        }
        let end = if i == 0 {
            let t = if m.reduced { 0.0 } else { m.clock };
            let bars = std::array::from_fn(|k| (px(5.0) + px(9.0) * (t * (2.6 + k as f32 * 0.9) + k as f32).sin().abs()) / px(14.0));
            Node::Leaf { kind: Kind::Bars(bars), w: px(13.0) * ROUNDUP_GENRE_BARS, h: px(14.0) * ROUNDUP_GENRE_BARS }
        } else {
            m.fact(&trf("{percent}%", &[("percent", &m.num(percent(*s), at_row(i), ROUNDUP_COUNT * 0.7))]), true, pt(ROUNDUP_FACT), f32::MAX, Align::Start)
        };
        let room = px(if i == 0 { 22.0 } else { 16.0 });
        let line = Node::Pad { child: Box::new(frame(h(vec![rank, title, Node::Spacer(0.0), end], px(22.0), Align::Center), Some(560.0), None, Align::Start)), top: room, bottom: room };
        let row = v(vec![rule(), line], 0.0, Align::Start);
        rows.push(m.reveal(row, at_row(i), if i == 0 { ROUNDUP_REVEAL * 1.5 } else { ROUNDUP_REVEAL * 0.8 }));
    }
    rows.push(m.opacity(rule(), clamp01((m.s - ROUNDUP_TEASER_IN) / ROUNDUP_REVEAL_REDUCED)));
    Some(h(vec![headline, frame(v(rows, 0.0, Align::Start), Some(560.0), None, Align::Start)], 80.0, Align::Center))
}

fn new_artists(m: &Moment) -> Option<Node> {
    let p = m.page;
    let mut faces = Vec::new();
    for (i, a) in p.top_new_artists.iter().take(3).enumerate() {
        let t = at(1.5) + i as f32 * ROUNDUP_STEP * 0.75;
        let side = pt(ROUNDUP_FACE_ART);
        let words = v(vec![m.display(&a.title, pt(ROUNDUP_SMALL_NAME), side * 1.6, Align::Center, true, 1.0), m.fact(&trn("{count} play", "{count} plays", a.plays as usize), true, pt(TEXT_SM), side * 1.6, Align::Center)], px(8.0), Align::Center);
        faces.push(v(vec![m.arrive(art(a.art.clone(), (side, side), true, 0.0), t), m.reveal(words, t + ROUNDUP_STEP, ROUNDUP_REVEAL * 0.7)], px(8.0), Align::Center));
    }
    let mut lines = vec![
        m.rev(m.display_at(tr("New to you this year"), pt(ROUNDUP_LEAD_LINE), Align::Center), ROUNDUP_TEASER_IN),
        m.opacity(m.display(&m.num(p.new_artists, at(-1.4), ROUNDUP_COUNT_LONG * 0.75), pt(ROUNDUP_NUMBER), 0.0, Align::Center, false, 1.0), clamp01((m.s - at(-1.4)) / 0.2)),
        m.rev(m.display_at(&trn("artist you played for the first time", "artists you played for the first time", p.new_artists as usize), pt(ROUNDUP_LEAD_LINE), Align::Center), at(0.5)),
    ];
    if !faces.is_empty() {
        lines.push(pad(h(faces, 60.0, Align::Start), px(24.0)));
    }
    Some(v(lines, px(10.0), Align::Center))
}

fn bookends(m: &Moment) -> Option<Node> {
    let p = m.page;
    let play = |heading: &str, song: &crate::model::RoundupItem, when: i64, from: f32| {
        let side = pt(ROUNDUP_PLAY_ART);
        let names = v(
            vec![
                m.display(&song.title, pt(ROUNDUP_HEAD), 720.0, Align::Start, true, 1.0),
                m.fact_line(&song.sub, false, pt(ROUNDUP_FACT), 720.0),
                m.fact(&crate::i18n::fmt_date_time(when), true, pt(TEXT_MD), 720.0, Align::Start),
            ],
            px(6.0),
            Align::Start,
        );
        v(
            vec![
                m.rev(m.display_at(heading, pt(ROUNDUP_LEAD_LINE), Align::Start), from),
                h(vec![m.arrive(art(song.art.clone(), (side, side), false, px(R_SM)), from + ROUNDUP_STEP * 0.7), m.rev(names, from + ROUNDUP_STEP * 1.8)], px(28.0), Align::Center),
            ],
            px(12.0),
            Align::Start,
        )
    };
    let mut parts = Vec::new();
    if let Some((s, when)) = &p.first {
        parts.push(play(tr("You started the year with"), s, *when, ROUNDUP_TEASER_IN));
    }
    if let Some((s, when)) = &p.last {
        parts.push(play(if p.complete { tr("And ended it with") } else { tr("And most recently") }, s, *when, at(0.0)));
    }
    Some(frame(v(parts, px(40.0), Align::Start), Some(pt(ROUNDUP_MAX_W) + 200.0), None, Align::Start))
}

fn streak(m: &Moment) -> Option<Node> {
    let p = m.page;
    let (days, from, to, plays) = p.streak;
    let start = at(-1.3);
    let w = pt(ROUNDUP_MAX_W) + 160.0;
    Some(frame(
        v(
            vec![
                m.rev(m.display_at(tr("Your longest streak"), pt(ROUNDUP_LEAD_LINE), Align::Start), ROUNDUP_TEASER_IN),
                m.opacity(m.glow(m.display(&trn("{count} day", "{count} days", count(days, m.s, start, ROUNDUP_COUNT_LONG * 0.8, m.reduced) as usize), pt(ROUNDUP_NUMBER), 0.0, Align::Start, false, 1.0), at(0.7)), clamp01((m.s - start) / 0.2)),
                m.rev(m.fact(&trf("You listened every day from {from} to {to}.", &[("from", &fmt_day_month(from)), ("to", &fmt_day_month(to))]), false, pt(ROUNDUP_FACT), w, Align::Start), at(1.5)),
                m.rev(m.fact(&trn("{count} play along the way.", "{count} plays along the way.", count(plays, m.s, at(2.0), ROUNDUP_COUNT, m.reduced) as usize), false, pt(ROUNDUP_FACT), w, Align::Start), at(2.0)),
                m.rev(pad(m.fact(&trn("In all, you played music on {count} day this year.", "In all, you played music on {count} days this year.", p.active_days as usize), false, pt(ROUNDUP_FACT), w, Align::Start), px(10.0)), at(3.5)),
            ],
            px(10.0),
            Align::Start,
        ),
        Some(w),
        None,
        Align::Start,
    ))
}

fn laps(m: &Moment) -> Option<Node> {
    let p = m.page;
    let orbit = fmt_dec(f64::from(ROUNDUP_ISS_ORBIT), 1);
    let side = pt(ROUNDUP_LAPS_ART);
    Some(v(
        vec![
            Node::Leaf {
                kind: Kind::Laps {
                    globe: clamp01((m.s - ROUNDUP_TEASER_IN) / ROUNDUP_REVEAL),
                    station: if m.reduced { clamp01((m.s - ROUNDUP_TEASER_IN - ROUNDUP_STEP) / ROUNDUP_REVEAL_REDUCED) } else { ease_out((m.s - ROUNDUP_TEASER_IN - ROUNDUP_STEP) / ROUNDUP_ARRIVE) },
                },
                w: side,
                h: side * 0.7,
            },
            m.rev(m.display(tr("While you listened, the ISS circled Earth"), pt(ROUNDUP_LEAD_LINE), pt(ROUNDUP_WIDE), Align::Center, true, 1.0), at(-0.8)),
            m.opacity(m.display(&trn("{count} time", "{count} times", count(p.laps, m.s, at(0.0), ROUNDUP_COUNT_LONG * 0.8, m.reduced) as usize), pt(ROUNDUP_NUMBER), 0.0, Align::Center, false, 1.0), clamp01((m.s - at(0.0)) / 0.2)),
            m.rev(m.fact(&trf("{minutes} minutes, about {orbit} minutes a lap.", &[("minutes", &fmt_int(i64::from(p.minutes))), ("orbit", &orbit)]), false, pt(ROUNDUP_FACT), pt(ROUNDUP_WIDE), Align::Center), at(3.5)),
        ],
        px(12.0),
        Align::Center,
    ))
}

fn landed(m: &Moment) -> Option<Node> {
    let p = m.page;
    let recap = trf("{minutes} minutes, {plays} plays, {artists} artists.", &[("minutes", &fmt_int(i64::from(p.minutes))), ("plays", &fmt_int(i64::from(p.plays))), ("artists", &fmt_int(i64::from(p.artists)))]);
    Some(v(
        vec![
            m.tube_mark(),
            m.reveal(m.display(tr("See you next orbit"), pt(ROUNDUP_HERO), pt(ROUNDUP_WIDE), Align::Center, true, 1.0), ROUNDUP_TEASER_IN + ROUNDUP_STEP * 1.4, ROUNDUP_REVEAL * 1.5),
            m.rev(m.fact(&recap, false, pt(ROUNDUP_FACT), pt(ROUNDUP_WIDE), Align::Center), at(-0.5)),
        ],
        px(22.0),
        Align::Center,
    ))
}

pub fn mark_point(t: f32, side: f32, stroke: f32) -> (f32, f32) {
    const RADIUS: f32 = 38.0;
    let ink = 2.0 * RADIUS + stroke;
    let k = side / ink;
    let origin = 50.0 - ink / 2.0;
    let (x, y) = (50.0 + RADIUS * (3.0 * t + std::f32::consts::FRAC_PI_4).sin(), 50.0 + RADIUS * (4.0 * t).sin());
    ((x - origin) * k, (y - origin) * k)
}

pub const MARK_STROKE: f32 = 4.4;

pub fn title(slide: Slide, page: &RoundupPage) -> String {
    match slide {
        Slide::Card(card) => crate::view_roundup::card_title(card, page),
        Slide::Landed => tr("See you next orbit").to_string(),
    }
}

pub fn songs(page: &RoundupPage, slides: &[Slide]) -> Vec<Option<crate::model::RoundupItem>> {
    let own = |slide: &Slide| -> Option<crate::model::RoundupItem> {
        match slide {
            Slide::Card(RoundupCard::TopSong | RoundupCard::TopSongs) => page.top_songs.first().cloned(),
            Slide::Card(RoundupCard::TopArtist | RoundupCard::TopArtists) => page.top_artist_song.clone(),
            Slide::Card(RoundupCard::TopAlbum | RoundupCard::TopAlbums) => page.top_album_song.clone(),
            Slide::Card(RoundupCard::BiggestDay) => page.biggest_day.as_ref().map(|d| d.3.clone()),
            Slide::Card(RoundupCard::Genres) => page.top_genre_song.clone(),
            Slide::Card(RoundupCard::NewArtists) => page.top_new_artist_song.clone(),
            Slide::Card(RoundupCard::Bookends) => page.first.as_ref().map(|f| f.0.clone()),
            _ => None,
        }
    };
    let mut out: Vec<Option<crate::model::RoundupItem>> = slides.iter().map(own).collect();
    let used: Vec<SharedString> = out.iter().flatten().map(|s| s.id.clone()).collect();
    let pool = page.top_songs.iter().cloned().chain([page.last.as_ref().map(|l| l.0.clone()), page.top_artist_song.clone(), page.top_album_song.clone(), page.top_genre_song.clone()].into_iter().flatten());
    let mut seen: Vec<SharedString> = Vec::new();
    let fresh: Vec<crate::model::RoundupItem> = pool
        .filter(|s| {
            let new = !used.contains(&s.id) && !seen.contains(&s.id);
            if new {
                seen.push(s.id.clone());
            }
            new
        })
        .collect();
    let fill = if fresh.is_empty() { page.top_songs.clone() } else { fresh };
    if fill.is_empty() {
        return out;
    }
    let mut next = 0;
    for slot in out.iter_mut().filter(|s| s.is_none()) {
        *slot = Some(fill[next % fill.len()].clone());
        next += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_slide_lays_out_inside_the_slide() {
        let page = crate::roundup_export::tests::busy_page();
        for slide in slides(&page) {
            for s in [0.0, 3.0, ROUNDUP_BUILD_END] {
                let pieces = layout(slide, &Moment { page: &page, s, reduced: false, clock: 0.0, listener: Some("Somebody") });
                if s == ROUNDUP_BUILD_END && slide != Slide::Card(RoundupCard::Summary) {
                    assert!(!pieces.is_empty(), "{slide:?}");
                }
                for p in &pieces {
                    assert!(p.x > -40.0 && p.x + p.w < pt(ROUNDUP_SLIDE.0) + 40.0, "{slide:?} {p:?}");
                    assert!(p.y > -40.0 && p.y + p.h < pt(ROUNDUP_SLIDE.1) + 40.0, "{slide:?} {p:?}");
                }
            }
        }
    }

    #[test]
    fn songs_give_every_slide_its_own_song_while_they_last() {
        let page = crate::roundup_export::tests::busy_page();
        let list = slides(&page);
        let songs = songs(&page, &list);
        assert_eq!(songs.len(), list.len());
        assert!(songs.iter().all(Option::is_some));
    }

    #[test]
    fn inks_read_on_their_field() {
        for hue in ROUNDUP_HUES {
            let field = ring(hue);
            let inks = Inks::new(hue, &field);
            assert!(contrast(inks.display, Srgb::hex(ROUNDUP_FIELD_BASE)) >= ROUNDUP_INK_CONTRAST);
            assert!(contrast(inks.body, Srgb::hex(ROUNDUP_FIELD_BASE)) >= ROUNDUP_BODY_INK.2 - 0.01);
        }
    }
}
