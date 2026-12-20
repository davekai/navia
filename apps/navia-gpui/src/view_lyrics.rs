//! The lyrics panel, used by the dock and the expanded player. Lines are pre-rendered and blurred and dimmed by
//! distance from the current line.

use crate::i18n::tr;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, App, Bounds, Context, ElementId, Entity, Pixels, Point, RenderImage, ScrollPlace, SharedString, Window, div, point, px, relative};

use crate::lyrics::{BLUR_LEVELS, LineSprite, LyricJob, LyricJobLine, LyricKey, LyricLayout, last_word, letter_boxes, row_fills, wave_letters};
use crate::shell::{Layout, Shell};
use crate::theme::motion;
use crate::theme::size::*;
use crate::ui::icon;

/// in CSS pixels.
fn lyric_gap(large: bool) -> f32 {
    if large { 44.0 } else { 20.0 }
}

/// in CSS pixels: where the first line starts and where a synced current line scrolls to.
fn lyric_lead(large: bool, font: f32, peek: bool) -> f32 {
    lyric_gap(large) + if peek { font * LYRIC_PEEK } else { 0.0 }
}

/// Rasterizing is expensive, so a resize waits for the size to settle.
const REWRAP_DEBOUNCE: Duration = Duration::from_millis(140);

/// The sprites for one layout of one song, plus the animation state that goes with it.
pub struct LyricSet {
    pub key: LyricKey,
    pub layout: LyricLayout,
    pub sprites: Vec<Option<LineSprite>>,
    /// in device pixels, from the top of the first line.
    pub tops: Vec<f32>,
    pub total: f32,
}

/// the synced lyrics draw their own scrolling, so this lets GPUI's wheel and trackpad motion move them.
struct LyricScroll {
    shell: Entity<Shell>,
    scale: f32,
}

impl ScrollPlace for LyricScroll {
    fn id(&self) -> ElementId {
        ElementId::View(self.shell.entity_id())
    }

    fn position(&self, cx: &App) -> Option<Point<Pixels>> {
        let shell = self.shell.read(cx);
        shell.lyrics_user_scrolled.then(|| point(px(0.0), px(shell.lyrics_view.scroll / self.scale)))
    }

    fn reach(&self, cx: &App) -> Range<Point<Pixels>> {
        Point::default()..point(px(0.0), px(self.shell.read(cx).lyrics_max_scroll / self.scale))
    }

    fn scroll_to(&self, position: Point<Pixels>, _: &mut Window, cx: &mut App) {
        self.shell.update(cx, |shell, cx| {
            shell.lyrics_view.scroll = f32::from(position.y) * self.scale;
            cx.notify();
        });
    }
}

#[derive(Default)]
pub struct LyricsState {
    pub large: bool,
    pub set: Option<LyricSet>,
    /// Images taken off screen, to free from the GPU atlas on the next frame.
    pub garbage: Vec<Arc<RenderImage>>,
    wanted: Option<LyricKey>,
    requested: Option<LyricKey>,
    generation: u64,
    dims: Vec<RowDim>,
    pub scroll: f32,
    scroll_set: bool,
    moving: Option<LyricMove>,
    rooms: Vec<f32>,
    frame: f32,
    /// the line whose risen words drop back together, and since when (`motion::lyric_fall`).
    fall: Option<(usize, Instant)>,
    /// a gap marker grows in over `LYRIC_MOVE` from then.
    became: Option<Instant>,
    co_lit: Vec<usize>,
    /// last frame's panel height and sprite scale, so a resize lands at once instead of moving.
    geometry: (f32, f32),
    active: Option<usize>,
    last_frame: Option<Instant>,
    /// The hovered line, drawn sharp.
    pub hovered: Option<usize>,
    pub bounds: Rc<RefCell<Bounds<Pixels>>>,
    clock: LyricClock,
    duet: Option<(SharedString, u32, Option<u32>)>,
    duet_glow: Option<DuetGlow>,
}

pub struct DuetGlow {
    line: usize,
    backing: bool,
    rgb: [u8; 3],
    word: Option<Arc<RenderImage>>,
    letters: Option<[Arc<RenderImage>; 2]>,
}

fn duet_glow<'a>(cache: &'a mut Option<DuetGlow>, garbage: &mut Vec<Arc<RenderImage>>, line: usize, backing: bool, ink: crate::color::Srgb, sprite: &LineSprite) -> &'a DuetGlow {
    let rgb = [ink.r, ink.g, ink.b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    if !cache.as_ref().is_some_and(|g| g.line == line && g.backing == backing && g.rgb == rgb) {
        if let Some(old) = cache.take() {
            garbage.extend(old.word.into_iter().chain(old.letters.into_iter().flatten()));
        }
        *cache = Some(DuetGlow {
            line,
            backing,
            rgb,
            word: sprite.glow.as_ref().map(|g| crate::lyrics::tinted(&g.halo, rgb)),
            letters: sprite.letters.as_ref().map(|l| l.halos.each_ref().map(|h| crate::lyrics::tinted(h, rgb))),
        });
    }
    cache.as_ref().expect("just set")
}

struct LyricMove {
    at: Instant,
    from: Vec<f32>,
    to: f32,
    active: usize,
    plain: bool,
}

impl LyricMove {
    /// `t` seconds into the move, and whether it's still moving.
    fn line(&self, i: usize, now: Instant) -> (f32, bool) {
        let stagger = if self.plain { 0.0 } else { i.saturating_sub(self.active).min(motion::LYRIC_STAGGER_LINES) as f32 * motion::LYRIC_STAGGER };
        let delay = stagger.max(motion::LYRIC_MOVE_DELAY_MIN);
        let t = now.saturating_duration_since(self.at).as_secs_f32() / crate::testing::slow_motion() - delay;
        let from = self.from.get(i).copied().unwrap_or(self.to);
        if t <= 0.0 {
            return (from, true);
        }
        if motion::reduced() || t >= motion::LYRIC_MOVE_SETTLE || from == self.to {
            return (self.to, false);
        }
        let (offset, _) = crate::animation::spring_at(from - self.to, 0.0, t, motion::LYRIC_MOVE, if self.plain { 0.0 } else { motion::LYRIC_BOUNCE });
        (self.to + offset, true)
    }
}

#[derive(Clone, Default)]
struct RowDim {
    target: Option<(f32, f32, bool)>,
    eases: Vec<(Instant, f32, f32, f32)>,
}

impl RowDim {
    fn aim(&mut self, opacity: f32, blur: f32, hovering: bool, animate: bool, from: Instant) {
        match self.target {
            Some((o, b, h)) if animate && !motion::reduced() => {
                if o != opacity || b != blur {
                    let secs = if h != hovering { motion::FAST } else { motion::MED } * crate::testing::slow_motion();
                    self.eases.push((from, o - opacity, b - blur, secs));
                }
            }
            _ => self.eases.clear(),
        }
        self.target = Some((opacity, blur, hovering));
    }

    fn at(&mut self, now: Instant) -> (f32, f32, bool) {
        let (mut opacity, mut blur, _) = self.target.unwrap_or((1.0, 0.0, false));
        self.eases.retain(|&(at, o, b, secs)| {
            let p = motion::progress(now.saturating_duration_since(at).as_secs_f32(), secs);
            let left = 1.0 - motion::cubic_bezier(motion::EASE_OUT, p);
            opacity += o * left;
            blur += b * left;
            p < 1.0
        });
        (opacity, blur, !self.eases.is_empty())
    }
}

fn word_lift_px(font_device: f32) -> f32 {
    (font_device * LYRIC_WORD_LIFT).round()
}

fn blur_level_of(css: f32) -> f32 {
    for k in 1..BLUR_LEVELS {
        let (low, high) = (crate::lyrics::blur_css(k - 1), crate::lyrics::blur_css(k));
        if css <= high {
            return (k - 1) as f32 + ((css - low) / (high - low).max(1e-6)).max(0.0);
        }
    }
    (BLUR_LEVELS - 1) as f32
}

/// the song position between player updates, so the sweep moves every frame instead of in steps.
#[derive(Default)]
struct LyricClock {
    anchor: f32,
    at: Option<Instant>,
    playing: bool,
    last_report: f32,
}

impl LyricClock {
    /// Capped at 0.75 s past the last report so a stalled player can't run ahead.
    fn estimate(&self, now: Instant) -> f32 {
        match self.at {
            Some(at) if self.playing => self.anchor + now.duration_since(at).as_secs_f32().min(0.75),
            _ => self.anchor,
        }
    }

    /// Takes a new report. Small differences are blended so the sweep never steps back, and seeks land at once.
    fn report(&mut self, position: f32, playing: bool, now: Instant) {
        if position == self.last_report && playing == self.playing && self.at.is_some() {
            return;
        }
        let predicted = self.estimate(now);
        self.anchor = if playing && self.playing && (position - predicted).abs() < 0.25 { predicted + (position - predicted) * 0.3 } else { position };
        self.at = Some(now);
        self.playing = playing;
        self.last_report = position;
    }
}

impl LyricsState {
    pub fn for_full_player() -> Self {
        Self { large: true, ..Self::default() }
    }

    pub fn restart_clock(&mut self) {
        self.last_frame = None;
        self.clock = LyricClock::default();
    }

    /// Takes the sprites off screen. Their images are freed from the GPU atlas with the garbage.
    fn retire_set(&mut self) {
        if let Some(old) = self.duet_glow.take() {
            self.garbage.extend(old.word.into_iter().chain(old.letters.into_iter().flatten()));
        }
        if let Some(old) = self.set.take() {
            for sprite in old.sprites.into_iter().flatten() {
                retire_sprite(sprite, &mut self.garbage);
            }
        }
    }

    /// Drops every sprite and the record of what was requested, so the next draw lays the lyrics out again. They must
    /// go together, or the panel stays empty until the song or size changes.
    pub fn release(&mut self) -> Vec<Arc<RenderImage>> {
        self.retire_set();
        self.wanted = None;
        self.requested = None;
        // Any pending or in-flight request is for what was just released.
        self.generation += 1;
        std::mem::take(&mut self.garbage)
    }

    fn holds_any(&self) -> bool {
        self.set.is_some() || self.requested.is_some() || self.wanted.is_some() || self.duet_glow.is_some() || !self.garbage.is_empty()
    }

    fn apply_layout(&mut self, key: LyricKey, layout: LyricLayout) {
        self.retire_set();
        let gap = gap_device(&key);
        let mut tops = Vec::with_capacity(layout.heights.len());
        let mut y = 0.0;
        for (i, h) in layout.heights.iter().enumerate() {
            tops.push(y);
            y += h + layout.second_heights.get(i).copied().unwrap_or(0.0) + gap;
        }
        let n = layout.heights.len();
        self.dims = vec![RowDim::default(); n];
        self.set = Some(LyricSet { key, layout, sprites: vec![None; n], tops, total: y });
        self.scroll_set = false;
    }

