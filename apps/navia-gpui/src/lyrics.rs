//! Blur-by-distance lyrics. GPUI can't blur an element's content, so text is rasterized and
//! blurred here, one sprite per line per blur level, on a background thread and cached.

use std::sync::{Arc, Condvar, Mutex};

use cosmic_text::{Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap};
use futures::channel::mpsc::UnboundedSender;
use gpui::{RenderImage, SharedString};
use image::{GrayImage, RgbaImage, imageops};
use navia_core::lyrics::EVERY_VOICE;

use crate::art::{ArtEvent, into_render_image};

/// Blur levels: 0 is sharp, then one per line of distance from the current line.
pub const BLUR_LEVELS: usize = 6;
/// Levels from this one up are stored at half resolution. The GPU scales them up and the blur hides it.
const HALF_RES_FROM: usize = 1;

pub fn blur_css(level: usize) -> f32 {
    use crate::theme::size::{LYRIC_BLUR_MAX, LYRIC_BLUR_NEAR, LYRIC_BLUR_STEP};
    if level == 0 { 0.0 } else { (LYRIC_BLUR_NEAR + LYRIC_BLUR_STEP * level as f32).min(LYRIC_BLUR_MAX) }
}

/// A text line's identity. The text stays the same and only its layout varies.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LyricKey {
    pub song: SharedString,
    /// Device pixels, scaled to integers so keys compare exactly.
    pub font_px_x100: u32,
    pub wrap_px: u32,
    /// Device pixels per logical pixel.
    pub css_scale_x1000: u32,
    pub gap_px_x100: u32,
    /// bracketed parts moved under their lines or left as written.
    pub split: bool,
    pub second: Option<crate::model::LyricLayer>,
    pub revision: u32,
    pub large: bool,
}

impl LyricKey {
    pub fn font_px(&self) -> f32 {
        self.font_px_x100 as f32 / 100.0
    }
}

#[derive(Clone)]
pub struct LineSprite {
    pub levels: Vec<Arc<RenderImage>>,
    /// Full sprite size, including the padding the blur spreads into, in device pixels.
    pub width: f32,
    pub height: f32,
    pub padding: f32,
    pub glow: Option<WordGlow>,
    /// The wrapped text's visual lines, top to bottom, so the sweep can fill them one at a time.
    pub rows: Vec<SweepRow>,
    /// the last word's letters drawn on their own, for a line with the server's word timing whose last word can roll.
    pub letters: Option<RollingLetters>,
    pub x: f32,
    pub backing: Option<Box<LineSprite>>,
    pub second: Option<Box<LineSprite>>,
}

impl LineSprite {
    fn read_as(&mut self, rtl: bool) {
        for row in &mut self.rows {
            row.rtl = rtl;
        }
    }
}

/// a halo over the sprite's columns `x0..x0 + width` at its full height (device pixels).
#[derive(Clone)]
pub struct WordGlow {
    pub image: Arc<RenderImage>,
    pub halo: Arc<GrayImage>,
    pub x0: f32,
    pub width: f32,
}

/// the rolling word's even and odd letters in two images each, so a letter reaching over its neighbor (a kerned
/// pair) is drawn whole: sharp ones and their halos, both over the sprite's columns `x0..x0 + width` at its full
/// height (device pixels).
#[derive(Clone)]
pub struct RollingLetters {
    pub images: [Arc<RenderImage>; 2],
    pub glows: [Arc<RenderImage>; 2],
    pub halos: [Arc<GrayImage>; 2],
    pub x0: f32,
    pub width: f32,
}

/// One visual line of a wrapped lyric, in device pixels from the text's origin (inside the padding).
#[derive(Clone, Debug, PartialEq)]
pub struct SweepRow {
    pub top: f32,
    pub height: f32,
    pub x0: f32,
    pub x1: f32,
    pub rtl: bool,
    pub glyphs: usize,
    /// each glyph's bytes in the lyric's text and its left and right edge, for lighting one timed word.
    pub spans: Vec<GlyphSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphSpan {
    pub start: usize,
    pub end: usize,
    pub x0: f32,
    pub x1: f32,
    pub rtl: bool,
}

impl SweepRow {
    /// where the glyphs of the text's bytes `start..end` sit on this row, if any do.
    pub fn span_of(&self, start: usize, end: usize) -> Option<(f32, f32)> {
        self.spans.iter().filter(|g| g.start < end && g.end > start).fold(None, |acc, g| Some(acc.map_or((g.x0, g.x1), |(a, b): (f32, f32)| (a.min(g.x0), b.max(g.x1)))))
    }
}

/// scripts whose letters join, stack or reorder when shaped (Arabic, Syriac, N'Ko, Indic, Southeast Asian, Tibetan,
/// Mongolian and the joiners), so their letters can't be moved one by one.
pub const JOINED_SCRIPTS: [(u32, u32); 13] = [
    (0x0600, 0x08FF),
    (0x0900, 0x0DFF),
    (0x0E00, 0x0FFF),
    (0x1000, 0x109F),
    (0x1780, 0x18AF),
    (0x1A00, 0x1AAF),
    (0x1B00, 0x1BFF),
    (0x200C, 0x200D),
    (0xA840, 0xA87F),
    (0xA980, 0xA9DF),
    (0xFB50, 0xFDFF),
    (0xFE70, 0xFEFF),
    (0x10D00, 0x11FFF),
];

/// the byte range of the text's last word, trailing spaces left out.
pub fn last_word(text: &str) -> (usize, usize) {
    let end = text.trim_end().len();
    let start = text[..end].char_indices().filter(|(_, c)| c.is_whitespace()).last().map_or(0, |(k, c)| k + c.len_utf8());
    (start, end)
}

/// each letter (grapheme cluster) of `text[start..end]` as a byte range, when every one can move by itself: a single
/// character outside the joined scripts. combining sequences and joined scripts keep the word whole.
pub fn wave_letters(text: &str, start: usize, end: usize) -> Option<Vec<(usize, usize)>> {
    use unicode_segmentation::UnicodeSegmentation;
    let word = text.get(start..end).filter(|w| !w.is_empty())?;
    let joined = |c: char| JOINED_SCRIPTS.iter().any(|&(a, b)| (a..=b).contains(&(c as u32)));
    word.grapheme_indices(true)
        .map(|(at, g)| {
            let mut chars = g.chars();
            let c = chars.next()?;
            (chars.next().is_none() && !joined(c)).then_some((start + at, start + at + g.len()))
        })
        .collect()
}

/// where each letter sits: its row and left and right edges, in reading order. none unless they're all on one row and
/// each has glyphs of its own, so a ligature or a wrapped word stays whole.
pub fn letter_boxes(rows: &[SweepRow], letters: &[(usize, usize)]) -> Option<(usize, Vec<(f32, f32)>)> {
    let (first, last) = (letters.first()?, letters.last()?);
    let row = rows.iter().position(|r| r.span_of(first.0, first.1).is_some())?;
    rows[row].span_of(last.0, last.1)?;
    let boxes: Vec<(f32, f32)> = letters.iter().map(|&(a, b)| rows[row].span_of(a, b)).collect::<Option<_>>()?;
    let mut sorted = boxes.clone();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    sorted.windows(2).all(|w| w[0].1 <= w[1].0 + 0.5).then_some((row, boxes))
}

/// How much of each row is lit at `progress`, from 0 to 1 over the whole lyric.
pub fn row_fractions(rows: &[SweepRow], progress: f32) -> Vec<f32> {
    let total: usize = rows.iter().map(|r| r.glyphs).sum();
    let mut filled = progress.clamp(0.0, 1.0) * total.max(1) as f32;
    rows.iter()
        .map(|r| {
            let f = if r.glyphs == 0 { 1.0 } else { (filled / r.glyphs as f32).clamp(0.0, 1.0) };
            filled -= r.glyphs as f32;
            f
        })
        .collect()
}

/// a share of the row: the soft edge of a fill without word timing.
pub const LYRIC_SWEEP_SOFT: f32 = 0.14;
/// a share of the row's height: the soft edge inside a timed word, about a syllable.
pub const LYRIC_WORD_SOFT: f32 = 0.8;
/// past any row, in device pixels.
const FAR: f32 = 1.0e6;

#[derive(Clone, Debug, PartialEq)]
pub struct RowFill {
    pub rtl: bool,
    pub from: f32,
    pub full_to: f32,
    pub edge: f32,
    pub soft: f32,
    pub stop: f32,
    pub also: Vec<(f32, f32)>,
}

impl RowFill {
    const LIT: Self = Self { rtl: false, from: -FAR, full_to: FAR, edge: FAR, soft: 1.0, stop: FAR, also: Vec::new() };
    const UNLIT: Self = Self { rtl: false, from: -FAR, full_to: -FAR, edge: -FAR, soft: 1.0, stop: -FAR, also: Vec::new() };

