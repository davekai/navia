
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Context, RenderImage, Task, Window, div};
use image::{Rgba, RgbaImage};

use crate::color::Srgb;
use crate::theme::motion;
use crate::theme::size::{
    BAR_GLOW_DRIFT_PERIOD, BAR_GLOW_DRIFT_PHASE, BAR_GLOW_DRIFT_RATE, BAR_GLOW_DRIFT_REACH, BAR_GLOW_DRIFT_STEPS, BAR_GLOW_FALLOFF, BAR_GLOW_MASK_STEP, BAR_GLOW_SPREAD,
    BAR_GLOW_SPREAD_START, BAR_GLOW_STRENGTH,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub width: f32,
    pub height: f32,
    pub side: f32,
}

pub fn pixels(shape: Shape) -> (u32, u32) {
    ((shape.width / BAR_GLOW_MASK_STEP).ceil().max(1.0) as u32, (shape.height / BAR_GLOW_MASK_STEP).ceil().max(1.0) as u32 + 1)
}

pub fn strength(x: f32, y: f32, shape: Shape) -> f32 {
    let half = shape.width / 2.0;
    let side = shape.side.min(half).max(1.0);
    let u = ((x - half).abs() - (half - side)).max(0.0) / side;
    let v = y / shape.height.max(1.0);
    (1.0 - (u * u + v * v).sqrt()).max(0.0).powf(BAR_GLOW_FALLOFF)
}

pub fn stops(count: usize, time: Option<f32>) -> Vec<f32> {
    let at = |i: usize, time: Option<f32>| {
        let rest = BAR_GLOW_SPREAD_START + BAR_GLOW_SPREAD * i as f32 / (count.max(2) - 1) as f32;
        let swing = time.map_or(0.0, |t| BAR_GLOW_DRIFT_REACH * (t * std::f32::consts::TAU / BAR_GLOW_DRIFT_PERIOD + i as f32 * BAR_GLOW_DRIFT_PHASE).sin());
        (rest + swing).clamp(0.0, 1.0)
    };
    let step = BAR_GLOW_DRIFT_PERIOD / BAR_GLOW_DRIFT_STEPS as f32;
    (0..count)
        .map(|i| match time {
            Some(t) => {
                let k = (t / step).floor();
                let f = t / step - k;
                at(i, Some(k * step)) * (1.0 - f) + at(i, Some((k + 1.0) * step)) * f
            }
            None => at(i, None),
        })
        .collect()
}

pub fn color_at(colors: &[Srgb], stops: &[f32], u: f32) -> Srgb {
    let Some(&first) = colors.first() else { return Srgb { r: 0.0, g: 0.0, b: 0.0 } };
    if colors.len() == 1 || u <= stops[0] {
        return first;
    }
    for i in 1..colors.len() {
        if u <= stops[i] {
            let span = (stops[i] - stops[i - 1]).max(1e-6);
            return colors[i].mix(colors[i - 1], (u - stops[i - 1]) / span);
        }
    }
    colors[colors.len() - 1]
}

fn clock() -> f32 {
    static START: OnceLock<Instant> = OnceLock::new();
    (START.get_or_init(Instant::now).elapsed().as_secs_f64() % f64::from(BAR_GLOW_DRIFT_PERIOD)) as f32
}

pub struct BarGlow {
    colors: Vec<Srgb>,
    from: Option<(Vec<Srgb>, Instant)>,
    shape: Option<Shape>,
    dome: Vec<f32>,
    peaks: Vec<f32>,
    image: Option<Arc<RenderImage>>,
    drawn_across: Vec<Srgb>,
    spent: Vec<Arc<RenderImage>>,
    drawn: bool,
    timer: Option<Task<()>>,
}

impl BarGlow {
    pub fn new() -> Self {
        Self { colors: Vec::new(), from: None, shape: None, dome: Vec::new(), peaks: Vec::new(), image: None, drawn_across: Vec::new(), spent: Vec::new(), drawn: false, timer: None }
    }