    fn needs_request(&self, key: &LyricKey) -> bool {
        self.requested.as_ref() != Some(key) && self.wanted.as_ref() != Some(key)
    }
}

fn retire_sprite(sprite: LineSprite, garbage: &mut Vec<Arc<RenderImage>>) {
    garbage.extend(sprite.levels);
    garbage.extend(sprite.glow.map(|g| g.image));
    if let Some(l) = sprite.letters {
        garbage.extend(l.images.into_iter().chain(l.glows));
    }
    for part in [sprite.backing, sprite.second].into_iter().flatten() {
        retire_sprite(*part, garbage);
    }
}

impl Shell {
    pub fn apply_lyric_layout(&mut self, key: LyricKey, layout: LyricLayout) {
        if let Some(state) = self.lyric_state(&key, |s, key| s.requested.as_ref() == Some(key)) {
            state.apply_layout(key, layout);
        }
    }

    pub fn apply_lyric_line(&mut self, key: LyricKey, ix: usize, sprite: LineSprite) {
        if let Some(slot) = self.lyric_state(&key, |s, key| s.set.as_ref().is_some_and(|set| &set.key == key)).and_then(|s| s.set.as_mut()?.sprites.get_mut(ix)) {
            *slot = Some(sprite);
        }
    }

    fn lyric_state(&mut self, key: &LyricKey, matches: impl Fn(&LyricsState, &LyricKey) -> bool) -> Option<&mut LyricsState> {
        [&mut self.lyrics_view, &mut self.lyrics_parked].into_iter().find(|s| matches(s, key))
    }

    fn take_lyric_host(&mut self, large: bool) {
        if self.lyrics_view.large != large {
            std::mem::swap(&mut self.lyrics_view, &mut self.lyrics_parked);
        }
    }

    pub fn settle_lyric_hosts(&mut self, large: bool) {
        self.take_lyric_host(large);
        if self.lyrics_parked.holds_any() {
            let images = self.lyrics_parked.release();
            self.lyrics_view.garbage.extend(images);
        }
    }

    pub fn release_lyrics(&mut self) -> Vec<Arc<RenderImage>> {
        let mut images = self.lyrics_view.release();
        images.extend(self.lyrics_parked.release());
        images
    }

    pub fn restart_lyric_clocks(&mut self) {
        self.lyrics_view.restart_clock();
        self.lyrics_parked.restart_clock();
    }

    pub fn drop_lyric_garbage(&mut self, window: &mut gpui::Window) {
        let parked = std::mem::take(&mut self.lyrics_parked.garbage);
        for image in std::mem::take(&mut self.lyrics_view.garbage).into_iter().chain(parked) {
            let _ = window.drop_image(image);
        }
    }