    /// the lit stretches as (left, right, 0 to 1) in `x`, left to right, the fade in strips about `step` wide.
    pub fn pieces(&self, step: f32) -> Vec<(f32, f32, f32)> {
        let full_end = self.full_to.max((self.edge - self.soft).min(self.stop)).min(FAR);
        let mut out = Vec::new();
        if full_end > self.from {
            out.push((self.from, full_end, 1.0));
        }
        let (r0, r1) = (full_end.max(self.from), self.edge.min(self.stop).min(FAR));
        if r1 > r0 {
            let n = ((r1 - r0) / step.max(0.01)).ceil().clamp(1.0, LYRIC_SWEEP_STEPS_MAX as f32) as usize;
            for k in 0..n {
                let (a, b) = (r0 + (r1 - r0) * k as f32 / n as f32, r0 + (r1 - r0) * (k + 1) as f32 / n as f32);
                let lit = ((self.edge - (a + b) / 2.0) / self.soft).clamp(0.0, 1.0);
                if lit > 0.0 {
                    out.push((a, b, lit));
                }
            }
        }
        if self.rtl {
            out = out.into_iter().rev().map(|(a, b, lit)| (-b, -a, lit)).collect();
        }
        if !self.also.is_empty() {
            out.extend(self.also.iter().map(|&(a, b)| (a, b, 1.0)));
            out.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        out
    }
}

/// the most steps a sweep's fade is drawn in, so a long fade can't cost hundreds of strips.
pub const LYRIC_SWEEP_STEPS_MAX: usize = 40;

pub fn lit_share(timed: Option<f32>) -> f32 {
    timed.unwrap_or(1.0)
}

pub fn sung_end_ms(line: &crate::model::LyricLine) -> Option<f32> {
    [&line.timed, &line.backing_timed].into_iter().flatten().flat_map(|t| t.words.iter()).map(|w| w.end_ms.unwrap_or(w.start_ms).max(w.start_ms) as f32).reduce(f32::max)
}

pub fn held_until(lines: &[crate::model::LyricLine], i: usize) -> Option<f32> {
    let end = sung_end_ms(lines.get(i)?)?;
    let next = lines.get(i + 1)?.start_ms as f32;
    (end - next >= crate::theme::motion::LYRIC_OVERLAP_MIN * 1000.0).then_some(end)
}

fn paced_chars(l: &crate::model::LyricLine) -> usize {
    let text = if l.text.is_empty() { l.backing.as_ref().map_or("", |b| b.as_ref()) } else { l.text.as_ref() };
    navia_core::lyrics::LyricLine::plain(None, text.to_string())
        .parts()
        .map_or_else(|| text.chars().count(), |p| if p.main.text.is_empty() { p.backing.text.chars().count() } else { p.main.text.chars().count() })
}

fn blank(l: &crate::model::LyricLine) -> bool {
    l.text.trim().is_empty() && l.backing.as_ref().is_none_or(|b| b.trim().is_empty())
}

pub fn fill_ms(l: &crate::model::LyricLine, next: f32, paced: bool) -> f32 {
    use crate::theme::size::{LYRIC_FILL_PACE, LYRIC_LINE_MAX};
    let start = l.start_ms as f32;
    match timed_words(l).map(|w| w.start_ms).max() {
        Some(last) => (last as f32 - start).min(next - start).max(0.0),
        None if paced => {
            let pace = paced_chars(l) as f32 / LYRIC_FILL_PACE * 1000.0;
            pace.min(next - start).min(LYRIC_LINE_MAX * 1000.0).min(l.end_ms.map_or(f32::MAX, |e| e as f32 - start))
        }
        None => 0.0,
    }
}

pub fn leave_ms(lines: &[crate::model::LyricLine], i: usize, paced: bool) -> Option<f32> {
    let next = lines.get(i + 1)?.start_ms as f32;
    let l = lines.get(i)?;
    let lead = next - crate::theme::motion::LYRIC_MOVE_LEAD * 1000.0;
    Some(if blank(l) { lead } else { lead.max(l.start_ms as f32 + fill_ms(l, next, paced)) })
}

fn singing_end_ms(l: &crate::model::LyricLine) -> Option<u32> {
    let words = l.timed.as_ref().map(|t| t.words.as_slice()).unwrap_or_default();
    let word_end = words.last().and_then(|w| w.end_ms);
    match (l.end_ms, word_end) {
        (None, w) => w,
        (Some(end), Some(w)) => Some(end.max(w)),
        (Some(end), None) if words.last().is_some_and(|w| w.start_ms >= end) => None,
        (Some(end), None) => Some(end),
    }
}

pub fn focus_line(lines: &[crate::model::LyricLine], shown: usize, ms: f32) -> usize {
    (0..shown).find(|&k| held_until(lines, k).is_some_and(|end| end > ms)).unwrap_or(shown)
}

pub fn co_lit_lines(lines: &[crate::model::LyricLine], focus: usize, shown: usize, ms: f32) -> Vec<usize> {
    (focus + 1..=shown).filter(|&i| lines.get(i).and_then(sung_end_ms).map_or(i == shown, |end| ms < end)).collect()
}

fn timed_words(line: &crate::model::LyricLine) -> impl Iterator<Item = &navia_core::lyrics::LyricWord> {
    [&line.timed, &line.backing_timed].into_iter().flatten().flat_map(|t| t.words.iter())
}

pub fn singers(lines: &[crate::model::LyricLine]) -> u32 {
    1 + lines.iter().flat_map(timed_words).map(|w| w.voice).filter(|&v| v != EVERY_VOICE).max().unwrap_or(0)
}

pub fn is_duet(lines: &[crate::model::LyricLine]) -> bool {
    let mut voices = lines.iter().flat_map(timed_words).map(|w| w.voice).filter(|&v| v != EVERY_VOICE);
    voices.next().is_some_and(|first| voices.any(|v| v != first))
}

pub fn singing(lines: &[crate::model::LyricLine], lit: &[usize], ms: f32, singers: u32) -> Vec<u32> {
    let mut out: Vec<u32> = lit
        .iter()
        .filter_map(|&i| lines.get(i))
        .filter_map(|l| timed_words(l).filter(|w| w.start_ms as f32 <= ms).max_by_key(|w| w.start_ms).map(|w| w.voice))
        .flat_map(|v| if v == EVERY_VOICE { 0..singers } else { v..v + 1 })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

pub fn row_fills(rows: &[SweepRow], text: &str, progress: f32, timed: bool) -> Vec<RowFill> {
    if !timed {
        return rows
            .iter()
            .zip(row_fractions(rows, progress))
            .map(|(row, f)| {
                let (ua, ub) = if row.rtl { (-row.x1, -row.x0) } else { (row.x0, row.x1) };
                let soft = ((ub - ua) * LYRIC_SWEEP_SOFT).max(1.0);
                let cut = ua + f * (ub - ua);
                match f {
                    f if f <= 0.0 => RowFill { rtl: row.rtl, ..RowFill::UNLIT },
                    f if f >= 1.0 => RowFill { rtl: row.rtl, ..RowFill::LIT },
                    _ => RowFill { rtl: row.rtl, full_to: cut, edge: cut + soft, soft, stop: FAR, ..RowFill::UNLIT },
                }
            })
            .collect();
    }
    let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let at = progress.clamp(0.0, 1.0) * starts.len() as f32;
    let char_of = |byte: usize| starts.partition_point(|&b| b < byte);
    rows.iter().map(|row| timed_row_fill(row, at, &char_of)).collect()
}

struct SweepRun {
    rtl: bool,
    glyphs: Vec<GlyphSpan>,
}

fn sweep_runs(row: &SweepRow) -> Vec<SweepRun> {
    if row.spans.iter().all(|g| g.rtl == row.spans[0].rtl) {
        return vec![SweepRun { rtl: row.rtl, glyphs: row.spans.clone() }];
    }
    let mut glyphs = row.spans.clone();
    glyphs.sort_by(|a, b| (a.x0 + a.x1).total_cmp(&(b.x0 + b.x1)));
    let mut runs: Vec<SweepRun> = Vec::new();
    for g in glyphs {
        match runs.last_mut() {
            Some(run) if run.rtl == g.rtl => run.glyphs.push(g),
            _ => runs.push(SweepRun { rtl: g.rtl, glyphs: vec![g] }),
        }
    }
    runs
}

fn timed_row_fill(row: &SweepRow, at: f32, char_of: &impl Fn(usize) -> usize) -> RowFill {
    if row.spans.is_empty() {
        return RowFill { rtl: row.rtl, ..RowFill::LIT };
    }
    let soft = (row.height * LYRIC_WORD_SOFT).max(1.0);
    let runs = sweep_runs(row);
    let extent = |run: &SweepRun| run.glyphs.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), g| (l.min(g.x0), h.max(g.x1)));
    let chars = |run: &SweepRun| run.glyphs.iter().fold((usize::MAX, 0), |(l, h), g| (l.min(char_of(g.start)), h.max(char_of(g.start) + 1)));
    let region = |r: usize| {
        if runs.len() == 1 {
            return (-FAR, FAR);
        }
        let low = if r == 0 { -FAR } else { (extent(&runs[r - 1]).1 + extent(&runs[r]).0) / 2.0 };
        let high = if r + 1 == runs.len() { FAR } else { (extent(&runs[r]).1 + extent(&runs[r + 1]).0) / 2.0 };
        (low, high.max(low))
    };
    let edge = |run: &SweepRun| {
        let ((low, high), (first, past)) = (extent(run), chars(run));
        if at <= first as f32 {
            return if run.rtl { high + soft } else { low - soft };
        }
        if at >= past as f32 {
            return if run.rtl { low - soft } else { high + soft };
        }
        let char = at.floor() as usize;
        let spans = &run.glyphs;
        let Some(g) = spans.iter().filter(|g| char_of(g.start) <= char).max_by(|a, b| (char_of(a.start), a.x1 - a.x0).partial_cmp(&(char_of(b.start), b.x1 - b.x0)).unwrap_or(std::cmp::Ordering::Equal)) else {
            return if run.rtl { high + soft } else { low - soft };
        };
        let held = char_of(g.start);
        let next = spans.iter().map(|s| char_of(s.start)).filter(|&c| c > held).min().unwrap_or(past);
        let part = (at - held as f32) / (next - held).max(1) as f32;
        if run.rtl { g.x1 - part * (g.x1 - g.x0) } else { g.x0 + part * (g.x1 - g.x0) }
    };
    let mut fill = RowFill { rtl: row.rtl, ..RowFill::UNLIT };
    for (r, run) in runs.iter().enumerate() {
        let (low, high) = region(r);
        let (first, past) = chars(run);
        if at >= past as f32 && runs.len() > 1 {
            fill.also.push((low, high));
        } else if at > first as f32 || runs.len() == 1 {
            let x = edge(run);
            let (from, full_to, stop) = if run.rtl { (-high, -x, -low) } else { (low, x, high) };
            fill = RowFill { rtl: run.rtl, from, full_to, edge: full_to + soft, soft, stop, also: std::mem::take(&mut fill.also) };
        }
    }
    fill
}

fn sweep_rows(buffer: &Buffer) -> Vec<SweepRow> {
    buffer
        .layout_runs()
        .map(|run| {
            let x0 = run.glyphs.iter().map(|g| g.x).fold(f32::INFINITY, f32::min);
            let x1 = run.glyphs.iter().map(|g| g.x + g.w).fold(f32::NEG_INFINITY, f32::max);
            let (x0, x1) = if run.glyphs.is_empty() { (0.0, 0.0) } else { (x0, x1) };
            let spans = run.glyphs.iter().map(|g| GlyphSpan { start: g.start, end: g.end, x0: g.x, x1: g.x + g.w, rtl: g.level.is_rtl() }).collect();
            SweepRow { top: run.line_top, height: run.line_height, x0, x1, rtl: run.rtl, glyphs: run.glyphs.len(), spans }
        })
        .collect()
}

pub struct LyricLayout {
    /// Height of each line's text in device pixels, known before any sprite is ready.
    pub heights: Vec<f32>,
    pub backing_heights: Vec<f32>,
    pub second_heights: Vec<f32>,
}

pub struct LyricJobLine {
    pub text: SharedString,
    pub backing: Option<SharedString>,
    pub rolls: (bool, bool),
    pub right: bool,
    pub rtl: bool,
    pub second: Option<SharedString>,
}

pub struct LyricJob {
    pub key: LyricKey,
    pub lines: Vec<LyricJobLine>,
    /// Lines near this one are rasterized first.
    pub near: usize,
}

struct Slot {
    jobs: Mutex<Vec<LyricJob>>,
    ready: Condvar,
}

impl Slot {
    fn put(&self, job: LyricJob) {
        let mut jobs = self.jobs.lock().unwrap();
        jobs.retain(|j| j.key.large != job.key.large);
        jobs.push(job);
        self.ready.notify_one();
    }

