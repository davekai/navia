
use std::collections::HashMap;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{AnyElement, Corners, Pixels, RenderImage, Rgba, div};

use crate::animation::{self, Curve};
use crate::color::Srgb;
use crate::shell::Shell;
use crate::theme::motion;
use crate::theme::size::{DUET_LIGHT, DUET_LIGHT_DOCK_SHARE, DUET_LIGHT_FAR, DUET_LIGHT_PLAIN, DUET_LIGHT_REACH, DUET_LIGHT_SPOT};

const SPOT_IMAGE_W: u32 = 128;
const SPOT_IMAGES_KEPT: usize = 8;

#[derive(Clone, Default, PartialEq)]
struct Light {
    stops: Vec<Rgba>,
    spots: Vec<Rgba>,
}

impl Light {
    fn cleared(&self) -> Light {
        Light { stops: self.stops.iter().copied().map(clear).collect(), spots: self.spots.iter().copied().map(clear).collect() }
    }

    fn mixed(&self, to: &Light, t: f32) -> Light {
        let each = |a: &[Rgba], b: &[Rgba]| a.iter().zip(b).map(|(&a, &b)| mix(a, b, t)).collect();
        Light { stops: each(&self.stops, &to.stops), spots: each(&self.spots, &to.spots) }
    }
}

#[derive(Default)]
pub struct DuetLight {
    voices: [Option<(Vec<u32>, u32)>; 2],
    from: [Light; 2],
    to: [Light; 2],
    spots: HashMap<([u8; 3], u32, u32, u16), Arc<RenderImage>>,
}

const KEYS: [&str; 2] = ["duet-light-full", "duet-light-dock"];

impl DuetLight {
    pub fn show(&mut self, dock: bool, singing: Option<(Vec<u32>, u32)>) {
        let slot = &mut self.voices[usize::from(dock)];
        match singing {
            None => *slot = None,
            Some((now, singers)) if now.is_empty() => {
                let kept = slot.take().map_or_else(|| vec![0], |(v, _)| v);
                *slot = Some((kept, singers));
            }
            Some(now) => *slot = Some(now),
        }
    }

    pub fn release(&mut self) -> Vec<Arc<RenderImage>> {
        self.spots.drain().map(|(_, image)| image).collect()
    }