    /// a size change waits until it settles.
    fn request_lyric_sprites(&mut self, key: LyricKey, immediate: bool, cx: &mut Context<Self>) {
        if !self.lyrics_view.needs_request(&key) {
            return;
        }
        self.lyrics_view.wanted = Some(key.clone());
        self.lyrics_view.generation += 1;
        let generation = self.lyrics_view.generation;
        let near = self.current_lyric_line().unwrap_or(0);
        if immediate {
            self.start_lyric_job(key, near);
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REWRAP_DEBOUNCE).await;
            let _ = this.update(cx, |this, _| {
                if this.lyrics_view.generation == generation {
                    this.start_lyric_job(key, near);
                }
            });
        })
        .detach();
    }

    fn start_lyric_job(&mut self, key: LyricKey, near: usize) {
        let lines = self
            .lyrics
            .iter()
            .map(|l| LyricJobLine {
                text: l.text.clone(),
                backing: l.backing.clone().filter(|_| l.timed.is_some() || l.backing_timed.is_some()),
                rolls: (l.timed.is_some(), l.text.is_empty() && l.backing_timed.is_some()),
                right: l.right(),
                rtl: l.rtl,
                second: l.second(key.second.as_ref()).cloned(),
            })
            .collect();
        self.lyrics_view.requested = Some(key.clone());
        self.lyric_raster.request(LyricJob { key, lines, near });
    }

    pub(crate) fn lyric_layers(&self) -> Vec<crate::model::LyricLayer> {
        crate::model::LyricLayer::in_lines(&self.lyrics)
    }

    pub(crate) fn shown_lyric_layer(&self) -> Option<crate::model::LyricLayer> {
        let chosen = self.prefs.lyric_layer.as_ref()?;
        let layers = self.lyric_layers();
        if layers.contains(chosen) { Some(chosen.clone()) } else { Self::default_lyric_layer(&layers) }
    }

    pub(crate) fn default_lyric_layer(layers: &[crate::model::LyricLayer]) -> Option<crate::model::LyricLayer> {
        let app = crate::i18n::current();
        layers.iter().find(|l| l.kind == crate::model::LayerKind::Translation && l.language().as_deref() == Some(app)).or(layers.first()).cloned()
    }

    pub(crate) fn next_lyric_layer(&self) -> Option<crate::model::LyricLayer> {
        let layers = self.lyric_layers();
        self.prefs.lyric_layer_last.clone().filter(|l| layers.contains(l)).or_else(|| Self::default_lyric_layer(&layers))
    }

    pub(crate) fn toggle_lyric_layer(&mut self) {
        self.prefs.lyric_layer = if self.shown_lyric_layer().is_some() { None } else { self.next_lyric_layer() };
        self.prefs.save();
    }

    pub(crate) fn choose_lyric_layer(&mut self, layer: Option<crate::model::LyricLayer>) {
        if let Some(layer) = &layer {
            self.prefs.lyric_layer_last = Some(layer.clone());
        }
        self.prefs.lyric_layer = layer;
        self.prefs.save();
    }

    /// Whether the lyrics have timings to follow: every line synced and more than one start time.
    pub(crate) fn lyrics_synced(&self) -> bool {
        self.lyrics.iter().all(|l| l.synced) && self.lyrics.iter().map(|l| l.start_ms).collect::<std::collections::HashSet<_>>().len() > 1
    }

    /// The synced line being sung, or the first line before any has started.
    pub(crate) fn current_lyric_line(&self) -> Option<usize> {
        let position_ms = (self.player.position * 1000.0) as u32;
        // Before the first line the first line is shown as current.
        if self.lyrics.is_empty() { None } else { Some(self.lyrics.iter().rposition(|l| l.start_ms <= position_ms).unwrap_or(0)) }
    }

    fn lyric_paced(&self, i: usize) -> bool {
        self.prefs.sweeps_untimed() && self.lyrics.get(i).is_some_and(|l| l.timed.is_none() && l.backing_timed.is_none() && (!l.text.is_empty() || l.backing.is_some()))
    }

    fn lyric_fill_ms(&self, i: usize) -> f32 {
        let Some(l) = self.lyrics.get(i) else { return 0.0 };
        let end = self.lyrics.get(i + 1).map_or(l.start_ms as f32 + 4000.0, |n| n.start_ms as f32);
        crate::lyrics::fill_ms(l, end, self.prefs.sweeps_untimed()).max(1.0)
    }

    fn lyric_move_start_ms(&self, i: usize) -> f32 {
        match i.checked_sub(1) {
            Some(above) => crate::lyrics::leave_ms(&self.lyrics, above, self.prefs.sweeps_untimed()).unwrap_or(f32::MAX),
            None => self.lyrics.first().map_or(f32::MAX, |l| l.start_ms as f32),
        }
    }

    /// the next line takes over when its move starts.
    fn shown_lyric_line(&self, position_ms: f32) -> usize {
        (0..self.lyrics.len()).rposition(|i| self.lyric_move_start_ms(i) <= position_ms).unwrap_or(0)
    }

    fn lyrics_duet(&mut self) -> Option<u32> {
        let song = self.current_song().map(|s| s.id.clone()).unwrap_or_default();
        match &self.lyrics_view.duet {
            Some((s, revision, duet)) if *s == song && *revision == self.lyrics_revision => *duet,
            _ => {
                let duet = crate::lyrics::is_duet(&self.lyrics).then(|| crate::lyrics::singers(&self.lyrics));
                self.lyrics_view.duet = Some((song, self.lyrics_revision, duet));
                duet
            }
        }
    }

    fn focus_lyric_lines(&self, shown: usize, position_ms: f32) -> (usize, Vec<usize>) {
        let focus = crate::lyrics::focus_line(&self.lyrics, shown, position_ms);
        (focus, crate::lyrics::co_lit_lines(&self.lyrics, focus, shown, position_ms))
    }

    fn co_lit_fill(&self, i: usize, position_ms: f32, sweep_on: bool) -> CoLit {
        let l = &self.lyrics[i];
        let alone = l.text.is_empty() && l.backing.is_some();
        let timed = if alone { l.backing_timed.clone() } else { l.timed.clone() }.filter(|_| sweep_on);
        let backing = l.backing_timed.clone().filter(|_| sweep_on && !alone);
        let ms = position_ms.max(0.0) as u32;
        let sweep = crate::lyrics::lit_share(timed.as_ref().and_then(|t| t.sung_fraction(ms)));
        let backing_sweep = crate::lyrics::lit_share(backing.as_ref().and_then(|t| t.sung_fraction(ms)));
        CoLit { alone, sweep, backing_sweep, timed, backing }
    }

    /// `top_inset` is the dock head it must clear.
    pub fn render_lyrics_panel(&mut self, large: bool, width: Pixels, top_inset: Pixels, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        self.take_lyric_host(large);
        let t = self.theme;
        if self.lyrics.is_empty() {
            return if self.lyrics_loading { div().into_any_element() } else { self.render_lyrics_empty(top_inset) };
        }
        // Lyrics without timings scroll as plain text.
        if !self.lyrics_synced() {
            return self.render_unsynced_lyrics(large, top_inset, layout);
        }
        let scale = layout.scale;
        let tokens_w = layout.tokens_w;
        let font_tokens = if large { (LYRIC_EXPANDED_SHARE * tokens_w).clamp(LYRIC_EXPANDED_MIN, LYRIC_EXPANDED_MAX) } else { TEXT_SECTION };
        let pad_x = if large { 0.0 } else { 32.0 };
        let gap = lyric_gap(large);
        let wrap = f32::from(width) - 2.0 * f32::from(t.s(pad_x));
        let key = LyricKey {
            song: self.current_song().map(|s| s.id.clone()).unwrap_or_default(),
            font_px_x100: (f32::from(t.s(font_tokens)) * scale * 100.0).round() as u32,
            wrap_px: (wrap * scale).round().max(40.0) as u32,
            css_scale_x1000: ((t.token_scale() * scale) * 1000.0).round() as u32,
            gap_px_x100: (f32::from(t.s(gap)) * scale * 100.0).round() as u32,
            split: self.prefs.backing_vocals_line,
            second: self.shown_lyric_layer(),
            revision: self.lyrics_revision,
            large,
        };
        // During a dock drag the sprites are scaled, and laid out again once it ends.
        let resizing = self.dock_resizing() && self.lyrics_view.set.is_some();
        if !resizing {
            let immediate = self.lyrics_view.set.as_ref().is_none_or(|s| s.key.song != key.song || s.key.revision != key.revision || s.key.font_px_x100 != key.font_px_x100 || s.key.second != key.second);
            self.request_lyric_sprites(key, immediate, cx);
        }

        let bounds = *self.lyrics_view.bounds.borrow();
        let view_h = f32::from(bounds.size.height).max(1.0);
        let now = Instant::now();
        let playing = self.player.playing && !self.player.waiting_for_server;
        let reported_at = self.player.reported.filter(|&(p, _)| p == self.player.position).map_or(now, |(_, at)| at);
        self.lyrics_view.clock.report(self.player.position, playing, reported_at);
        let since = self.lyrics_view.last_frame.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        if since > 0.0 && since <= 2.0 * motion::LYRIC_FRAME {
            self.lyrics_view.frame = since;
        }
        let shown_at = now + Duration::from_secs_f32(if self.lyrics_view.frame > 0.0 { self.lyrics_view.frame } else { motion::LYRIC_FRAME });
        let position_ms = self.lyrics_view.clock.estimate(shown_at) * 1000.0;
        let reported_ms = self.player.position * 1000.0;
        let shown_line = self.shown_lyric_line(reported_ms);
        let (active, co_lit) = self.focus_lyric_lines(shown_line, reported_ms);
        let duet = if self.prefs.lyric_effects { self.lyrics_duet() } else { None };
        let lit: Vec<usize> = std::iter::once(active).chain(co_lit.iter().copied()).collect();
        self.duet_light.show(!large, duet.map(|singers| (crate::lyrics::singing(&self.lyrics, &lit, reported_ms, singers), singers)));
        let duet_hues = duet.and_then(|singers| Some((self.duet_hues()?, singers)));
        let dt = since.min(0.1);
        self.lyrics_view.last_frame = Some(now);
        let previous = self.lyrics_view.active;
        let effects = self.prefs.lyric_effects;
        let sweep_on = self.prefs.sweeps_timed();
        let paced = self.lyric_paced(active);
        let lift_on = (sweep_on || paced) && !motion::reduced();
        let active_changed = previous != Some(active);
        self.lyrics_view.active = Some(active);
        if active_changed {
            let swept = |p: usize| (sweep_on && self.lyrics.get(p).is_some_and(|l| l.timed.is_some() || l.backing_timed.is_some())) || self.lyric_paced(p);
            self.lyrics_view.fall = previous.filter(|&p| !motion::reduced() && swept(p)).map(|p| (p, now));
            self.lyrics_view.became = Some(now);
        } else if let Some(&left) = self.lyrics_view.co_lit.iter().find(|i| !co_lit.contains(i)) {
            self.lyrics_view.fall = (!motion::reduced() && sweep_on).then_some((left, now));
        }
        self.lyrics_view.co_lit = co_lit.clone();

        let bleed = if large { t.s(36.0_f32.max(font_tokens * LYRIC_GAP_GLOW_ROOM)) } else { px(0.0) };
        let mut body = div().relative().size_full();
        let Some(set) = self.lyrics_view.set.as_ref() else {
            return self.lyrics_frame(body.into_any_element(), top_inset, bleed, cx);
        };
        // Sprites are scaled during a drag, so their positions scale with them.
        let draw_scale = (wrap * scale / set.key.wrap_px.max(1) as f32).max(0.1);
        let to_logical = |device: f32| px(device * draw_scale / scale);

        // the current line sits `lead` below the panel's top, so `--lyric-peek` of the line before shows above it.
        let lead = f32::from(t.s(lyric_lead(large, font_tokens, effects))) * scale;
        let peek = if effects { f32::from(t.s(font_tokens * LYRIC_PEEK)) * scale } else { 0.0 };
        let (pad_top, align) = (lead, lead);
        let view_device = view_h * scale;
        // the bracketed part pushes later lines down; an all-bracket line shows it in place.
        let alone = self.lyrics.get(active).is_some_and(|l| l.text.is_empty() && l.backing.is_some());
        let font_device = f32::from(t.s(font_tokens)) * scale * draw_scale;
        let backing_room = |i: usize| {
            let l = self.lyrics.get(i);
            let alone = l.is_some_and(|l| l.text.is_empty() && l.backing.is_some());
            let sprite_h = set.layout.backing_heights.get(i).copied().unwrap_or(0.0) * draw_scale;
            match (alone, l.is_some_and(|l| l.backing.is_some())) {
                (false, true) if sprite_h > 0.0 => sprite_h,
                (false, true) => (font_device * LYRIC_BACKING_SCALE * 1.3).ceil(),
                _ => 0.0,
            }
        };
        let backing_h = backing_room(active);
        let under: Vec<(usize, f32)> = (active + 1..=shown_line).map(|i| (i, backing_room(i))).filter(|&(_, h)| h > 0.0).collect();
        let folds: Vec<(usize, f32)> = (0..set.tops.len().saturating_sub(1))
            .filter(|&i| effects && i != active && self.lyric_gap_ms(i).is_some())
            .map(|i| (i, (set.tops[i + 1] - set.tops[i]) * draw_scale))
            .collect();
        let room_above = |i: usize| {
            (if i > active { backing_h } else { 0.0 }) + under.iter().filter(|&&(u, _)| u < i).map(|&(_, h)| h).sum::<f32>() - folds.iter().filter(|&&(f, _)| f < i).map(|&(_, h)| h).sum::<f32>()
        };
        // one more than the lines, for who wrote them.
        let rooms: Vec<f32> = (0..=set.tops.len()).map(room_above).collect();
        let target = (set.tops.get(active).copied().unwrap_or(0.0) * draw_scale + pad_top - align + room_above(active)).max(0.0);
        // room for the last line to reach the lead.
        let room_below = (f32::from(width) * scale * if large { 0.70 } else { 0.62 }).max(view_device - lead);
        let max_scroll = (pad_top + set.total * draw_scale + room_above(set.tops.len()) + room_below - view_device).max(0.0);
        let target = target.min(max_scroll);
        self.lyrics_max_scroll = max_scroll;
        let geometry = (view_device, draw_scale);
        let resized = std::mem::replace(&mut self.lyrics_view.geometry, geometry) != geometry;
        let snap = !self.lyrics_view.scroll_set || active_changed && dt == 0.0 || resized;
        let n = set.tops.len();
        if snap {
            if !(resized && self.lyrics_user_scrolled && self.lyrics_view.scroll_set) {
                self.lyrics_view.scroll = target;
            }
            self.lyrics_view.scroll_set = true;
            self.lyrics_view.moving = None;
            self.lyrics_view.rooms = rooms.clone();
        }
        if active_changed {
            self.lyrics_view.hovered = None;
            self.lyrics_user_scrolled = false;
        }
        let mut animating = false;
        // unless the user is scrolling by hand; lines further down move a little later.
        if self.lyrics_user_scrolled {
            self.lyrics_view.moving = None;
        } else {
            let shifted = |i: usize| rooms[i] - self.lyrics_view.rooms.get(i).copied().unwrap_or(rooms[i]);
            let rooms_changed = (0..=n).any(|i| shifted(i).abs() > 0.01);
            if rooms_changed || self.lyrics_view.moving.as_ref().map_or((self.lyrics_view.scroll - target).abs() > 0.5, |m| m.to != target) {
                let from = (0..=n).map(|i| self.lyrics_view.moving.as_ref().map_or(self.lyrics_view.scroll, |m| m.line(i, now).0) + shifted(i)).collect();
                self.lyrics_view.moving = Some(LyricMove { at: now, from, to: target, active, plain: !effects });
            }
        }
        self.lyrics_view.rooms = rooms;
        if let Some(m) = &self.lyrics_view.moving {
            self.lyrics_view.scroll = m.line(active, now).0;
        }
        let scroll = self.lyrics_view.scroll.clamp(0.0, max_scroll);
        self.lyrics_view.scroll = scroll;
        let hovered = self.lyrics_view.hovered;
        let blur_by_distance = self.prefs.lyric_blur;
        let dims_from = if active_changed { now + Duration::from_secs_f32(motion::LYRIC_MOVE_DELAY_MIN) } else { now };
        for (i, dim) in self.lyrics_view.dims.iter_mut().enumerate() {
            let distance = if co_lit.contains(&i) { 0 } else { i.abs_diff(active).min(BLUR_LEVELS - 1) };
            let hovering = hovered == Some(i);
            let opacity = if distance == 0 { 1.0 } else if hovering { LYRIC_HOVER } else { (LYRIC_DIM_NEAR - distance as f32 * LYRIC_DIM_STEP).max(LYRIC_DIM_MIN) };
            let blur = if distance == 0 || hovering || !blur_by_distance { 0.0 } else { crate::lyrics::blur_css(distance) };
            dim.aim(opacity, blur, hovering, !snap, dims_from);
        }
        let (line_start, line_end) = (
            self.lyrics.get(active).map_or(0, |l| l.start_ms) as f32,
            self.lyrics.get(active + 1).map_or_else(|| self.lyrics.get(active).map_or(0, |l| l.start_ms) as f32 + 4000.0, |l| l.start_ms as f32),
        );
        let words_of_line = self.lyrics.get(active).and_then(|l| if alone { l.backing_timed.clone() } else { l.timed.clone() });
        let backing_line = self.lyrics.get(active).and_then(|l| l.backing_timed.clone()).filter(|_| sweep_on && !alone);
        let timed_line = words_of_line.clone().filter(|_| sweep_on);
        let glow_ink = duet_hues.as_ref().map(|(hues, singers)| {
            let voice = words_of_line.as_ref().and_then(|l| l.words.last()).map_or_else(|| self.lyrics.get(active).map_or(0, |l| l.voice), |w| w.voice);
            crate::color::duet_glow(hues, voice, *singers)
        });
        let shown_until = crate::lyrics::held_until(&self.lyrics, active).unwrap_or_else(|| self.lyric_move_start_ms(active + 1).min(line_end));
        let fade = LYRIC_GLOW_FADE * 1000.0;
        let (sweep, backing_sweep, held, held_from, line_sweep, pace) = if paced {
            let fill_ms = self.lyric_fill_ms(active);
            let held_from = line_start + fill_ms;
            let holding = effects && shown_until - held_from >= LYRIC_HOLD_MIN * 1000.0;
            let (main_chars, backing_chars) = self.lyrics.get(active).map_or((0, 0), |l| (l.text.chars().count(), l.backing.as_ref().map_or(0, |b| b.chars().count())));
            let line_sweep = ((position_ms - line_start) / fill_ms).clamp(0.0, 1.0);
            let backing_first = self.lyrics.get(active).is_some_and(|l| l.backing_first);
            let main_share = if backing_chars == 0 { 1.0 } else if main_chars == 0 { 0.0 } else { main_chars as f32 / (main_chars + backing_chars) as f32 };
            let (main_from, main_to) = if backing_first { (1.0 - main_share, 1.0) } else { (0.0, main_share) };
            let (backing_from, backing_to) = if backing_first { (0.0, 1.0 - main_share) } else { (main_share, 1.0) };
            let part = |from: f32, to: f32| if to - from <= 0.0 { if line_sweep >= to { 1.0 } else { 0.0 } } else { ((line_sweep - from) / (to - from)).clamp(0.0, 1.0) };
            let pace = PacedFill {
                span_ms: fill_ms * (main_to - main_from).max(0.0001),
                lead: (line_sweep - main_from) / (main_to - main_from).max(0.0001),
                main_last: main_chars > 0 && (backing_first || backing_chars == 0),
            };
            let held = holding.then(|| ((position_ms - held_from) / fade).min((shown_until - position_ms) / fade).clamp(0.0, 1.0));
            (part(main_from, main_to), part(backing_from, backing_to), held, held_from, line_sweep, Some(pace))
        } else {
            let held_from = words_of_line.as_ref().and_then(|l| l.words.last()).map(|word| word.start_ms as f32 + LYRIC_HOLD_MIN * 1000.0);
            let holding = effects && held_from.is_some_and(|from| from < shown_until);
            let cut = timed_line.as_ref().filter(|_| holding).map(|l| l.filled_by((shown_until - fade).max(0.0) as u32));
            let timed = cut.as_ref().or(timed_line.as_deref()).and_then(|l| l.sung_fraction(position_ms.max(0.0) as u32));
            let sweep = crate::lyrics::lit_share(timed);
            let backing_sweep = crate::lyrics::lit_share(backing_line.as_ref().and_then(|l| l.sung_fraction(position_ms.max(0.0) as u32)));
            let held_from = held_from.unwrap_or(f32::MAX);
            let held = holding.then(|| ((position_ms - held_from) / fade).min((shown_until - position_ms) / fade).clamp(0.0, 1.0));
            (sweep, backing_sweep, held, held_from, sweep.min(backing_sweep), None)
        };
        if playing && (line_sweep < 1.0 || effects && (held.is_some_and(|g| g > 0.0 && g < 1.0) || (position_ms < held_from + fade && sweep >= 1.0))) {
            animating = true;
        }
        // a glowing last word's letters roll while it's held, only on the server's word timing: (seconds in, seconds held).
        let wave = match (held, timed_line.as_ref().and_then(|l| l.words.last())) {
            (Some(_), Some(word)) if lift_on => {
                let (since, until) = ((position_ms - word.start_ms as f32) / 1000.0, (shown_until - word.start_ms as f32) / 1000.0);
                (since > 0.0 && since < until).then_some((since, until))
            }
            _ => None,
        };
        if playing && wave.is_some() {
            animating = true;
        }

        let co_fills: Vec<(usize, CoLit)> = co_lit.iter().map(|&i| (i, self.co_lit_fill(i, position_ms, sweep_on))).collect();
        if playing && co_fills.iter().any(|(_, c)| c.sweep.min(c.backing_sweep) < 1.0) {
            animating = true;
        }
        // where a line's top is now, and whether it's still moving.
        let place = |view: &LyricsState, i: usize, top: f32| {
            let (line_scroll, moving) = view.moving.as_ref().map_or((scroll, false), |m| m.line(i, now));
            (top * draw_scale + pad_top - line_scroll + room_above(i), moving)
        };
        let near = |top: f32, height: f32| top + height >= -400.0 && top <= view_device + 400.0;
        let clear = peek * LYRIC_TOP_CLEAR;
        let mask = move |y: f32| ((y - clear) / (peek - clear).max(1.0)).clamp(0.0, 1.0);
        let bottom_fade = |middle: f32| ((1.0 - middle / view_device.max(1.0)) / 0.12).clamp(0.0, 1.0);
        let mut lines = Vec::new();
        let mut still_moving = false;
        for i in 0..n {
            let (top_device, moving) = place(&self.lyrics_view, i, set.tops[i]);
            let height_device = set.layout.heights[i] * draw_scale;
            let (dim_opacity, dim_blur, dimming) = self.lyrics_view.dims[i].at(now);
            if !near(top_device, height_device) {
                continue;
            }
            still_moving |= moving;
            animating |= dimming;
            let co = co_fills.iter().find(|(c, _)| *c == i).map(|(_, c)| c);
            let blur_level = blur_level_of(dim_blur);
            // GPUI has no masks: a line in the top fade is drawn in bands at the fade's value, the bottom goes by the line's middle.
            let bottom_edge = bottom_fade(top_device + height_device / 2.0);
            let banded = i != active && top_device < peek;
            let edge = if banded { bottom_edge } else { mask(top_device + height_device / 2.0).min(bottom_edge) };
            if edge <= 0.01 || (banded && mask(top_device + height_device) <= 0.01) {
                continue;
            }
            let is_active = i == active || co.is_some();
            let (opacity, edge) = if is_active { (1.0, edge * dim_opacity) } else { (dim_opacity, edge) };
            // laid out on a whole device pixel, since layout rounds lengths; the rest is a paint offset, so lines glide
            let (base, mut down) = (top_device.floor(), top_device - top_device.floor());
            let (top, height) = (px(base / scale), to_logical(set.layout.heights[i]));
            let mut line = div()
                .id(("lyric", i))
                .absolute()
                .left(t.s(pad_x))
                .top(top)
                .w(px(wrap))
                .h(height)
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let lv = &mut this.lyrics_view;
                    if *hovered {
                        lv.hovered = Some(i);
                    } else if lv.hovered == Some(i) {
                        lv.hovered = None;
                    }
                    cx.notify();
                }))
                .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(ms) = this.lyrics.get(i).map(|l| l.start_ms) {
                        if this.core.is_some() {
                            this.core_seek_ms(u64::from(ms), cx);
                        } else {
                            this.player.position = ms as f32 / 1000.0;
                        }
                        this.lyrics_user_scrolled = false;
                        cx.notify();
                    }
                }));
            let (right, rtl) = self.lyrics.get(i).map_or((false, false), |l| (l.right(), l.rtl));
            let mut art = div().absolute().top(px(0.0)).w(px(wrap)).h(height);
            let mut beside = div().absolute().left(px(0.0)).top(px(0.0)).w(px(wrap)).h(height);
            // between sharp and the first baked blur a line blurs live, so its radius eases as on the Mac, cross-fading a
            // sharp and a blurred image there shows a double. past it the baked levels cross-fade.
            let easing = blur_level;
            let live_blur = if easing > LYRIC_LIVE_BLUR_MIN && easing < 1.0 {
                easing * crate::lyrics::blur_css(1) * set.key.css_scale_x1000 as f32 / 1000.0 * draw_scale / scale
            } else {
                0.0
            };
            if let Some(sprite) = set.sprites[i].as_ref() {
                art = art.left(to_logical(sprite.x));
                let draw_w = to_logical(sprite.width);
                let draw_h = to_logical(sprite.height);
                let pad = to_logical(sprite.padding);
                let image = |level: usize, alpha: f32| sprite_image(sprite.levels[level].clone(), -pad, -pad, draw_w, draw_h, alpha * edge);
                if is_active {
                    let (alone, sweep, backing_sweep, held, wave, pace, timed_line, backing_line) = match co {
                        Some(c) => (c.alone, c.sweep, c.backing_sweep, None, None, None, c.timed.clone(), c.backing.clone()),
                        None => (alone, sweep, backing_sweep, held, wave, pace, timed_line.clone(), backing_line.clone()),
                    };
                    let d = SweepDraw { scale, draw_scale, blur_mix: if live_blur > 0.0 { 0.0 } else { blur_level.clamp(0.0, 1.0) }, edge, position_ms, lift_on, playing };
                    let sharp = 1.0 - d.blur_mix;
                    let text = self.lyrics.get(i).map(|l| l.text.clone()).unwrap_or_default();
                    let main_last = pace.map_or(!alone, |p| p.main_last);
                    let (main_glow, backing_glow) = if main_last { (held, None) } else { (None, held) };
                    let (main_wave, backing_wave) = if alone { (None, wave) } else { (wave, None) };
                    let fill = match pace {
                        Some(p) => SpriteFill::Paced(p),
                        None => SpriteFill::Timed(timed_line.as_deref().filter(|_| !alone)),
                    };
                    let main_tint = glow_ink.filter(|_| main_glow.is_some_and(|g| g > 0.0)).map(|ink| duet_glow(&mut self.lyrics_view.duet_glow, &mut self.lyrics_view.garbage, i, false, ink, sprite));
                    art = art.children(lit_sprite(sprite, &text, d, if alone && pace.is_none() { 0.0 } else { sweep }, fill, main_glow, main_wave, main_tint, font_device, &mut animating));
                    let backing_text = self.lyrics.get(i).and_then(|l| l.backing.clone());
                    match (sprite.backing.as_deref(), backing_text) {
                        (Some(b), Some(backing_text)) => {
                            let (b_sweep, b_timed) = if alone { (sweep, timed_line.as_deref()) } else { (backing_sweep, backing_line.as_deref()) };
                            let top = if alone { px(0.0) } else { height };
                            let b_tint = glow_ink.filter(|_| backing_glow.is_some_and(|g| g > 0.0)).map(|ink| duet_glow(&mut self.lyrics_view.duet_glow, &mut self.lyrics_view.garbage, i, true, ink, b));
                            let drawn = lit_sprite(b, &backing_text, d, b_sweep, SpriteFill::Timed(b_timed), backing_glow, backing_wave, b_tint, font_device * LYRIC_BACKING_SCALE, &mut animating);
                            beside = beside.child(div().absolute().left(to_logical(b.x)).top(top).w(px(wrap)).h(to_logical(b.height)).children(drawn));
                        }
                        (None, Some(text)) => {
                            let size = px(font_device * LYRIC_BACKING_SCALE / scale);
                            let top = if alone { px(0.0) } else { height };
                            let from_start = |d: gpui::Div| if rtl { d.right(px(0.0)) } else { d.left(px(0.0)) };
                            let text_at = |alpha: f32| {
                                let d = from_start(div().absolute()).top(px(0.0)).w(px(wrap)).text_size(size).line_height(relative(1.3)).font_weight(LYRIC_WEIGHT).whitespace_nowrap().text_color(t.t_on_art()).opacity(alpha * sharp * edge);
                                if right { d.text_right() } else { d }
                            };
                            let mut part = div()
                                .absolute()
                                .left(px(0.0))
                                .top(top)
                                .w(px(wrap))
                                .h(px(backing_h.max(font_device * LYRIC_BACKING_SCALE * 1.3) / scale))
                                .child(text_at(LYRIC_UNSUNG).child(text.clone()))
                                .child(from_start(div().absolute()).top(px(0.0)).bottom(px(0.0)).w(relative(backing_sweep)).overflow_hidden().child(text_at(1.0).child(text.clone())));
                            if let Some(g) = backing_glow.filter(|&g| g > 0.0) {
                                let (start, end) = last_word(&text);
                                let ink = gpui::HighlightStyle { color: Some(t.t_on_art().into()), ..Default::default() };
                                for (sigma, alpha) in crate::lyrics::glow_layers(f32::from(size) * LYRIC_LINE_HEIGHT) {
                                    let word = gpui::StyledText::new(text.clone()).with_highlights([(start..end, ink)]);
                                    part = part.child(text_at(alpha * g).text_color(gpui::transparent_black()).blur(px(sigma)).child(word));
                                }
                            }
                            beside = beside.child(part);
                        }
                        _ => {}
                    }
                    if let Some(bars) = self.gap_marker(i, position_ms, playing, font_device / scale, height, edge, now) {
                        line = line.child(bars);
                    }
                } else {
                    let parts: Vec<(usize, f32)> = if !blur_by_distance || live_blur > 0.0 {
                        vec![(0, opacity)]
                    } else {
                        let level_f = blur_level.clamp(0.0, BLUR_LEVELS as f32 - 1.001);
                        let (low, mix) = (level_f.floor() as usize, level_f.fract());
                        [(low, 1.0 - mix), (low + 1, mix)].into_iter().filter(|&(level, alpha)| alpha > 0.02 && level < BLUR_LEVELS).map(|(level, alpha)| (level, alpha * opacity)).collect()
                    };
                    if banded {
                        // bands on whole device pixels from the line's laid-out top, so their edges meet exactly,
                        // down to the end of the top fade, then the rest whole
                        let (d_top, d_bottom) = ((-f32::from(pad) * scale).floor(), ((f32::from(draw_h) - f32::from(pad)) * scale).ceil());
                        let d_full = (peek - top_device).ceil().clamp(d_top, d_bottom);
                        let band = |d0: f32, d1: f32, mul: f32| {
                            div().absolute().left(-pad).top(px(d0 / scale)).w(draw_w).h(px((d1 - d0).max(0.0) / scale)).overflow_hidden().child(
                                div().absolute().left(pad).top(px(-d0 / scale)).children(parts.iter().map(|&(level, alpha)| image(level, alpha * mul))),
                            )
                        };
                        let mut d = d_top;
                        while d < d_full {
                            let d1 = (d + LYRIC_PEEK_BAND_PX).min(d_full);
                            let mul = mask(top_device + (d + d1) / 2.0);
                            if mul > 0.01 {
                                art = art.child(band(d, d1, mul));
                            }
                            d = d1;
                        }
                        if d_full < d_bottom {
                            art = art.child(band(d_full, d_bottom, 1.0));
                        }
                    } else {
                        art = art.children(parts.iter().map(|&(level, alpha)| image(level, alpha)));
                    }
                    // the line that was just current drops its risen words back together.
                    if let Some((_, since)) = self.lyrics_view.fall.filter(|f| f.0 == i) {
                        if let Some(left) = motion::lyric_fall(now.saturating_duration_since(since).as_secs_f32()) {
                            animating = true;
                            let lift = word_lift_px(font_device);
                            let dip = (lift * motion::LYRIC_LIFT_BOUNCE).round().max(1.0);
                            down += if left >= 0.0 { -lift * left } else { dip * -left / motion::LYRIC_LIFT_BOUNCE };
                        }
                    }
                }
            } else {
                // The sprite is still loading, so plain text holds the line's place.
                let text = self.lyrics.get(i).map(|l| l.text.clone()).unwrap_or_default();
                let placeholder = div()
                    .absolute()
                    .inset_0()
                    .text_size(px(set.key.font_px() / scale * draw_scale))
                    .line_height(relative(LYRIC_LINE_HEIGHT))
                    .font_weight(LYRIC_WEIGHT)
                    .text_color(t.t_on_art())
                    .opacity(opacity * edge)
                    .child(text);
                art = art.left(px(0.0)).child(if right { placeholder.text_right() } else { placeholder });
            }
            let reach = set.sprites[i].as_ref().map_or(px(0.0), |s| to_logical(s.padding));
            line = line.child(soft_line(beside.child(art), live_blur, reach, px(backing_room(i) / scale)));
            if let Some(second) = set.sprites[i].as_ref().and_then(|s| s.second.as_deref()) {
                let room = if is_active { backing_room(i) } else { 0.0 };
                let top_in = (set.layout.heights[i] + crate::lyrics::second_gap(&set.key)) * draw_scale + room;
                let levels: Vec<(usize, f32)> = if is_active || !blur_by_distance {
                    vec![(0, opacity)]
                } else {
                    let level_f = blur_level.clamp(0.0, BLUR_LEVELS as f32 - 1.001);
                    let (low, mix) = (level_f.floor() as usize, level_f.fract());
                    [(low, 1.0 - mix), (low + 1, mix)].into_iter().filter(|&(level, alpha)| alpha > 0.02 && level < BLUR_LEVELS).map(|(level, alpha)| (level, alpha * opacity)).collect()
                };
                let fade = if banded { mask(top_device + top_in + second.height * draw_scale / 2.0) } else { 1.0 };
                let (w, h, pad) = (to_logical(second.width), to_logical(second.height), to_logical(second.padding));
                let images = levels.into_iter().map(|(level, alpha)| sprite_image(second.levels[level].clone(), -pad, -pad, w, h, alpha * LYRIC_SECOND_INK * edge * fade));
                line = line.child(div().absolute().left(to_logical(second.x)).top(px(top_in / scale)).w(px(wrap)).h(h).children(images));
            }
            let down = if banded { band_offset(down) } else { down };
            if down != 0.0 {
                line = line.paint_offset(gpui::point(px(0.0), px(down / scale)));
            }
            lines.push(line.into_any_element());
        }
        // who wrote the words, a line gap after the last line, moving as one more line.
        let credit_font = f32::from(to_logical(set.key.font_px()));
        let credit_h = credit_font * LYRICS_CREDIT_SCALE * LYRICS_CREDIT_LINE * scale;
        let (top_device, moving) = place(&self.lyrics_view, n, set.total);
        if near(top_device, credit_h)
            && let Some(credit) = self.lyrics_credit(credit_font)
        {
            still_moving |= moving;
            let middle = top_device + credit_h / 2.0;
            let credit = div().absolute().left(t.s(pad_x)).top(px(top_device.floor() / scale)).w(px(wrap)).opacity(mask(middle).min(bottom_fade(middle))).child(credit);
            lines.push(credit.paint_offset(gpui::point(px(0.0), px(top_device.fract() / scale))).into_any_element());
        }
        if still_moving {
            animating = true;
        } else {
            self.lyrics_view.moving = None;
        }
        if animating {
            self.lyrics_animating = true;
        }
        body = body.children(lines);
        self.lyrics_frame(body.into_any_element(), top_inset, bleed, cx)
    }

    fn lyric_gap_ms(&self, i: usize) -> Option<(f32, f32)> {
        let l = self.lyrics.get(i)?;
        if !l.text.is_empty() || l.backing.is_some() {
            return None;
        }
        let pair = [crate::lyrics::timing(l), crate::lyrics::timing(self.lyrics.get(i + 1)?)];
        navia_core::lyrics::pause_span(&pair, 0, &crate::lyrics::pace()).map(|(a, b)| (a as f32, b as f32))
    }

    #[allow(clippy::too_many_arguments)]
    fn gap_marker(&self, i: usize, position_ms: f32, playing: bool, font: f32, height: Pixels, edge: f32, now: Instant) -> Option<AnyElement> {
        if !self.prefs.lyric_effects {
            return None;
        }
        let (start, end) = self.lyric_gap_ms(i)?;
        let t = self.theme;
        let fill = ((position_ms - start) / (end - start)).clamp(0.0, 1.0);
        let grow = self.lyrics_view.became.map_or(1.0, |at| motion::progress(now.saturating_duration_since(at).as_secs_f32(), motion::LYRIC_MOVE));
        let vis = motion::cubic_bezier(motion::EASE_OUT, grow);
        // the gap closes a little before its end, so the next line comes in on an empty row
        let pop_end = end - LYRIC_GAP_POP_LEAD * 1000.0;
        let secs = |ms: f32| ms / 1000.0;
        let swell = ((secs(position_ms) - secs(pop_end) + LYRIC_GAP_POP + LYRIC_GAP_SWELL) / LYRIC_GAP_SWELL).clamp(0.0, 1.0);
        let pop = ((secs(position_ms) - secs(pop_end) + LYRIC_GAP_POP) / LYRIC_GAP_POP).clamp(0.0, 1.0);
        if pop >= 1.0 {
            return None;
        }
        let reduced = motion::reduced();
        let ease_out = motion::ease_out_cubic;
        // reduce motion: no swell or bounce, the pop is a plain fade
        let (scale, alpha) = if reduced { (1.0, 1.0 - pop) } else { ((1.0 + LYRIC_GAP_SWELL_GROW * ease_out(swell)) * (1.0 - pop.powi(3)), 1.0) };
        let song_secs = secs(position_ms);
        let bars = gap_bars(font, f32::from(height), song_secs, fill, swell, scale, vis, reduced);
        let ink = gpui::Hsla::from(t.t_on_art());
        let shadow = move |a: f32, sigma: f32| gpui::BoxShadow { color: ink.opacity((a * edge * vis * alpha).min(1.0)), offset: gpui::point(px(0.0), px(0.0)), blur_radius: px(sigma), spread_radius: px(0.0), inset: false };
        let ticking = grow < 1.0 || playing;
        let rest_w = font * (LYRIC_GAP_BARS as f32 * LYRIC_GAP_WIDTH + (LYRIC_GAP_BARS - 1) as f32 * LYRIC_GAP_BAR_GAP);
        let rtl = self.lyrics.get(i).is_some_and(|l| l.rtl);
        // laid out once; each bar is painted at its own fractional bounds so its size moves smoothly
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut gpui::Window, _: &mut gpui::App| {
            if ticking {
                crate::animation::request_frame(window);
            }
            window.with_exact_paint(|window| {
                for bar in &bars {
                    let left = if rtl { f32::from(bounds.size.width) - bar.left - bar.width } else { bar.left };
                    let rect = Bounds::new(bounds.origin + gpui::point(px(left), px(bar.top)), gpui::size(px(bar.width), px(bar.height)));
                    let round = gpui::Corners::all(px(bar.width.min(bar.height) / 2.0));
                    if crate::animation::log_enabled() && bar.index == 0 {
                        eprintln!("navia: gap-bar {:.2} ms height {:.4} device {:.4} song {song_secs:.3} s", crate::testing::since_start_ms(), bar.height, bar.height * window.scale_factor());
                    }
                    let shown = LYRIC_GAP_UNLIT + bar.lit * (1.0 - LYRIC_GAP_UNLIT);
                    let sigma = bar.width * LYRIC_GAP_GLOW;
                    window.paint_drop_shadows(rect, round, &[shadow(LYRIC_GAP_SWELL_GLOW * swell * shown, sigma * (1.0 + swell)), shadow(LYRIC_GLOW_WIDE_ALPHA * shown, sigma)]);
                    window.paint_quad(gpui::fill(rect, ink.opacity(LYRIC_GAP_UNLIT * edge * vis * alpha)).corner_radii(round));
                    if bar.lit > 0.0 {
                        window.paint_quad(gpui::fill(rect, ink.opacity(bar.lit * edge * vis * alpha)).corner_radii(round));
                    }
                }
            });
        };
        let marker = gpui::canvas(|_, _, _| {}, paint).absolute().top(px(0.0)).w(px(rest_w)).h(height);
        Some(if rtl { marker.right(px(0.0)) } else { marker.left(px(0.0)) }.into_any_element())
    }

    fn lyrics_credit(&self, font: f32) -> Option<gpui::Div> {
        let names = self.lyrics_by.clone()?;
        let t = self.theme;
        let label = tr("Written By:");
        let bold = gpui::HighlightStyle { font_weight: Some(LYRIC_WEIGHT), ..Default::default() };
        let text = gpui::StyledText::new(format!("{label} {names}")).with_highlights([(0..label.len(), bold)]);
        Some(
            div()
                .w_full()
                .text_size(px(font * LYRICS_CREDIT_SCALE))
                .line_height(relative(LYRICS_CREDIT_LINE))
                .text_color(t.t_on_art())
                .opacity(LYRICS_CREDIT_OPACITY)
                .child(text),
        )
    }

    fn lyrics_frame(&mut self, body: AnyElement, top_inset: Pixels, bleed: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let bounds_store = self.lyrics_view.bounds.clone();
        div()
            .absolute()
            .left(px(0.0))
            .right(px(0.0))
            .top(top_inset)
            .bottom(px(0.0))
            .child(crate::view_topbar::track_bounds(bounds_store))
            .child(
                div()
                    .id("lyrics-scroll")
                    .absolute()
                    .left(-bleed)
                    .right(-bleed)
                    .top(-bleed)
                    .bottom(-bleed)
                    .overflow_hidden()
                    .on_scroll({
                        let shell = cx.entity();
                        move |event: &gpui::ScrollEvent, window, cx| {
                            let delta = point(px(0.0), event.delta.pixel_delta(gpui::WHEEL_LINE).y);
                            // fingers that only rest on a trackpad, or leave it, don't take the lyrics from the song.
                            if delta.y == px(0.0) {
                                return;
                            }
                            shell.update(cx, |this, cx| {
                                this.lyrics_user_scrolled = true;
                                cx.notify();
                            });
                            window.scroll_place(LyricScroll { shell: shell.clone(), scale: window.scale_factor() }, delta, event, cx);
                        }
                    })
                    .child(div().absolute().left(bleed).right(bleed).top(bleed).bottom(bleed).child(body)),
            )
            .into_any_element()
    }

    fn render_unsynced_lyrics(&mut self, large: bool, top_inset: Pixels, layout: &Layout) -> AnyElement {
        let t = self.theme;
        let font_tokens = if large { (LYRIC_EXPANDED_SHARE * layout.tokens_w).clamp(LYRIC_EXPANDED_MIN, LYRIC_EXPANDED_MAX) * LYRIC_PLAIN_SCALE } else { TEXT_LG };
        let mut column = div().flex().flex_col().gap(t.s(if large { LYRIC_PLAIN_GAP } else { 10.0 })).px(t.s(if large { 0.0 } else { 32.0 })).pt(t.s(lyric_lead(large, font_tokens, true))).pb(t.s(40.0));
        let layer = self.shown_lyric_layer();
        for line in &self.lyrics {
            let ink = |alpha: f32| gpui::Hsla::from(t.t_on_art()).opacity(alpha);
            let mut row = div().flex().flex_col().child(div().text_size(t.text(font_tokens)).font_weight(LYRIC_PLAIN_WEIGHT).line_height(relative(1.35)).text_color(ink(LYRIC_PLAIN)).when(line.rtl, |d| d.text_right()).child(line.text.clone()));
            if let Some(second) = line.second(layer.as_ref()) {
                row = row.child(
                    div().pt(t.s(LYRIC_SECOND_GAP)).text_size(t.text(font_tokens * LYRIC_SECOND_SCALE)).font_weight(LYRIC_SECOND_WEIGHT).line_height(relative(1.35)).text_color(ink(LYRIC_PLAIN * LYRIC_SECOND_INK)).when(line.rtl, |d| d.text_right()).child(second.clone()),
                );
            }
            column = column.child(row);
        }
        column = column.children(self.lyrics_credit(f32::from(t.text(font_tokens))));
        div()
            .id("lyrics-plain")
            .absolute()
            .left(px(0.0))
            .right(px(0.0))
            .top(top_inset)
            .bottom(px(0.0))
            .overflow_y_scroll()
            .child(column)
            .into_any_element()
    }

    fn render_lyrics_empty(&mut self, top_inset: Pixels) -> AnyElement {
        let t = self.theme;
        div()
            .absolute()
            .left(px(0.0))
            .right(px(0.0))
            .top(top_inset)
            .bottom(px(0.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(t.s(8.0))
            .p(t.s(32.0))
            .text_center()
            .child(icon(&t, "quotes-regular", 26.0, t.t3()))
            .child(div().text_size(t.text(TEXT_LG)).font_weight(HEADING_WEIGHT).text_color(t.t1()).child(tr("Lyrics aren't available")))
            .child(div().text_color(t.t2()).child(tr("The server has no synced lines for this song.")))
            .into_any_element()
    }
}

struct CoLit {
    alone: bool,
    sweep: f32,
    backing_sweep: f32,
    timed: Option<Arc<navia_core::lyrics::LyricLine>>,
    backing: Option<Arc<navia_core::lyrics::LyricLine>>,
}

#[derive(Clone, Copy)]
struct SweepDraw {
    scale: f32,
    draw_scale: f32,
    blur_mix: f32,
    edge: f32,
    position_ms: f32,
    lift_on: bool,
    playing: bool,
}

#[derive(Clone, Copy)]
struct PacedFill {
    span_ms: f32,
    lead: f32,
    main_last: bool,
}

#[derive(Clone, Copy)]
enum SpriteFill<'a> {
    Timed(Option<&'a navia_core::lyrics::LyricLine>),
    Paced(PacedFill),
}

#[allow(clippy::too_many_arguments)]
fn lit_sprite(sprite: &LineSprite, text: &str, d: SweepDraw, sweep: f32, fill: SpriteFill, held: Option<f32>, wave: Option<(f32, f32)>, tint: Option<&DuetGlow>, font_device: f32, animating: &mut bool) -> Vec<gpui::Div> {
    let SweepDraw { scale, draw_scale, blur_mix, edge, .. } = d;
    let to_logical = |device: f32| px(device * draw_scale / scale);
    let (draw_w, draw_h, pad) = (to_logical(sprite.width), to_logical(sprite.height), to_logical(sprite.padding));
    let image = |level: usize, alpha: f32| sprite_image(sprite.levels[level].clone(), -pad, -pad, draw_w, draw_h, alpha * edge);
    let mut out: Vec<gpui::Div> = Vec::new();
    let timed = match fill {
        SpriteFill::Timed(timed) => timed,
        SpriteFill::Paced(_) => None,
    };
    let sharp = 1.0 - blur_mix;
    let w = f32::from(draw_w);
    let h = f32::from(draw_h);
    let p = f32::from(pad);
    let snap = |x: f32| (x * scale).round() / scale;
    let rows = &sprite.rows;
    let row_y = |r: usize| {
        let row = &rows[r];
        (snap(if r == 0 { 0.0 } else { p + f32::from(to_logical(row.top)) }), snap(if r + 1 == rows.len() { h } else { p + f32::from(to_logical(row.top + row.height)) }))
    };
    let fills: Vec<Vec<(f32, f32, f32)>> = row_fills(rows, text, sweep, !matches!(fill, SpriteFill::Paced(_)))
        .iter()
        .map(|fill| fill.pieces(LYRIC_SWEEP_STEP_PX / draw_scale).into_iter().map(|(a, b, lit)| (snap(p + a * draw_scale / scale), snap(p + b * draw_scale / scale), lit)).collect())
        .collect();
    let letter_images = sprite.letters.as_ref();
    let layers = |wx0: f32, wx1: f32, wy0: f32, wy1: f32, mul: f32, letters: Option<usize>| {
        let mut out: Vec<gpui::Div> = Vec::new();
        let source = match letters.zip(letter_images) {
            Some((k, l)) => (l.images[k].clone(), to_logical(l.x0), to_logical(l.width)),
            None => (sprite.levels[0].clone(), px(0.0), draw_w),
        };
        if letters.is_none() && blur_mix > 0.02 {
            out.push(image(1, blur_mix * mul));
        }
        let (x_lo, x_hi) = (wx0.max(0.0), w.min(wx1));
        for (r, pieces) in fills.iter().enumerate() {
            let (y0, y1) = row_y(r);
            let (y0, y1) = (y0.max(wy0), y1.min(wy1));
            if y1 <= y0 || x_hi <= x_lo {
                continue;
            }
            let mut stretch = |x0: f32, x1: f32, lit: f32| {
                if x1 > x0 {
                    let alpha = (LYRIC_UNSUNG + (1.0 - LYRIC_UNSUNG) * lit) * sharp * edge * mul;
                    out.push(sprite_stretch(source.0.clone(), -pad, source.1, source.2, draw_w, draw_h, Bounds::from_corners(gpui::point(px(x0), px(y0)), gpui::point(px(x1), px(y1))), alpha));
                }
            };
            let mut x = x_lo;
            for &(a, b, lit) in pieces {
                let (a, b) = (a.clamp(x, x_hi), b.clamp(x, x_hi));
                stretch(x, a, 0.0);
                stretch(a, b, lit);
                x = b;
            }
            stretch(x, x_hi, 0.0);
        }
        out
    };
    let lead_ms = motion::LYRIC_WORD_LIFT_LEAD * 1000.0;
    let lift_at = |since_ms: f32| if since_ms <= 0.0 { 0.0 } else { motion::cubic_bezier(motion::LYRIC_WORD_LIFT_EASE, motion::progress(since_ms / 1000.0, motion::LYRIC_WORD_LIFT_TIME)) };
    let words: Vec<(usize, f32, f32, f32)> = match fill {
        _ if !d.lift_on => Vec::new(),
        SpriteFill::Timed(Some(timed)) => timed
            .words
            .iter()
            .filter_map(|word| {
                let lift = lift_at(d.position_ms - word.start_ms as f32 + lead_ms);
                rows.iter().enumerate().find_map(|(r, row)| row.span_of(word.start as usize, word.end as usize).map(|(a, b)| (r, p + f32::from(to_logical(a)), p + f32::from(to_logical(b)), lift)))
            })
            .collect(),
        SpriteFill::Timed(None) => Vec::new(),
        SpriteFill::Paced(pace) => {
            let total: usize = rows.iter().map(|r| r.glyphs).sum::<usize>().max(1);
            let span_ms = pace.span_ms;
            let mut found = Vec::new();
            let mut from: Option<usize> = None;
            let bytes: Vec<(usize, char)> = text.char_indices().chain(std::iter::once((text.len(), ' '))).collect();
            for &(at, c) in &bytes {
                if c.is_whitespace() {
                    if let Some(start) = from.take() {
                        let mut before = 0;
                        for (r, row) in rows.iter().enumerate() {
                            if let Some((a, b)) = row.span_of(start, at) {
                                let width = (row.x1 - row.x0).max(1.0);
                                let into = if row.rtl { (row.x1 - b) / width } else { (a - row.x0) / width };
                                let word_sweep = (before as f32 + into.clamp(0.0, 1.0) * row.glyphs as f32) / total as f32;
                                let lift = lift_at((pace.lead - word_sweep) * span_ms + lead_ms);
                                found.push((r, p + f32::from(to_logical(a)), p + f32::from(to_logical(b)), lift));
                                break;
                            }
                            before += row.glyphs;
                        }
                    }
                } else if from.is_none() {
                    from = Some(at);
                }
            }
            found
        }
    };
    if words.iter().any(|l| l.3 > 0.0 && l.3 < 1.0) && d.playing {
        *animating = true;
    }
    let rise = word_lift_px(font_device);
    let last_lift = words.last().map_or(0.0, |l| rise * l.3);
    let mut rolling: Vec<(usize, f32, f32, f32)> = Vec::new();
    let mut rolling_word: Option<(usize, f32, f32)> = None;
    if let (Some((since, until)), Some(_)) = (wave, letter_images) {
        let timed_text: String = timed.map(|l| l.text.clone()).unwrap_or_default();
        let (start, end) = last_word(&timed_text);
        if let (Some((r, boxes)), Some((wa, wb))) = (wave_letters(&timed_text, start, end).and_then(|l| letter_boxes(rows, &l)), rows.iter().find_map(|row| row.span_of(start, end))) {
            let (la, lb) = (p + f32::from(to_logical(wa)), p + f32::from(to_logical(wb)));
            let base = words.iter().filter(|e| e.0 == r && e.1 < lb && e.2 > la).map(|e| rise * e.3).fold(0.0, f32::max);
            rolling_word = Some((r, la, lb));
            let room = rows[r].height * 0.5;
            let mut order: Vec<(usize, (f32, f32))> = boxes.into_iter().enumerate().collect();
            order.sort_by(|a, b| a.1.0.total_cmp(&b.1.0));
            let middle = |j: usize| (order[j].1.0 + order[j].1.1) / 2.0;
            for (j, &(k, (x0, x1))) in order.iter().enumerate() {
                let left = if j == 0 { x0.min(wa) - room } else { middle(j - 1) };
                let right = if j + 1 == order.len() { x1.max(wb) + room } else { middle(j + 1) };
                rolling.push((k, left, right, base + font_device * motion::lyric_wave(k, since, until)));
            }
        }
    }
    let moving = |div: gpui::Div, up: f32| if up == 0.0 { div } else { div.paint_offset(gpui::point(px(0.0), px(-up / scale))) };
    if words.iter().all(|l| l.3 <= 0.0) && rolling.is_empty() {
        out.extend(layers(0.0, w, 0.0, h, 1.0, None));
    } else {
        let window = |x0: f32, x1: f32, y0: f32, y1: f32, up: f32, letters: Option<usize>| {
            let (x0, x1) = (snap(x0), snap(x1));
            moving(
                div().absolute().left(-pad + px(x0)).top(-pad + px(y0)).w(px((x1 - x0).max(0.0))).h(px((y1 - y0).max(0.0))).overflow_hidden().child(
                    div().absolute().left(px(-x0) + pad).top(px(-y0) + pad).children(layers(x0, x1, y0, y1, 1.0, letters)),
                ),
                up,
            )
        };
        for r in 0..rows.len() {
            let (y0, y1) = row_y(r);
            let mut on_row: Vec<(f32, f32, f32)> = words.iter().filter(|l| l.0 == r).map(|l| (l.1, l.2, rise * l.3)).collect();
            on_row.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut x = 0.0;
            for (j, &(a, b, up)) in on_row.iter().enumerate() {
                let right = on_row.get(j + 1).map_or(w, |n| (b + n.0) / 2.0);
                if !rolling_word.is_some_and(|(wr, la, lb)| wr == r && a < lb && b > la) {
                    out.push(window(x, right, y0, y1, up, None));
                }
                x = right;
            }
            if on_row.is_empty() {
                out.push(window(0.0, w, y0, y1, 0.0, None));
            }
            if rolling_word.is_some_and(|(wr, _, _)| wr == r) {
                for &(k, left, right, up) in &rolling {
                    out.push(window(p + f32::from(to_logical(left)), p + f32::from(to_logical(right)), y0, y1, up, Some(k % 2)));
                }
            }
        }
    }
    let mut halo: Vec<gpui::Div> = Vec::new();
    if let Some(g) = held.filter(|&g| g > 0.0) {
        let alpha = g * sharp * edge;
        match letter_images.filter(|_| !rolling.is_empty()) {
            None => {
                if let Some(glow) = sprite.glow.as_ref() {
                    let image = tint.and_then(|t| t.word.clone()).unwrap_or_else(|| glow.image.clone());
                    halo.push(moving(sprite_image(image, -pad + to_logical(glow.x0), -pad, to_logical(glow.width), draw_h, alpha), last_lift));
                }
            }
            Some(letters) => {
                for &(k, left, right, up) in &rolling {
                    let (x0, x1) = (p + f32::from(to_logical(left)), p + f32::from(to_logical(right)));
                    halo.push(moving(
                        div().absolute().left(-pad + px(x0)).top(-pad).w(px(x1 - x0)).h(draw_h).overflow_hidden().child(
                            crate::ui::image(tint.and_then(|t| t.letters.as_ref()).map_or_else(|| letters.glows[k % 2].clone(), |l| l[k % 2].clone())).absolute().left(px(-x0) + to_logical(letters.x0)).top(px(0.0)).w(to_logical(letters.width)).h(draw_h).opacity(alpha),
                        ),
                        up,
                    ));
                }
            }
        }
    }
    halo.append(&mut out);
    halo
}

fn gap_device(key: &LyricKey) -> f32 {
    key.gap_px_x100 as f32 / 100.0
}

/// the width of a fade's strips in device pixels.
const LYRIC_SWEEP_STEP_PX: f32 = 2.0;
/// GPUI has no masks, so the top fade is drawn in bands this many device pixels tall.
const LYRIC_PEEK_BAND_PX: f32 = 1.0;
/// how near the half pixel a banded line may be painted, in device pixels.
const LYRIC_BAND_CLEAR: f32 = 1.0 / 32.0;

/// a banded line's paint offset in device pixels, kept off the half pixel: there the edge two bands share runs through a
/// row's pixel centers, and both would draw that row.
fn band_offset(down: f32) -> f32 {
    let into = down.rem_euclid(1.0);
    if (into - 0.5).abs() < LYRIC_BAND_CLEAR { down - into + 0.5 - LYRIC_BAND_CLEAR } else { down }
}

/// the sprite box at (`at`, `at`) with `image` drawn `x`..`x + w` across it, shown only in `clip` (sprite box
/// coordinates, on whole device pixels). painted from the box's own origin rather than laid out per stretch, so
/// stretches side by side all place the image on the same pixels and their clips meet with no column drawn twice.
fn sprite_stretch(image: Arc<RenderImage>, at: Pixels, x: Pixels, w: Pixels, box_w: Pixels, h: Pixels, clip: Bounds<Pixels>, alpha: f32) -> gpui::Div {
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut gpui::Window, _: &mut gpui::App| {
        let scale = window.scale_factor();
        let device = |v: Pixels| px((f32::from(v) * scale).round() / scale);
        let origin = gpui::point(device(bounds.origin.x), device(bounds.origin.y));
        let mask = stretch_mask(origin, clip, scale);
        let frame = Bounds::new(origin + gpui::point(x, px(0.0)), gpui::size(w, h));
        let placed = gpui::ObjectFit::Cover.get_bounds(frame, image.size(0));
        window.with_content_mask(Some(gpui::ContentMask { bounds: mask }), |window| {
            let _ = window.paint_image(frame, placed, gpui::Corners::default(), image.clone(), 0, false);
        });
    };
    div().absolute().left(at).top(at).w(box_w).h(h).opacity(alpha).child(gpui::canvas(|_, _, _| {}, paint).absolute().inset_0())
}

/// `clip` moved to `origin`, a hair inside each edge: a mask covers any device pixel its edge touches.
fn stretch_mask(origin: gpui::Point<Pixels>, clip: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let hair = px(0.01 / scale);
    Bounds::from_corners(origin + clip.origin + gpui::point(hair, hair), origin + clip.bottom_right() - gpui::point(hair, hair))
}

fn soft_line(content: gpui::Div, sigma: f32, reach: Pixels, below: Pixels) -> gpui::Div {
    if sigma <= 0.0 {
        return content;
    }
    div().absolute().left(-reach).top(-reach).right(-reach).bottom(-reach - below).blur(px(sigma)).child(div().absolute().left(reach).top(reach).right(reach).bottom(reach + below).child(content))
}

fn sprite_image(image: Arc<RenderImage>, left: Pixels, top: Pixels, w: Pixels, h: Pixels, alpha: f32) -> gpui::Div {
    div().absolute().left(left).top(top).w(w).h(h).child(crate::ui::image(image).size_full().opacity(alpha))
}

/// one gap marker bar where it's painted, in logical pixels from the row's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GapBar {
    index: usize,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    /// 0 to 1.
    lit: f32,
}