    fn superseded(&self, key: &LyricKey) -> bool {
        self.jobs.lock().unwrap().iter().any(|j| j.key.large == key.large)
    }
}

pub struct LyricRaster {
    slot: Arc<Slot>,
}

impl LyricRaster {
    pub fn start(events: UnboundedSender<ArtEvent>) -> Self {
        let slot = Arc::new(Slot { jobs: Mutex::new(Vec::new()), ready: Condvar::new() });
        let worker = slot.clone();
        std::thread::Builder::new()
            .name("navia-lyrics".into())
            .spawn(move || worker_loop(&worker, &events))
            .expect("spawn lyric worker");
        Self { slot }
    }

    pub fn request(&self, job: LyricJob) {
        self.slot.put(job);
    }
}

fn load_fonts() -> FontSystem {
    let mut fonts = FontSystem::new();
    for bytes in [
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf").as_slice(),
        include_bytes!("../assets/fonts/Inter-Bold.ttf").as_slice(),
    ] {
        fonts.db_mut().load_font_data(bytes.to_vec());
    }
    fonts
}

fn worker_loop(slot: &Slot, events: &UnboundedSender<ArtEvent>) {
    // Loading system fonts is slow and costly, so it waits for the first lyrics.
    let mut fonts: Option<FontSystem> = None;
    let mut cache = SwashCache::new();
    loop {
        let job = {
            let mut guard = slot.jobs.lock().unwrap();
            loop {
                if !guard.is_empty() {
                    break guard.remove(0);
                }
                guard = slot.ready.wait(guard).unwrap();
            }
        };
        run_job(&job, slot, fonts.get_or_insert_with(load_fonts), &mut cache, events);
    }
}

fn line_height(font_px: f32) -> f32 {
    (font_px * crate::theme::size::LYRIC_LINE_HEIGHT).ceil()
}

fn backing_px(key: &LyricKey) -> f32 {
    key.font_px() * crate::theme::size::LYRIC_BACKING_SCALE
}

fn second_px(key: &LyricKey) -> f32 {
    key.font_px() * crate::theme::size::LYRIC_SECOND_SCALE
}

pub fn second_gap(key: &LyricKey) -> f32 {
    (crate::theme::size::LYRIC_SECOND_GAP * key.css_scale_x1000 as f32 / 1000.0).round()
}

fn run_job(job: &LyricJob, slot: &Slot, fonts: &mut FontSystem, cache: &mut SwashCache, events: &UnboundedSender<ArtEvent>) {
    let key = &job.key;
    // Shape everything first, since heights decide where every line goes.
    let mut buffers = Vec::with_capacity(job.lines.len());
    let (mut heights, mut backing_heights, mut second_heights) = (Vec::with_capacity(job.lines.len()), Vec::with_capacity(job.lines.len()), Vec::with_capacity(job.lines.len()));
    for line in &job.lines {
        let (buffer, height) = shape(&line.text, key.font_px(), key, line.right, Weight::BOLD, fonts);
        let backing = line.backing.as_ref().filter(|b| !b.is_empty()).map(|b| shape(b, backing_px(key), key, line.right, Weight::BOLD, fonts));
        let second = line.second.as_ref().filter(|s| !s.is_empty()).map(|s| shape(s, second_px(key), key, line.right, Weight::SEMIBOLD, fonts));
        heights.push(height);
        backing_heights.push(backing.as_ref().map_or(0.0, |b| b.1));
        second_heights.push(second.as_ref().map_or(0.0, |s| s.1 + second_gap(key)));
        buffers.push((buffer, backing.map(|b| b.0), second.map(|s| s.0)));
    }
    if events.unbounded_send(ArtEvent::LyricLayout { key: key.clone(), layout: LyricLayout { heights, backing_heights, second_heights } }).is_err() {
        return;
    }
    let started = std::time::Instant::now();
    let mut order: Vec<usize> = (0..job.lines.len()).collect();
    order.sort_by_key(|i| i.abs_diff(job.near));
    for ix in order {
        if slot.superseded(key) {
            return;
        }
        let line = &job.lines[ix];
        let mut sprite = rasterize(&buffers[ix].0, key, key.font_px(), fonts, cache, line.text.as_ref(), line.rolls.0);
        sprite.read_as(line.rtl);
        if let (Some(buffer), Some(text)) = (buffers[ix].1.as_ref(), line.backing.as_ref()) {
            let mut backing = rasterize(buffer, key, backing_px(key), fonts, cache, text.as_ref(), line.rolls.1);
            backing.read_as(line.rtl);
            sprite.backing = Some(Box::new(backing));
        }
        if let (Some(buffer), Some(text)) = (buffers[ix].2.as_ref(), line.second.as_ref()) {
            let mut second = rasterize(buffer, key, second_px(key), fonts, cache, text.as_ref(), false);
            second.read_as(line.rtl);
            sprite.second = Some(Box::new(second));
        }
        if events.unbounded_send(ArtEvent::LyricLine { key: key.clone(), ix, sprite }).is_err() {
            return;
        }
    }
    eprintln!("navia: lyrics rasterized {} lines in {:.0} ms", job.lines.len(), started.elapsed().as_secs_f64() * 1000.0);
}

fn shape(text: &str, font_px: f32, key: &LyricKey, right: bool, weight: Weight, fonts: &mut FontSystem) -> (Buffer, f32) {
    let line_h = line_height(font_px);
    let attrs = Attrs::new().family(Family::Name(crate::assets::FONT_FAMILY)).weight(weight).letter_spacing(-0.01);
    let mut buffer = Buffer::new(fonts, Metrics::new(font_px, line_h));
    {
        let mut b = buffer.borrow_with(fonts);
        b.set_wrap(Wrap::WordOrGlyph);
        b.set_size(Some(key.wrap_px as f32), None);
        b.set_text(text, &attrs, Shaping::Advanced, Some(if right { Align::Right } else { Align::Left }));
        b.shape_until_scroll(false);
    }
    let lines = buffer.layout_runs().count().max(1);
    (buffer, lines as f32 * line_h)
}

pub fn prepare(lines: Vec<crate::model::LyricLine>, split: bool, paced: bool) -> Vec<crate::model::LyricLine> {
    use crate::theme::size::LYRIC_GAP_MIN;
    use std::sync::Arc;
    let synced = lines.first().is_some_and(|l| l.synced);
    let gap_ms = LYRIC_GAP_MIN * 1000.0;
    let gap = |start_ms: u32| crate::model::LyricLine { start_ms, text: SharedString::default(), end_ms: None, synced, timed: None, backing: None, backing_timed: None, voice: 0, backing_first: false, rtl: false, layers: Default::default(), seconds: Vec::new() };
    let mut out: Vec<crate::model::LyricLine> = Vec::with_capacity(lines.len() + 1);
    if synced && lines.first().is_some_and(|l| l.start_ms as f32 >= gap_ms) {
        out.push(gap(0));
    }
    let nexts: Vec<Option<u32>> = lines.iter().skip(1).map(|l| Some(l.start_ms)).chain(std::iter::once(None)).collect();
    let directions = navia_core::lyrics::line_directions(lines.iter().map(|l| l.text.as_ref()));
    for ((mut line, rtl), next) in lines.into_iter().zip(directions).zip(nexts) {
        line.rtl = rtl;
        let ends = next.filter(|_| synced && !blank(&line)).and_then(|next| {
            let filled = (paced && line.timed.is_none()).then(|| line.start_ms as f32 + fill_ms(&line, next as f32, true));
            let end = filled.or_else(|| singing_end_ms(&line).map(|e| e as f32))?;
            (end > line.start_ms as f32 && next as f32 - end >= gap_ms).then_some(end as u32)
        });
        let parts = split.then(|| line.timed.as_deref().map_or_else(|| navia_core::lyrics::LyricLine::plain(None, line.text.to_string()).parts(), |t| t.parts())).flatten();
        if let Some(parts) = parts {
            let timed = |part: navia_core::lyrics::LyricLine| (!part.words.is_empty()).then(|| Arc::new(part));
            line.backing_first = parts.backing_first;
            line.text = parts.main.text.clone().into();
            line.backing = Some(parts.backing.text.clone().into());
            line.timed = timed(parts.main);
            line.backing_timed = timed(parts.backing);
        }
        out.push(line);
        out.extend(ends.map(gap));
    }
    for k in (0..out.len().saturating_sub(1)).rev() {
        if blank(&out[k]) && out[k].timed.is_none() {
            out[k].rtl = out[k + 1].rtl;
        }
    }
    out
}

/// `rolls`: the last word's letters may roll.
fn rasterize(buffer: &Buffer, key: &LyricKey, font_px: f32, fonts: &mut FontSystem, cache: &mut SwashCache, text: &str, rolls: bool) -> LineSprite {
    let css_scale = key.css_scale_x1000 as f32 / 1000.0;
    let line_h = line_height(font_px);
    let lines = buffer.layout_runs().count().max(1) as u32;
    let shift = buffer.layout_runs().flat_map(|r| r.glyphs.iter().map(|g| g.x)).fold(f32::INFINITY, f32::min);
    let shift = if shift.is_finite() { shift.max(0.0).floor() } else { 0.0 };
    let halos = glow_layers(line_h);
    // reaching 3 deviations of the widest halo.
    let glow_reach = (3.0 * halos[1].0).ceil() as u32 + 4;
    // enough room that the widest blur and the halo fade out before the sprite's edge.
    let padding = ((3.0 * blur_css(BLUR_LEVELS - 1) * css_scale).ceil() as u32 + 2).max(glow_reach);
    // Only as wide as the text: lines are often much shorter than the column.
    let right = buffer.layout_runs().flat_map(|r| r.glyphs.iter().map(|g| g.x + g.w)).fold(0.0f32, f32::max) - shift;
    let text_w = buffer.layout_runs().map(|r| r.line_w).fold(right, f32::max).ceil().max(1.0) as u32;
    let width = text_w + padding * 2;
    let height = lines * line_h as u32 + padding * 2;

    let mut coverage = GrayImage::new(width, height);
    let mut borrowed = buffer.clone();
    let mut b = borrowed.borrow_with(fonts);
    b.draw(cache, Color::rgb(255, 255, 255), |x, y, w, h, color| {
        let alpha = color.a();
        if alpha == 0 {
            return;
        }
        for py in y..y + h as i32 {
            for px in x..x + w as i32 {
                let (cx, cy) = (px + padding as i32 - shift as i32, py + padding as i32);
                if cx >= 0 && cy >= 0 && (cx as u32) < width && (cy as u32) < height {
                    let existing = coverage.get_pixel(cx as u32, cy as u32).0[0];
                    coverage.put_pixel(cx as u32, cy as u32, image::Luma([existing.max(alpha)]));
                }
            }
        }
    });

    // the last word's glyphs on their own: all of them in `word`, and each letter in its parity's image when it rolls.
    let (start, end) = last_word(text);
    let letters = if rolls { wave_letters(text, start, end) } else { None };
    let mut word = GrayImage::new(width, height);
    let mut parity = letters.as_ref().map(|_| [GrayImage::new(width, height), GrayImage::new(width, height)]);
    let (mut lo, mut hi) = (i32::MAX, i32::MIN);
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            if glyph.start < start || glyph.end > end || start >= end {
                continue;
            }
            let k = letters.as_ref().and_then(|l| l.iter().position(|&(a, b)| glyph.start >= a && glyph.end <= b));
            let physical = glyph.physical((-shift, run.line_y), 1.0);
            cache.with_pixels(fonts, physical.cache_key, Color::rgb(255, 255, 255), |x, y, color| {
                let (cx, cy) = (physical.x + x + padding as i32, physical.y + y + padding as i32);
                if color.a() == 0 || cx < 0 || cy < 0 || cx as u32 >= width || cy as u32 >= height {
                    return;
                }
                let put = |image: &mut GrayImage| {
                    let existing = image.get_pixel(cx as u32, cy as u32).0[0];
                    image.put_pixel(cx as u32, cy as u32, image::Luma([existing.max(color.a())]));
                };
                put(&mut word);
                if let (Some(k), Some(p)) = (k, parity.as_mut()) {
                    put(&mut p[k % 2]);
                }
                (lo, hi) = (lo.min(cx), hi.max(cx));
            });
        }
    }
    // the word's columns with room for its halo.
    let columns = (lo <= hi).then(|| {
        let x0 = (lo - glow_reach as i32).max(0) as u32;
        (x0, ((hi + 1 + glow_reach as i32) as u32).min(width) - x0)
    });
    let crop = |image: &GrayImage, (x0, w): (u32, u32)| imageops::crop_imm(image, x0, 0, w, height).to_image();
    let glow = columns.map(|c| {
        let halo = halo_of(&crop(&word, c), halos);
        WordGlow { image: coverage_to_image(&halo, 1.0), halo: Arc::new(halo), x0: c.0 as f32, width: c.1 as f32 }
    });
    let letters = columns.zip(parity).map(|(c, parity)| {
        let crops = parity.each_ref().map(|p| crop(p, c));
        let glow_halos = crops.each_ref().map(|c| Arc::new(halo_of(c, halos)));
        RollingLetters {
            images: crops.each_ref().map(|c| coverage_to_image(c, 1.0)),
            glows: glow_halos.each_ref().map(|h| coverage_to_image(h, 1.0)),
            halos: glow_halos,
            x0: c.0 as f32,
            width: c.1 as f32,
        }
    });

    let mut levels = Vec::with_capacity(BLUR_LEVELS);
    for level in 0..BLUR_LEVELS {
        let sigma = blur_css(level) * css_scale;
        let image = if level == 0 {
            coverage_to_image(&coverage, 1.0)
        } else if level >= HALF_RES_FROM {
            let half = imageops::resize(&coverage, width / 2, height / 2, imageops::FilterType::Triangle);
            coverage_to_image(&imageops::blur(&half, sigma / 2.0), 1.0)
        } else {
            coverage_to_image(&imageops::blur(&coverage, sigma), 1.0)
        };
        levels.push(image);
    }

    let mut rows = sweep_rows(buffer);
    for row in &mut rows {
        (row.x0, row.x1) = (row.x0 - shift, row.x1 - shift);
        for g in &mut row.spans {
            (g.x0, g.x1) = (g.x0 - shift, g.x1 - shift);
        }
    }
    LineSprite { levels, width: width as f32, height: height as f32, padding: padding as f32, glow, rows, letters, x: shift, backing: None, second: None }
}