    fn spot(&mut self, c: Rgba, x: f32, w: u32, h: u32) -> Arc<RenderImage> {
        let rgb = [c.r, c.g, c.b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let at = (x.clamp(0.0, 1.0) * 1000.0).round() as u16;
        self.spots
            .entry((rgb, w, h, at))
            .or_insert_with(|| {
                let (cx, cy, reach) = (f32::from(at) / 1000.0 * w as f32, DUET_LIGHT_SPOT.1 * h as f32, DUET_LIGHT_REACH * w as f32);
                let image = image::RgbaImage::from_fn(w, h, |x, y| {
                    let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                    image::Rgba([rgb[0], rgb[1], rgb[2], ((1.0 - d / reach).max(0.0) * 255.0).round() as u8])
                });
                crate::art::into_render_image(image)
            })
            .clone()
    }
}

fn clear(c: Rgba) -> Rgba {
    Rgba { a: 0.0, ..c }
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let (a, b) = (if a.a == 0.0 { Rgba { a: 0.0, ..b } } else { a }, if b.a == 0.0 { Rgba { a: 0.0, ..a } } else { b });
    Rgba { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
}

fn rgba(c: Srgb, a: f32) -> Rgba {
    Rgba { r: c.r, g: c.g, b: c.b, a }
}

fn lit(hues: &[f32], voices: &[u32], singers: u32) -> Light {
    use crate::color::{duet_ink, duet_side};
    let side = |v: u32| duet_side(v, singers);
    let stops = (0..singers)
        .map(|v| {
            if voices.contains(&v) {
                return rgba(duet_ink(hues, v, singers), 1.0);
            }
            let near = voices.iter().copied().min_by(|&a, &b| (side(a) - side(v)).abs().total_cmp(&(side(b) - side(v)).abs())).unwrap_or(v);
            rgba(duet_ink(hues, near, singers), DUET_LIGHT_FAR)
        })
        .collect();
    let spots = (0..singers).map(|v| rgba(duet_ink(hues, v, singers), if voices.contains(&v) { 1.0 } else { 0.0 })).collect();
    Light { stops, spots }
}

fn spot_x(side: f32) -> f32 {
    1.0 - DUET_LIGHT_SPOT.0 + (2.0 * DUET_LIGHT_SPOT.0 - 1.0) * side
}

impl Shell {
    pub fn duet_hues(&self) -> Option<Arc<[f32]>> {
        let palette = self.current_song().and_then(|s| self.palettes.get(&s.album_id)).filter(|p| !p.is_empty())?;
        Some(palette.iter().map(|c| crate::color::to_oklch(*c).h).collect())
    }

    pub fn render_duet_wash(&mut self, dock: bool, size: gpui::Size<Pixels>, corners: Corners<Pixels>) -> Option<AnyElement> {
        let p = usize::from(dock);
        let showing = self.shown_view() == crate::persist::DockView::Lyrics && (!dock || !self.expanded);
        let voices = self.duet_light.voices[p].clone().filter(|_| showing);
        let hues = self.duet_hues();
        let singers = voices.as_ref().map_or(0, |(_, n)| *n as usize);
        if self.duet_light.spots.len() > SPOT_IMAGES_KEPT.max(2 * singers) {
            let old = self.duet_light.release();
            self.lyrics_view.garbage.extend(old);
        }
        let light = &mut self.duet_light;
        let target = match (voices, hues.as_deref()) {
            (Some((v, n)), Some(hues)) if !v.is_empty() && n > 0 => lit(hues, &v, n),
            _ => light.to[p].cleared(),
        };
        if target != light.to[p] {
            let t = animation::current(KEYS[p]).map_or(1.0, |m| m.value);
            let same = light.from[p].stops.len() == light.to[p].stops.len() && light.to[p].stops.len() == target.stops.len();
            light.from[p] = if same { light.from[p].mixed(&light.to[p], t) } else { target.cleared() };
            light.to[p] = target;
            animation::restart(KEYS[p], 0.0, 1.0, Curve::ease(motion::DUET_LIGHT_MOVE, motion::EASE_IN_OUT));
        }
        let t = animation::current(KEYS[p]).map_or(1.0, |m| m.value);
        let (from, to) = (light.from[p].clone(), light.to[p].clone());
        let now = from.mixed(&to, t);
        if now.stops.iter().chain(&now.spots).all(|c| c.a <= 0.0) {
            return None;
        }
        let strength = if dock { DUET_LIGHT * DUET_LIGHT_DOCK_SHARE } else { DUET_LIGHT };
        let wash = strength * 2.0 * DUET_LIGHT_PLAIN;
        let (w, h) = (f32::from(size.width).max(1.0), f32::from(size.height).max(1.0));
        let image_h = ((SPOT_IMAGE_W as f32 * h / w).round() as u32).max(1);
        let n = now.stops.len();
        // gpui gradients have two stops, so each pair of neighboring singers gets its own equal share of the width.
        let pairs = n.saturating_sub(1).max(1);
        let segments = (0..pairs).map(|i| {
            let (a, b) = (now.stops[i], now.stops[(i + 1).min(n - 1)]);
            let (first, last) = (i == 0, i + 1 == pairs);
            div()
                .flex_1()
                .h_full()
                .when(first, |d| d.rounded_tl(corners.top_left).rounded_bl(corners.bottom_left))
                .when(last, |d| d.rounded_tr(corners.top_right).rounded_br(corners.bottom_right))
                .bg(gpui::linear_gradient(90.0, gpui::linear_color_stop(Rgba { a: a.a * wash, ..a }, 0.0), gpui::linear_color_stop(Rgba { a: b.a * wash, ..b }, 1.0)))
        });
        let mut spots = Vec::new();
        for (i, (&old, &new)) in from.spots.iter().zip(&to.spots).enumerate() {
            let x = spot_x(crate::color::duet_side(i as u32, n as u32));
            let parts = if old.a == 0.0 || new.a == 0.0 || [old.r, old.g, old.b] == [new.r, new.g, new.b] { vec![now.spots[i]] } else { vec![Rgba { a: old.a * (1.0 - t), ..old }, Rgba { a: new.a * t, ..new }] };
            for c in parts.into_iter().filter(|c| c.a > 0.0) {
                let image = light.spot(c, x, SPOT_IMAGE_W, image_h);
                spots.push(crate::chrome::round_corners(gpui::img(gpui::ImageSource::Render(image)).object_fit(gpui::ObjectFit::Fill).absolute().inset_0().size_full().opacity(c.a * strength), corners));
            }
        }
        Some(
            crate::chrome::round_corners(div().absolute().inset_0(), corners)
                .child(animation::ticker([KEYS[p]]))
                .child(div().absolute().inset_0().flex().children(segments))
                .children(spots)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_singer_takes_the_nearest_singing_color() {
        let hues = [20.0, 140.0, 260.0];
        let light = lit(&hues, &[0, 2], 4);
        assert_eq!(light.stops.len(), 4, "a stop per singer, whoever sings");
        let ink = |v| rgba(crate::color::duet_ink(&hues, v, 4), DUET_LIGHT_FAR);
        assert_eq!(light.stops[1], ink(0));
        assert_eq!(light.stops[3], ink(2));
    }
}