    pub fn set(&mut self, colors: Option<Vec<Srgb>>, shape: Shape, cx: &mut Context<Self>) {
        let mut changed = false;
        if let Some(colors) = colors.filter(|c| !c.is_empty() && *c != self.colors) {
            self.from = (!self.colors.is_empty() && !motion::reduced()).then(|| (std::mem::take(&mut self.colors), Instant::now()));
            self.colors = colors;
            changed = true;
        }
        if self.shape != Some(shape) {
            self.shape = Some(shape);
            let (w, h) = pixels(shape);
            self.dome = (0..h)
                .flat_map(|row| {
                    let y = ((h - 1 - row.min(h - 2)) as f32 - 0.5) / (h - 1) as f32 * shape.height;
                    (0..w).map(move |col| strength((col as f32 + 0.5) / w as f32 * shape.width, y, shape))
                })
                .collect();
            self.peaks = self.dome[(h as usize - 1) * w as usize..].iter().map(|a| a * BAR_GLOW_STRENGTH).collect();
            self.drawn_across.clear();
            changed = true;
        }
        if changed || (self.timer.is_none() && self.moving()) {
            cx.notify();
        }
    }

    pub fn release(&mut self) -> Vec<Arc<RenderImage>> {
        self.drawn_across.clear();
        self.spent.drain(..).chain(self.image.take()).collect()
    }

    fn moving(&self) -> bool {
        self.colors.len() > 1 && !motion::reduced()
    }

    fn fade(&self) -> Option<f32> {
        let (_, at) = self.from.as_ref()?;
        Some(motion::cubic_bezier(motion::EASE_OUT, motion::progress(at.elapsed().as_secs_f32(), motion::TINT_FADE))).filter(|p| *p < 1.0)
    }

    fn across(&self) -> Vec<Srgb> {
        let Some(shape) = self.shape else { return Vec::new() };
        let (w, _) = pixels(shape);
        let time = self.moving().then(clock);
        let now = stops(self.colors.len(), time);
        let old = self.from.as_ref().zip(self.fade()).map(|((old, _), p)| (old, stops(old.len(), time), p));
        (0..w)
            .map(|col| {
                let u = (col as f32 + 0.5) / w as f32;
                let c = color_at(&self.colors, &now, u);
                old.as_ref().map_or(c, |(old, old_stops, p)| c.mix(color_at(old, old_stops, u), *p))
            })
            .collect()
    }

    fn shows_change(&self, across: &[Srgb]) -> bool {
        across.len() != self.drawn_across.len()
            || across.iter().zip(&self.drawn_across).zip(&self.peaks).any(|((a, b), peak)| {
                let d = (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs());
                d * peak * 255.0 >= 0.5
            })
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs_f32(1.0 / BAR_GLOW_DRIFT_RATE)).await;
            let _ = this.update(cx, |this, cx| this.tick(cx));
        }));
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        if !std::mem::replace(&mut self.drawn, false) {
            return;
        }
        if self.fade().is_some() || self.from.is_some() || self.shows_change(&self.across()) {
            cx.notify();
        } else if self.moving() {
            self.drawn = true;
            self.schedule(cx);
        }
    }

    fn draw(&self, across: &[Srgb]) -> Option<Arc<RenderImage>> {
        let (w, h) = pixels(self.shape?);
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut out = RgbaImage::new(w, h);
        for (i, px) in out.pixels_mut().enumerate() {
            let c = across[i % w as usize];
            *px = Rgba([byte(c.r), byte(c.g), byte(c.b), byte(self.dome[i] * BAR_GLOW_STRENGTH)]);
        }
        Some(crate::art::into_render_image(out))
    }
}

impl Render for BarGlow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.spent.drain(..) {
            let _ = window.drop_image(image);
        }
        if self.fade().is_none() {
            self.from = None;
        }
        let across = self.across();
        if self.image.is_none() || self.shows_change(&across) {
            if let Some(image) = self.draw(&across) {
                self.spent.extend(self.image.replace(image));
                self.drawn_across = across;
            }
        }
        if crate::animation::window_shows(window) && (self.moving() || self.from.is_some()) && self.timer.is_none() {
            self.schedule(cx);
        }
        self.drawn = true;
        match (&self.image, self.shape) {
            (Some(image), Some(shape)) => {
                let (_, h) = pixels(shape);
                let foot = gpui::px(shape.height / (h - 1) as f32);
                crate::ui::image(image.clone()).absolute().left(gpui::px(0.0)).bottom(-foot).w_full().h(gpui::px(shape.height) + foot).into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}