/// a held last word's tight and wide halo as (gaussian deviation, opacity), for lines `line_h` tall.
pub fn glow_layers(line_h: f32) -> [(f32, f32); 2] {
    use crate::theme::size::{LYRIC_GLOW_TIGHT, LYRIC_GLOW_TIGHT_ALPHA, LYRIC_GLOW_WIDE, LYRIC_GLOW_WIDE_ALPHA};
    [(LYRIC_GLOW_TIGHT * line_h, LYRIC_GLOW_TIGHT_ALPHA), (LYRIC_GLOW_WIDE * line_h, LYRIC_GLOW_WIDE_ALPHA)]
}

/// the letter-shaped halo of `coverage`, at full size so it sits exactly round the letters.
fn halo_of(coverage: &GrayImage, [(tight_sigma, tight_alpha), (wide_sigma, wide_alpha)]: [(f32, f32); 2]) -> GrayImage {
    let (tight, wide) = (imageops::blur(coverage, tight_sigma), imageops::blur(coverage, wide_sigma));
    let mut halo = GrayImage::new(coverage.width(), coverage.height());
    for ((out, t), w) in halo.pixels_mut().zip(tight.pixels()).zip(wide.pixels()) {
        let v = f32::from(t.0[0]) * tight_alpha + f32::from(w.0[0]) * wide_alpha;
        out.0[0] = v.round().clamp(0.0, 255.0) as u8;
    }
    halo
}