/// bar `bar`'s bounce, 0 to 1, `secs` into the song: its own smooth loop, or still under reduced motion.
fn gap_bounce(bar: usize, secs: f32, reduced: bool) -> f32 {
    if reduced {
        return LYRIC_GAP_BAR_STILL;
    }
    let b = bar as f32;
    0.5 + 0.5 * (secs * (LYRIC_GAP_BOUNCE_RATE + b * LYRIC_GAP_BOUNCE_SPREAD) + b * LYRIC_GAP_BOUNCE_PHASE).sin()
}

/// the gap marker's bars on a row `row_h` tall at type size `font`: bounced, lit left to right by `fill`, pulled to
/// full height and lit by `swell`, sized by `scale` from the row's left and grown in by `vis`; fractional throughout.
#[allow(clippy::too_many_arguments)]
fn gap_bars(font: f32, row_h: f32, secs: f32, fill: f32, swell: f32, scale: f32, vis: f32, reduced: bool) -> [GapBar; LYRIC_GAP_BARS] {
    let smooth = motion::smoothstep;
    let (width, gap) = (font * LYRIC_GAP_WIDTH * scale, font * LYRIC_GAP_BAR_GAP * scale);
    let (low, high) = (font * LYRIC_GAP_BAR_MIN * scale, font * LYRIC_GAP_HEIGHT * scale);
    std::array::from_fn(|index| {
        let bounce = gap_bounce(index, secs, reduced);
        let level = bounce + (1.0 - bounce) * swell * swell;
        let height = ((low + level * (high - low)) * vis).max(0.0);
        let lit = smooth(fill * LYRIC_GAP_BARS as f32 - index as f32).max(swell);
        GapBar { index, left: index as f32 * (width + gap), top: (row_h - height) / 2.0, width, height, lit }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::into_render_image;

    fn key() -> LyricKey {
        LyricKey { song: "song".into(), font_px_x100: 2400, wrap_px: 600, css_scale_x1000: 1000, gap_px_x100: 2000, split: true, second: None, revision: 0, large: false }
    }

    fn sprite() -> LineSprite {
        let image = || into_render_image(image::RgbaImage::new(2, 2));
        LineSprite { levels: vec![image(), image()], width: 2.0, height: 2.0, padding: 0.0, glow: Some(crate::lyrics::WordGlow { image: image(), halo: Arc::new(image::GrayImage::new(2, 2)), x0: 0.0, width: 2.0 }), rows: Vec::new(), letters: None, x: 0.0, backing: None, second: None }
    }

    /// as before the window is hidden.
    fn laid_out() -> LyricsState {
        let mut state = LyricsState { requested: Some(key()), wanted: Some(key()), ..Default::default() };
        state.set = Some(LyricSet { key: key(), layout: LyricLayout { heights: vec![10.0, 10.0], backing_heights: vec![0.0, 0.0], second_heights: vec![0.0, 0.0] }, sprites: vec![Some(sprite()), None], tops: vec![0.0, 20.0], total: 40.0 });
        state
    }

    #[test]
    fn row_dims_ease_from_where_they_were() {
        let at = |dim: &mut RowDim, start: Instant, ms: u64| dim.at(start + Duration::from_millis(ms));
        let start = Instant::now();
        let mut dim = RowDim::default();
        dim.aim(0.39, 2.1, false, true, start);
        assert_eq!(at(&mut dim, start, 0), (0.39, 2.1, false));
        dim.aim(1.0, 0.0, false, true, start);
        let (opacity, blur, moving) = at(&mut dim, start, 0);
        assert!((opacity - 0.39).abs() < 1e-6 && (blur - 2.1).abs() < 1e-6 && moving);
        let (half, _, _) = at(&mut dim, start, 170);
        let expected = 1.0 - 0.61 * (1.0 - motion::cubic_bezier(motion::EASE_OUT, 0.5));
        assert!((half - expected).abs() < 1e-4, "{half} vs {expected}");
        let turn = start + Duration::from_millis(170);
        dim.aim(0.39, 2.1, false, true, turn);
        let (back, _, _) = dim.at(turn);
        assert!((back - half).abs() < 1e-5);
        assert_eq!(at(&mut dim, start, 170 + 340), (0.39, 2.1, false));
    }

    #[test]
    fn gap_bars_bounce_on_their_own_loops() {
        for k in 0..50 {
            let secs = k as f32 * 0.37;
            for bar in 0..LYRIC_GAP_BARS {
                let b = bar as f32;
                let expected = 0.5 + 0.5 * (secs * (2.1 + b * 0.37) + b * 1.9).sin();
                assert!((gap_bounce(bar, secs, false) - expected).abs() < 1e-6);
                assert_eq!(gap_bounce(bar, secs, true), LYRIC_GAP_BAR_STILL);
            }
        }
    }

    /// sampled at 200 frames a second the heights move by small fractional steps, never a whole pixel at a time.
    #[test]
    fn gap_bars_move_smoothly() {
        let (font, row) = (40.0, 52.0);
        let mut last = gap_bars(font, row, 0.0, 0.0, 0.0, 1.0, 1.0, false);
        let mut fractional = 0;
        for k in 1..=600 {
            let secs = k as f32 / 200.0;
            let bars = gap_bars(font, row, secs, 0.5, 0.0, 1.0, 1.0, false);
            for (now, before) in bars.iter().zip(&last) {
                assert!((now.height - before.height).abs() < 0.5, "frame {k}: {} -> {}", before.height, now.height);
                assert!((now.top + now.height / 2.0 - row / 2.0).abs() < 1e-4);
                if now.height.fract().abs() > 1e-3 {
                    fractional += 1;
                }
            }
            last = bars;
        }
        assert!(fractional > 2000);
    }

    #[test]
    fn gap_bars_grow_from_the_left_and_hold_still_reduced() {
        let rest = gap_bars(40.0, 52.0, 3.0, 1.0, 0.0, 1.0, 1.0, true);
        let swollen = gap_bars(40.0, 52.0, 9.0, 1.0, 0.0, 1.3, 1.0, true);
        assert_eq!(rest[0].left, 0.0);
        assert_eq!(swollen[0].left, 0.0);
        for (a, b) in rest.iter().zip(&swollen) {
            assert!((b.width - a.width * 1.3).abs() < 1e-4 && (b.left - a.left * 1.3).abs() < 1e-3 && (b.height - a.height * 1.3).abs() < 1e-3);
        }
        assert!(rest.iter().all(|b| (b.height - rest[0].height).abs() < 1e-6));
        let lit = gap_bars(40.0, 52.0, 3.0, 0.5, 0.0, 1.0, 1.0, false).map(|b| b.lit);
        assert!(lit.windows(2).all(|w| w[0] >= w[1]) && lit[0] == 1.0 && lit[3] == 0.0);
    }

    #[test]
    fn drawn_lyrics_are_not_asked_for_again() {
        assert!(!laid_out().needs_request(&key()));
    }

    /// Minimizing and restoring must not leave the lyrics panel empty. When the sprites go, the request record must go
    /// too, or the panel never asks again.
    #[test]
    fn released_lyrics_are_asked_for_again() {
        let mut state = laid_out();
        let generation = state.generation;
        let images = state.release();
        assert_eq!(images.len(), 3, "both levels and the glow of the one drawn line");
        assert!(state.set.is_none() && state.garbage.is_empty());
        assert!(state.needs_request(&key()));
        assert_ne!(state.generation, generation, "a debounced request from before is dropped");
    }

    #[test]
    fn a_banded_line_never_rests_on_the_half_pixel() {
        for step in -4000..4000 {
            let down = step as f32 / 1000.0;
            let at = super::band_offset(down);
            assert!((at - down).abs() <= 2.0 * super::LYRIC_BAND_CLEAR, "{down} moved to {at}");
            assert!((at.rem_euclid(1.0) - 0.5).abs() >= super::LYRIC_BAND_CLEAR * 0.99, "{down} painted at {at}");
        }
        assert_eq!((super::band_offset(0.0), super::band_offset(0.25)), (0.0, 0.25));
    }

    /// a fade's stretches side by side cover each device pixel once, at any scale and wherever the line sits.
    #[test]
    fn stretches_meet_on_device_pixels() {
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0, 2.25] {
            for origin_device in [0.0_f32, 151.0, 151.5, 377.333, 1023.75] {
                let device = |v: f32| (v * scale).round() / scale;
                let origin = gpui::point(px(device(origin_device / scale)), px(device(40.0 / scale)));
                // stretches 1 to 3 device pixels wide, as the fade's strips snap
                let mut edges = vec![0.0_f32];
                for k in 0..120 {
                    edges.push(edges[k] + (1 + k % 3) as f32);
                }
                let covered: Vec<(f32, f32)> = edges
                    .windows(2)
                    .map(|e| {
                        let clip = Bounds::from_corners(gpui::point(px(e[0] / scale), px(0.0)), gpui::point(px(e[1] / scale), px(30.0 / scale)));
                        let mask = stretch_mask(origin, clip, scale);
                        ((f32::from(mask.left()) * scale).floor(), (f32::from(mask.right()) * scale).ceil())
                    })
                    .collect();
                for (k, pair) in covered.windows(2).enumerate() {
                    assert_eq!(pair[0].1, pair[1].0, "scale {scale} origin {origin_device}: stretch {k} overlaps or leaves a gap");
                }
                for (k, &(l, r)) in covered.iter().enumerate() {
                    assert_eq!(r - l, edges[k + 1] - edges[k], "scale {scale} origin {origin_device}: stretch {k} width");
                }
            }
        }
    }
}