fn coverage_to_image(coverage: &GrayImage, gain: f32) -> Arc<RenderImage> {
    tinted(coverage, gain, [255, 255, 255])
}

pub fn tinted(coverage: &GrayImage, gain: f32, rgb: [u8; 3]) -> Arc<RenderImage> {
    let mut rgba = RgbaImage::new(coverage.width(), coverage.height());
    for (src, dst) in coverage.pixels().zip(rgba.pixels_mut()) {
        let a = (f32::from(src.0[0]) * gain).round().clamp(0.0, 255.0) as u8;
        dst.0 = [rgb[0], rgb[1], rgb[2], a];
    }
    into_render_image(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(glyphs: usize) -> SweepRow {
        SweepRow { top: 0.0, height: 10.0, x0: 0.0, x1: 100.0, glyphs, rtl: false, spans: Vec::new() }
    }

    fn line(start_ms: u32, text: &str) -> crate::model::LyricLine {
        crate::model::LyricLine { start_ms, text: text.to_string().into(), end_ms: None, synced: true, timed: None, backing: None, backing_timed: None, voice: 0, backing_first: false, rtl: false, layers: Default::default(), seconds: Vec::new() }
    }

    #[test]
    fn bracketed_parts_move_under_their_line() {
        let lines = prepare(vec![line(0, "Nothin' scares me anymore (One, two, three, four)"), line(1_000, "(Yeah-yeah, yo)"), line(2_000, "Unclosed (bracket")], true, false);
        assert_eq!((lines[0].text.as_ref(), lines[0].backing.as_ref().map(|b| b.as_ref())), ("Nothin' scares me anymore", Some("One, two, three, four")));
        assert_eq!((lines[1].text.as_ref(), lines[1].backing.as_ref().map(|b| b.as_ref())), ("", Some("Yeah-yeah, yo")));
        assert!(lines[2].backing.is_none() && lines[2].text.as_ref() == "Unclosed (bracket");
    }

    #[test]
    fn a_word_timed_line_splits_with_each_part_on_its_own_words() {
        use navia_core::lyrics::{LyricLine as Core, LyricWord};
        let word = |start: u32, end: u32, start_ms: u32| LyricWord { start, end, start_ms, end_ms: None, voice: 0 };
        let core = Core { start_ms: Some(1000), text: "Havana, ooh na-na(Ayy)".into(), end_ms: None, words: vec![word(0, 7, 1000), word(8, 11, 1800), word(17, 22, 3000)], voice: 1, layers: Vec::new() };
        let mut timed = line(1000, &core.text);
        timed.voice = 1;
        timed.timed = Some(std::sync::Arc::new(core));
        let split = prepare(vec![timed.clone()], true, false);
        assert_eq!((split[0].text.as_ref(), split[0].backing.as_ref().map(|b| b.as_ref())), ("Havana, ooh na-na", Some("Ayy")));
        assert_eq!(split[0].timed.as_ref().map(|t| t.words.len()), Some(2));
        assert_eq!(split[0].backing_timed.as_ref().map(|t| (t.words[0].start, t.words[0].end, t.words[0].start_ms)), Some((0, 3, 3000)));
        assert_eq!(split[0].voice, 1);
        let whole = prepare(vec![timed], false, false);
        assert!(whole[0].backing.is_none() && whole[0].timed.as_ref().is_some_and(|t| t.words.len() == 3));
    }

    fn sung(start: u32, end: u32, voice: u32, text: &str) -> crate::model::LyricLine {
        use navia_core::lyrics::{LyricLine as Core, LyricWord};
        let words = vec![LyricWord { start: 0, end: text.len() as u32, start_ms: start, end_ms: Some(end), voice }];
        let mut l = line(start, text);
        l.voice = voice;
        l.timed = Some(std::sync::Arc::new(Core { start_ms: Some(start), text: text.into(), end_ms: None, words, voice, layers: Vec::new() }));
        l
    }

    #[test]
    fn a_duet_lights_whoever_sings_and_both_on_an_overlap() {
        let lines = vec![sung(1_000, 3_000, 0, "first"), sung(2_000, 6_000, 1, "second")];
        assert!(is_duet(&lines));
        assert!(!is_duet(&lines[..1]), "one singer");
        assert_eq!(singing(&lines, &[0], 1_500.0, 2), [0]);
        assert_eq!(singing(&lines, &[0, 1], 2_500.0, 2), [0, 1]);
        assert_eq!(singing(&lines, &[1], 500.0, 2), Vec::<u32>::new(), "nothing sung yet");
    }

    #[test]
    fn a_group_part_is_every_singer_not_another_one() {
        let lines = vec![sung(1_000, 2_000, 0, "first"), sung(3_000, 4_000, 1, "second"), sung(5_000, 6_000, EVERY_VOICE, "all")];
        assert_eq!(singers(&lines), 2);
        assert!(is_duet(&lines));
        assert!(!is_duet(&[lines[0].clone(), lines[2].clone()]), "one singer and the group");
        assert_eq!(singing(&lines, &[2], 5_500.0, 2), [0, 1]);
        assert_eq!(singing(&lines, &[1, 2], 5_500.0, 3), [0, 1, 2]);
    }

    #[test]
    fn a_line_sung_over_the_next_stays_lit_with_it() {
        let lines = vec![sung(57_328, 58_242, 0, "Turn me on"), sung(57_501, 64_809, 1, "Bota na boca"), sung(61_107, 62_021, 0, "Turn me on"), sung(64_809, 68_603, 1, "O novinho")];
        assert_eq!(held_until(&lines, 0), Some(58_242.0));
        assert_eq!(held_until(&lines, 1), Some(64_809.0));
        assert_eq!(held_until(&lines, 2), None);
        assert_eq!((focus_line(&lines, 1, 57_900.0), co_lit_lines(&lines, 0, 1, 57_900.0)), (0, vec![1]), "both lit, the first in place");
        assert_eq!(focus_line(&lines, 1, 58_300.0), 1, "the first leaves as its singing ends");
        assert_eq!((focus_line(&lines, 2, 61_500.0), co_lit_lines(&lines, 1, 2, 61_500.0)), (1, vec![2]));
        assert_eq!((focus_line(&lines, 2, 63_000.0), co_lit_lines(&lines, 1, 2, 63_000.0)), (1, vec![]), "the short line is done, the long one stays");
        assert_eq!(focus_line(&lines, 3, 64_809.0), 3);
    }

    #[test]
    fn a_short_overlap_or_no_word_timing_is_a_hand_off() {
        let lines = vec![sung(0, 2_400, 0, "One"), sung(2_000, 4_000, 0, "Two"), line(4_000, "Three"), line(6_000, "Four")];
        assert_eq!(held_until(&lines, 0), None, "0.4 s is under LYRIC_OVERLAP_MIN");
        assert_eq!(held_until(&lines, 2), None);
        assert_eq!((focus_line(&lines, 1, 2_200.0), co_lit_lines(&lines, 1, 1, 2_200.0)), (1, vec![]));
        assert_eq!(focus_line(&lines, 3, 6_000.0), 3);
    }

    #[test]
    fn a_leading_bracket_is_sung_first() {
        let lines = prepare(vec![line(0, "(Ooh) here it comes"), line(3_000, "Here it comes (ooh)")], true, false);
        assert!(lines[0].backing_first && lines[0].text.as_ref() == "here it comes");
        assert!(!lines[1].backing_first);
    }

    #[test]
    fn unsplit_brackets_stay_in_the_line() {
        let lines = prepare(vec![line(0, "Here it comes (ooh)")], false, false);
        assert!(lines[0].backing.is_none() && lines[0].text.as_ref() == "Here it comes (ooh)");
    }

    #[test]
    fn rows_fill_in_reading_order() {
        let rows = [row(30), row(10)];
        assert_eq!(row_fractions(&rows, 0.0), vec![0.0, 0.0]);
        assert_eq!(row_fractions(&rows, 0.375), vec![0.5, 0.0]);
        assert_eq!(row_fractions(&rows, 0.75), vec![1.0, 0.0]);
        assert_eq!(row_fractions(&rows, 0.875), vec![1.0, 0.5]);
        assert_eq!(row_fractions(&rows, 1.0), vec![1.0, 1.0]);
    }

    #[test]
    fn each_player_keeps_its_own_waiting_job() {
        let slot = Slot { jobs: Mutex::new(Vec::new()), ready: Condvar::new() };
        let job = |font: u32, large: bool| LyricJob { key: LyricKey { song: "s".into(), font_px_x100: font, wrap_px: 300, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large }, lines: Vec::new(), near: 0 };
        slot.put(job(2000, false));
        slot.put(job(4000, true));
        slot.put(job(2100, false));
        let waiting: Vec<(u32, bool)> = slot.jobs.lock().unwrap().iter().map(|j| (j.key.font_px_x100, j.key.large)).collect();
        assert_eq!(waiting, vec![(4000, true), (2100, false)]);
        assert!(slot.superseded(&job(9999, true).key) && slot.superseded(&job(9999, false).key));
        slot.jobs.lock().unwrap().retain(|j| !j.key.large);
        assert!(!slot.superseded(&job(4000, true).key), "the full player's job runs on while the side player's waits");
    }

    #[test]
    fn a_long_intro_gets_its_own_gap_line() {
        let long = prepare(vec![line(12_000, "First"), line(15_000, "Second")], true, false);
        assert_eq!(long.len(), 3);
        assert!(long[0].text.is_empty() && long[0].start_ms == 0);
        let short = prepare(vec![line(2_000, "First")], true, false);
        assert_eq!(short.len(), 1);
    }

    #[test]
    fn a_break_after_a_sung_line_gets_a_gap_row_left_a_move_early() {
        use crate::theme::motion::LYRIC_MOVE_LEAD;
        let lines = prepare(vec![sung(1_000, 3_000, 0, "first"), sung(9_000, 10_000, 0, "second"), sung(12_000, 13_000, 0, "third")], true, false);
        assert_eq!(lines.iter().map(|l| (l.start_ms, l.text.to_string())).collect::<Vec<_>>(), [(1_000, "first".into()), (3_000, String::new()), (9_000, "second".into()), (12_000, "third".into())], "a gap where the singing ends, none for a short break");
        let lead = LYRIC_MOVE_LEAD * 1000.0;
        assert_eq!(leave_ms(&lines, 0, false), Some(3_000.0 - lead).map(|l| l.max(1_000.0)), "the sung line, a move before the gap");
        assert_eq!(leave_ms(&lines, 1, false), Some(9_000.0 - lead), "the gap, a move before the next line");
        let late = prepare(vec![sung(1_000, 1_500, 0, "a"), sung(1_400, 2_000, 0, "b")], true, false);
        assert_eq!(leave_ms(&late, 0, false), Some(1_000.0), "never before its last word starts");
    }

    #[test]
    fn a_line_without_word_timing_lights_whole() {
        assert_eq!(lit_share(None), 1.0, "lit while current");
        assert_eq!(lit_share(Some(0.4)), 0.4, "word timing decides");
        let mut fonts = FontSystem::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 300, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "In the stillness of the evening light, remembering what you had";
        let (buffer, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let rows = sweep_rows(&buffer);
        assert!(rows.len() >= 2);
        let ink = |row: &SweepRow| row.spans.iter().map(|g| (g.x0 + g.x1) / 2.0).collect::<Vec<_>>();
        let before = row_fills(&rows, text, 0.0, true);
        assert!(rows.iter().zip(&before).all(|(row, f)| ink(row).iter().all(|&x| lit_at(f, x) == 0.0)), "nothing lit before it starts");
        let after = row_fills(&rows, text, 1.0, true);
        assert!(rows.iter().zip(&after).all(|(row, f)| ink(row).iter().all(|&x| lit_at(f, x) == 1.0)), "every row whole once it has");
    }

    #[test]
    fn real_text_wraps_into_rows_with_direction() {
        let mut fonts = FontSystem::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 300, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let (buffer, _) = shape("In the stillness of the evening light, remembering what you had", key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let rows = sweep_rows(&buffer);
        assert!(rows.len() >= 2, "{rows:?}");
        assert!(rows.windows(2).all(|w| w[1].top > w[0].top));
        assert!(rows.iter().all(|r| !r.rtl && r.x1 > r.x0));
        let (buffer, _) = shape("في سكون الليل الطويل نتذكر كل ما كان لدينا", key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        assert!(sweep_rows(&buffer).iter().all(|r| r.rtl));
    }

    #[test]
    fn a_timed_word_is_found_by_its_bytes_on_its_row() {
        let mut fonts = FontSystem::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 2000, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "Hold the line";
        let (buffer, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let rows = sweep_rows(&buffer);
        let (h0, h1) = rows[0].span_of(0, 4).expect("Hold");
        let (l0, l1) = rows[0].span_of(9, 13).expect("line");
        assert!(h0 < h1 && h1 < l0 && l0 < l1, "{h0} {h1} {l0} {l1}");
        assert!(rows[0].span_of(4, 5).is_none_or(|(a, b)| a >= h1 - 1.0 && b <= l0), "the space sits between");
        assert!(rows[0].span_of(40, 50).is_none());
    }

    #[test]
    fn the_last_word_splits_into_letters_unless_they_join() {
        let text = "I want you to stay ";
        let (a, b) = last_word(text);
        assert_eq!(&text[a..b], "stay");
        assert_eq!(wave_letters(text, a, b), Some(vec![(14, 15), (15, 16), (16, 17), (17, 18)]));
        let accented = "Je t'attends, café";
        let (a, b) = last_word(accented);
        assert_eq!(wave_letters(accented, a, b).map(|l| l.len()), Some(4), "a precomposed letter is one character");
        let combining = "cafe\u{301}";
        assert_eq!(wave_letters(combining, 0, combining.len()), None);
        let arabic = "حبيبي";
        assert_eq!(wave_letters(arabic, 0, arabic.len()), None);
        let hindi = "नमस्ते";
        assert_eq!(wave_letters(hindi, 0, hindi.len()), None);
        let family = "👨\u{200d}👩";
        assert_eq!(wave_letters(family, 0, family.len()), None);
        assert_eq!(wave_letters("", 0, 0), None);
    }

    #[test]
    fn the_wave_rolls_through_the_letters_and_rests_at_both_ends() {
        use crate::theme::motion::{LYRIC_WAVE_HEIGHT, LYRIC_WAVE_PERIOD, LYRIC_WAVE_PHASE, lyric_wave};
        // a held word as the server timed it: "STAY" from 4.728 s, the list moving on at 7.733 s.
        let held = 7.733 - 4.728;
        for k in 0..4 {
            assert_eq!(lyric_wave(k, 0.0, held), 0.0);
            assert_eq!(lyric_wave(k, held, held), 0.0);
            assert!(lyric_wave(k, held - 0.01, held) < LYRIC_WAVE_HEIGHT * 0.01);
        }
        let samples: Vec<f32> = (1..300).map(|n| lyric_wave(0, held * n as f32 / 300.0, held)).collect();
        let top = samples.iter().copied().fold(0.0, f32::max);
        assert!(top > LYRIC_WAVE_HEIGHT * 0.99 && top <= LYRIC_WAVE_HEIGHT, "{top}");
        // mid-hold, each letter follows the one before it by a phase of the cycle.
        let t = 1.5;
        assert!((lyric_wave(1, t + LYRIC_WAVE_PHASE * LYRIC_WAVE_PERIOD, held) - lyric_wave(0, t, held)).abs() < 1e-5);
    }

    #[test]
    fn a_second_singers_line_sits_at_the_right_in_a_sprite_as_wide_as_its_text() {
        let mut fonts = FontSystem::new();
        let mut cache = SwashCache::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 600, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "Tell nobody";
        let (left, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let (right, _) = shape(text, key.font_px(), &key, true, Weight::BOLD, &mut fonts);
        let (a, b) = (rasterize(&left, &key, key.font_px(), &mut fonts, &mut cache, text, false), rasterize(&right, &key, key.font_px(), &mut fonts, &mut cache, text, false));
        assert_eq!(a.x, 0.0);
        assert!((a.width - b.width).abs() <= 1.0, "same size either side: {} {}", a.width, b.width);
        let text_w = b.width - 2.0 * b.padding;
        assert!((b.x + text_w - 600.0).abs() <= 2.0, "ends at the column's right edge: {} + {text_w}", b.x);
        assert!((a.rows[0].x0 - b.rows[0].x0).abs() <= 1.0, "its rows sit inside the sprite as on the left");
    }

    #[test]
    fn a_rolling_line_gets_its_last_words_letters_in_two_images() {
        let mut fonts = FontSystem::new();
        let mut cache = SwashCache::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 2000, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "I want you to stay";
        let (buffer, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let sprite = rasterize(&buffer, &key, key.font_px(), &mut fonts, &mut cache, text, true);
        let letters = sprite.letters.expect("letters");
        let (a, b) = sprite.rows[0].span_of(14, 18).unwrap();
        assert!(letters.x0 <= a + sprite.padding && letters.x0 + letters.width >= b + sprite.padding, "covers the word");
        assert!(letters.width < sprite.width / 2.0, "only the word's columns");
        assert!(rasterize(&buffer, &key, key.font_px(), &mut fonts, &mut cache, text, false).letters.is_none());
        let arabic = "في سكون الليل";
        let (buffer, _) = shape(arabic, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        assert!(rasterize(&buffer, &key, key.font_px(), &mut fonts, &mut cache, arabic, true).letters.is_none(), "joined letters stay whole");
    }

    #[test]
    fn each_letter_of_a_shaped_word_has_its_own_box() {
        let mut fonts = FontSystem::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 2000, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "I want you to stay";
        let (buffer, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let rows = sweep_rows(&buffer);
        let (a, b) = last_word(text);
        let letters = wave_letters(text, a, b).unwrap();
        let (row, boxes) = letter_boxes(&rows, &letters).expect("one row");
        assert_eq!(row, 0);
        assert_eq!(boxes.len(), 4);
        assert!(boxes.windows(2).all(|w| w[0].1 <= w[1].0 + 0.5 && w[0].0 < w[1].0), "{boxes:?}");
    }

    fn lit_at(fill: &RowFill, x: f32) -> f32 {
        fill.pieces(0.5).iter().find(|p| p.0 <= x && x < p.1).map_or(0.0, |p| p.2)
    }

    /// the byte of `text` where character `n` starts, as a share of the characters.
    fn at_char(text: &str, n: usize) -> f32 {
        n as f32 / text.chars().count() as f32
    }

    #[test]
    fn a_timed_fill_follows_the_character_being_sung() {
        let mut fonts = FontSystem::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 2000, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "starry night";
        let (buffer, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let rows = sweep_rows(&buffer);
        let (s0, s1) = rows[0].span_of(0, 6).unwrap();
        let soft = rows[0].height * LYRIC_WORD_SOFT;
        let n = rows[0].span_of(7, 8).unwrap();
        let fill = row_fills(&rows, text, at_char(text, 7), true).remove(0);
        assert!((0..20).all(|k| lit_at(&fill, s0 + (s1 - s0) * (k as f32 + 0.5) / 20.0) == 1.0), "{fill:?}");
        assert!((lit_at(&fill, n.0 + soft / 2.0) - 0.5).abs() < 0.05 && lit_at(&fill, n.0 + soft + 1.0) == 0.0, "{fill:?}");
        let i = rows[0].span_of(8, 9).unwrap();
        let fill = row_fills(&rows, text, (8.5) / 12.0, true).remove(0);
        let mid = (i.0 + i.1) / 2.0;
        assert_eq!(lit_at(&fill, mid - 0.6), 1.0);
        assert!((lit_at(&fill, mid + soft / 2.0) - 0.5).abs() < 0.05);
        let (n0, n1) = rows[0].span_of(7, 12).unwrap();
        let mut before = 0.0;
        for k in 0..=50 {
            let fill = row_fills(&rows, text, (7.0 + 5.0 * k as f32 / 50.0) / 12.0, true).remove(0);
            let total: f32 = (0..40).map(|j| lit_at(&fill, n0 + (n1 - n0) * (j as f32 + 0.5) / 40.0)).sum();
            assert!(total >= before - 1e-3, "step {k}: {total} < {before}");
            before = total;
        }
    }

    #[test]
    fn the_glow_holds_only_the_last_word() {
        let mut fonts = FontSystem::new();
        let mut cache = SwashCache::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 2000, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "starry night";
        let (buffer, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let sprite = rasterize(&buffer, &key, key.font_px(), &mut fonts, &mut cache, text, false);
        let glow = sprite.glow.expect("glow");
        let (n0, n1) = sprite.rows[0].span_of(7, 12).unwrap();
        let (_, s1) = sprite.rows[0].span_of(0, 6).unwrap();
        assert!(glow.x0 <= n0 + sprite.padding && glow.x0 + glow.width >= n1 + sprite.padding, "covers the word");
        assert!(glow.x0 > s1 + sprite.padding - 2.0 * sprite.padding, "starts near the word, not the line");
        assert_eq!(glow.image.size(0).height.0 as f32, sprite.height, "full size, in the sprite's frame");
    }

    fn word_lit(rows: &[SweepRow], fill: &RowFill, a: usize, b: usize) -> (f32, f32) {
        let (x0, x1) = rows[0].span_of(a, b).unwrap();
        (0..20).map(|k| lit_at(fill, x0 + (x1 - x0) * (k as f32 + 0.5) / 20.0)).fold((1.0, 0.0), |(lo, hi), v| (f32::min(lo, v), f32::max(hi, v)))
    }

    fn at_word(text: &str, needle: &str, into: usize) -> f32 {
        let start = text.find(needle).unwrap();
        (text[..start].chars().count() + into) as f32 / text.chars().count() as f32
    }

    #[test]
    fn each_line_reads_in_its_own_direction_and_a_gap_follows_the_next_line() {
        let lines = prepare(vec![line(12_000, "يالله كلنا نغني"), line(15_000, ""), line(20_000, "Step into the unknown"), line(24_000, "...")], true, false);
        assert_eq!(lines.iter().map(|l| l.rtl).collect::<Vec<_>>(), vec![true, true, false, false, false], "intro gap, arabic, gap, english, dots");
        let mut duet = line(0, "אם ננעלו");
        duet.rtl = true;
        assert!(duet.right(), "right to left sits at the right");
        duet.voice = 1;
        assert!(!duet.right(), "a second singer mirrors to the left");
        let mut english = line(0, "Tell nobody");
        english.voice = 1;
        assert!(english.right());
    }

    #[test]
    fn a_right_to_left_line_sits_at_the_right_and_a_second_singers_at_the_left() {
        let mut fonts = FontSystem::new();
        let mut cache = SwashCache::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 600, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "نعيش الحلم";
        let (right, _) = shape(text, key.font_px(), &key, true, Weight::BOLD, &mut fonts);
        let (left, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let (r, l) = (rasterize(&right, &key, key.font_px(), &mut fonts, &mut cache, text, false), rasterize(&left, &key, key.font_px(), &mut fonts, &mut cache, text, false));
        let text_w = r.width - 2.0 * r.padding;
        assert!((r.x + text_w - 600.0).abs() <= 2.0, "ends at the column's right edge: {} + {text_w}", r.x);
        assert_eq!(l.x, 0.0, "mirrored to the left");
        assert!(r.rows[0].rtl && l.rows[0].rtl);
    }

    #[test]
    fn a_right_to_left_timed_fill_lights_from_the_right_word_by_word() {
        let mut fonts = FontSystem::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 2000, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "نعيش الحلم";
        let (buffer, _) = shape(text, key.font_px(), &key, true, Weight::BOLD, &mut fonts);
        let rows = sweep_rows(&buffer);
        let (first, second) = (rows[0].span_of(0, 8).unwrap(), rows[0].span_of(9, text.len()).unwrap());
        assert!(first.0 > second.1 - 1.0, "the first word is the right one: {first:?} {second:?}");
        let fill = row_fills(&rows, text, at_word(text, "الحلم", 0), true).remove(0);
        assert_eq!(word_lit(&rows, &fill, 0, 8), (1.0, 1.0), "{fill:?}");
        assert!(word_lit(&rows, &fill, 9, text.len()).1 < 1.0, "the next word only in the fade");
        let fill = row_fills(&rows, text, at_word(text, "الحلم", 2), true).remove(0);
        let (x0, x1) = second;
        assert!(lit_at(&fill, x1 - 1.0) == 1.0 && lit_at(&fill, x0 + 1.0) < 1.0, "the second word fills from its right edge: {fill:?}");
        let paced = row_fills(&rows, text, 0.5, false).remove(0);
        assert!(lit_at(&paced, first.1 - 1.0) == 1.0 && lit_at(&paced, x0 + 1.0) == 0.0, "{paced:?}");
    }

    #[test]
    fn mixed_directions_light_each_words_own_glyphs() {
        let mut fonts = FontSystem::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 2000, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let text = "Step into يالله كلنا";
        let (buffer, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let rows = sweep_rows(&buffer);
        let (ya, ka) = (text.find("يالله").unwrap(), text.find("كلنا").unwrap());
        let (y, k) = (rows[0].span_of(ya, ka - 1).unwrap(), rows[0].span_of(ka, text.len()).unwrap());
        assert!(k.1 <= y.0 + 1.0, "reordered on screen: {y:?} {k:?}");
        let fill = row_fills(&rows, text, at_word(text, "يالله", 2), true).remove(0);
        assert_eq!(word_lit(&rows, &fill, 0, 4), (1.0, 1.0), "Step");
        assert_eq!(word_lit(&rows, &fill, 5, 9), (1.0, 1.0), "into");
        assert!(lit_at(&fill, y.1 - 1.0) == 1.0 && lit_at(&fill, y.0 + 1.0) < 1.0, "the sung word fills from its right: {fill:?}");
        assert!(word_lit(&rows, &fill, ka, text.len()).1 < 1.0, "the next word, left of it, at most in the fade");
        let done = row_fills(&rows, text, at_word(text, "كلنا", 0), true).remove(0);
        assert_eq!(word_lit(&rows, &done, ya, ka - 1), (1.0, 1.0));
        assert!(word_lit(&rows, &done, ka, text.len()).1 < 1.0);
        let text = "يالله Heroes نغني";
        let (buffer, _) = shape(text, key.font_px(), &key, true, Weight::BOLD, &mut fonts);
        let rows = sweep_rows(&buffer);
        let (ha, hb) = (text.find("Heroes").unwrap(), text.find("Heroes").unwrap() + 6);
        let heroes = rows[0].span_of(ha, hb).unwrap();
        let fill = row_fills(&rows, text, at_word(text, "Heroes", 2), true).remove(0);
        assert_eq!(word_lit(&rows, &fill, 0, ha - 1), (1.0, 1.0), "the first word, at the right");
        assert!(lit_at(&fill, heroes.0 + 1.0) == 1.0 && lit_at(&fill, heroes.1 - 1.0) < 1.0, "Heroes fills from its left: {fill:?}");
        assert_eq!(word_lit(&rows, &fill, hb + 1, text.len()), (0.0, 0.0), "the last word, at the left, waits");
        let text = "starry night";
        let (buffer, _) = shape(text, key.font_px(), &key, false, Weight::BOLD, &mut fonts);
        let fill = row_fills(&sweep_rows(&buffer), text, at_char(text, 8), true).remove(0);
        assert!(fill.also.is_empty() && fill.from == -FAR && !fill.rtl);
    }

    #[test]
    fn a_backing_line_fills_in_its_lines_direction() {
        let mut fonts = FontSystem::new();
        let mut cache = SwashCache::new();
        let key = LyricKey { song: "s".into(), font_px_x100: 3000, wrap_px: 600, css_scale_x1000: 1000, gap_px_x100: 0, split: true, second: None, revision: 0, large: false };
        let (buffer, _) = shape("ooh yeah", key.font_px(), &key, true, Weight::BOLD, &mut fonts);
        let mut backing = rasterize(&buffer, &key, key.font_px(), &mut fonts, &mut cache, "ooh yeah", false);
        assert!(!backing.rows[0].rtl);
        backing.read_as(true);
        assert!(backing.rows[0].rtl, "under a right-to-left line");
        let paced = row_fills(&backing.rows, "ooh yeah", 0.5, false).remove(0);
        let (y0, y1) = backing.rows[0].span_of(4, 8).unwrap();
        assert!(lit_at(&paced, y1 - 1.0) == 1.0 && lit_at(&paced, backing.rows[0].x0 + 1.0) == 0.0 && y0 > 0.0, "{paced:?}");
    }
}
