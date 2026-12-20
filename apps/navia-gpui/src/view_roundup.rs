
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{AnyElement, Context, Hsla, Pixels, RenderImage, ShaderProgram, SharedString, Window, div, point, px, relative};
use navia_core::library::roundup::RoundupCard;

use crate::color::Srgb;
use crate::focus::FocusStop;
use crate::i18n::{tr, trf, trn};
use crate::model::{RoundupItem, RoundupPage};
use crate::pages::{Block, PageMetrics};
use crate::roundup_field;
use crate::roundup_slides::{Font, Inks, Kind, Moment, Piece, Slide};
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::theme::{BASE_SCALE, motion};
use crate::ui::{divider, glass_pill, icon_button};
use crate::view_menu::MenuRow;

pub const ORDER: [RoundupCard; 16] = [
    RoundupCard::Intro,
    RoundupCard::Minutes,
    RoundupCard::TopArtist,
    RoundupCard::TopArtists,
    RoundupCard::TopSong,
    RoundupCard::TopSongs,
    RoundupCard::TopAlbum,
    RoundupCard::TopAlbums,
    RoundupCard::Months,
    RoundupCard::BiggestDay,
    RoundupCard::Genres,
    RoundupCard::NewArtists,
    RoundupCard::Bookends,
    RoundupCard::Streak,
    RoundupCard::Laps,
    RoundupCard::Summary,
];

pub fn card_hue(card: RoundupCard) -> f32 {
    ROUNDUP_HUES[ORDER.iter().position(|c| *c == card).unwrap_or(0)]
}

pub fn quiet(slide: Slide) -> [f32; 4] {
    match slide {
        Slide::Card(RoundupCard::Intro) | Slide::Landed => ROUNDUP_QUIET_TITLE,
        _ => ROUNDUP_QUIET,
    }
}

pub fn title(page: &RoundupPage) -> String {
    trf("Your {year} Roundup", &[("year", &page.year.to_string())])
}

pub fn title_for(page: &RoundupPage, name: Option<&str>) -> String {
    let Some(name) = name.filter(|n| !n.is_empty()) else { return title(page) };
    let year = page.year.to_string();
    let vars = [("name", name), ("year", year.as_str())];
    let last = name.to_lowercase().chars().last().unwrap_or(' ');
    match crate::i18n::current() {
        "de" if "sßxz".contains(last) => trf("{name}’ Roundup {year}||after s", &vars),
        "en" if last == 's' => trf("{name}’ {year} Roundup||after s", &vars),
        _ => trf("{name}’s {year} Roundup", &vars),
    }
}

pub fn card_title(card: RoundupCard, page: &RoundupPage) -> String {
    match card {
        RoundupCard::Intro => trf("Your {year}", &[("year", &page.year.to_string())]),
        RoundupCard::Minutes => tr("Minutes Listened").to_string(),
        RoundupCard::TopArtist => tr("Top Artist").to_string(),
        RoundupCard::TopArtists => tr("Top Artists").to_string(),
        RoundupCard::TopSong => tr("Song of the Year").to_string(),
        RoundupCard::TopSongs => tr("Top Songs").to_string(),
        RoundupCard::TopAlbum => tr("Top Album").to_string(),
        RoundupCard::TopAlbums => tr("Top Albums").to_string(),
        RoundupCard::Months => tr("Month by Month").to_string(),
        RoundupCard::BiggestDay => tr("Biggest Day").to_string(),
        RoundupCard::Genres => tr("Top Genre").to_string(),
        RoundupCard::NewArtists => tr("New Artists").to_string(),
        RoundupCard::Bookends => tr("First and Latest").to_string(),
        RoundupCard::Streak => tr("Longest Streak").to_string(),
        RoundupCard::Laps => tr("Laps Around Earth").to_string(),
        RoundupCard::Summary => tr("Your Summary").to_string(),
    }
}

fn reduced() -> bool {
    motion::reduced() || crate::low_power::on()
}

fn since(now: Instant, then: Instant) -> f32 {
    if now >= then { now.duration_since(then).as_secs_f32() } else { -then.duration_since(now).as_secs_f32() }
}

pub struct Story {
    pub page: Arc<RoundupPage>,
    pub slides: Vec<Slide>,
    songs: Vec<Option<RoundupItem>>,
    pub index: usize,
    from: usize,
    left_at: f32,
    change_start: Option<Instant>,
    shown_at: Instant,
    zoom_base: f32,
    advance_start: Instant,
    paused_at: Option<Instant>,
    pub muted: bool,
    opened: Instant,
    program: Arc<ShaderProgram>,
    sound: Option<crate::roundup_sound::RoundupSound>,
    held_since: Option<Instant>,
    running: bool,
    resumes: bool,
    level: f32,
    pub summary: crate::roundup_face::Choices,
}

impl Story {
    fn new(page: Arc<RoundupPage>, sound: Option<crate::roundup_sound::RoundupSound>, resumes: bool, level: f32) -> Self {
        let slides = crate::roundup_slides::slides(&page);
        let songs = crate::roundup_slides::songs(&page, &slides);
        let now = Instant::now();
        let story = Self {
            page,
            slides,
            songs,
            index: 0,
            from: 0,
            left_at: 0.0,
            change_start: None,
            shown_at: now,
            zoom_base: 0.0,
            advance_start: now,
            paused_at: None,
            muted: false,
            opened: now,
            program: roundup_field::program(),
            sound,
            held_since: None,
            running: false,
            resumes,
            level,
            summary: Default::default(),
        };
        story.play_song();
        story
    }

    pub fn slide(&self) -> Slide {
        self.slides[self.index]
    }

    pub fn paused(&self) -> bool {
        self.paused_at.is_some()
    }

    fn is_last(&self) -> bool {
        self.index + 1 >= self.slides.len()
    }

    fn change_len(&self) -> f32 {
        if reduced() { ROUNDUP_TRANSITION_REDUCED } else { ROUNDUP_TRANSITION }
    }

    fn exportable(&self) -> Vec<(usize, Slide)> {
        self.slides.iter().copied().enumerate().filter(|(_, s)| *s != Slide::Landed).collect()
    }

    fn play_song(&self) {
        if let Some(sound) = &self.sound {
            sound.play(self.songs.get(self.index).cloned().flatten());
        }
    }

    fn go(&mut self, i: usize) {
        if i >= self.slides.len() || i == self.index {
            return;
        }
        if self.change_start.is_some() {
            self.finish_change();
        }
        let now = Instant::now();
        self.left_at = self.elapsed(now).min(ROUNDUP_BUILD_END);
        self.from = self.index;
        self.index = i;
        self.change_start = Some(now);
        let lead = self.change_len() * if reduced() { 1.0 } else { ROUNDUP_BUILD_AFTER };
        self.shown_at = now + Duration::from_secs_f32(lead);
        self.advance_start = self.shown_at;
        self.held_since = None;
        self.running = false;
        if self.paused_at.is_some() {
            self.paused_at = Some(self.shown_at);
        }
        self.play_song();
    }

    fn finish_change(&mut self) {
        if !reduced() {
            self.zoom_base += 1.0;
        }
        self.change_start = None;
    }

    pub fn next(&mut self) -> bool {
        if self.is_last() {
            return false;
        }
        self.go(self.index + 1);
        true
    }

    pub fn back(&mut self) {
        self.go(self.index.saturating_sub(1));
    }

    pub fn restart(&mut self) {
        self.set_paused(false);
        self.go(0);
    }

    pub fn set_paused(&mut self, on: bool) {
        match (on, self.paused_at) {
            (true, None) => self.paused_at = Some(Instant::now()),
            (false, Some(at)) => {
                let now = Instant::now();
                self.advance_start += now.saturating_duration_since(at.max(self.advance_start));
                self.paused_at = None;
            }
            _ => return,
        }
        if let Some(sound) = &self.sound {
            sound.set_paused(on);
        }
    }

    pub fn set_muted(&mut self, on: bool) {
        self.muted = on;
        if let Some(sound) = &self.sound {
            sound.set_muted(on);
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        (since(self.paused_at.unwrap_or(now), self.advance_start) / ROUNDUP_EVERY).clamp(0.0, 1.0)
    }

    fn change(&self, now: Instant) -> Option<f32> {
        self.change_start.map(|s| (since(now, s) / self.change_len()).clamp(0.0, 1.0))
    }

    fn elapsed(&self, now: Instant) -> f32 {
        since(now, self.shown_at)
    }

    fn settled(&self, now: Instant) -> bool {
        self.change_start.is_none() && self.elapsed(now) > ROUNDUP_BUILD_END
    }

    fn hold(&mut self, now: Instant) {
        if self.running {
            return;
        }
        let first = *self.held_since.get_or_insert(now);
        if since(now, first) < ROUNDUP_ART_WAIT && self.elapsed(now) >= 0.0 {
            self.shown_at = now;
            self.advance_start = now;
            if self.paused_at.is_some() {
                self.paused_at = Some(now);
            }
        }
    }
}

#[derive(Default)]
pub struct RoundupUi {
    pub story: Option<Story>,
    banner: Option<((u32, u32), u32, Arc<RenderImage>)>,
    banner_pending: Option<((u32, u32), u32)>,
    banner_main: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    retired: Vec<Arc<RenderImage>>,
    pub saving: bool,
    hovering: bool,
    arrow_hovered: bool,
    tool_open: Option<usize>,
    hidden_pause: bool,
    summary: Option<(SummaryKey, Arc<RenderImage>)>,
    summary_pending: Option<SummaryKey>,
    turned: HashMap<String, Turned>,
    rings: HashMap<SharedString, Option<([Srgb; 4], f32)>>,
    ticker: Option<gpui::Task<()>>,
    years: HashMap<(i32, u32), Arc<RenderImage>>,
}

enum Turned {
    Drawing,
    Missing,
    Drawn(Arc<RenderImage>, f32),
}

#[derive(Clone, PartialEq)]
struct SummaryKey {
    choices: crate::roundup_face::Choices,
    width: u32,
    accent: u32,
    title: String,
}

fn device(len: Pixels, scale: f32) -> u32 {
    ((f32::from(len) * scale).round() as u32).max(2)
}

fn white(alpha: f32) -> Hsla {
    gpui::white().opacity(alpha)
}

fn hex_of(c: Srgb) -> u32 {
    crate::color::to_hex(c)
}

impl Shell {
    pub(crate) fn roundup_page(&self) -> Option<Arc<RoundupPage>> {
        self.library.as_ref().and_then(|l| l.roundup())
    }

    pub fn roundup_blocks(&mut self) -> Vec<Block> {
        match self.roundup_page() {
            Some(page) if page.banner => vec![Shell::plain_block(move |this, layout, window, cx| this.render_roundup_banner(&page, layout, window, cx))],
            _ => Vec::new(),
        }
    }

    pub fn roundup_years_blocks(&mut self) -> Vec<Block> {
        let years = self.library.as_ref().map(|l| l.roundup_years()).unwrap_or_default();
        if years.is_empty() {
            return Vec::new();
        }
        self.shelf_block(tr("Your Roundups"), None, years.into_iter().map(crate::pages::CardItem::RoundupYear).collect(), false, 1)
    }

    pub fn roundup_year_field(&mut self, year: i32, side: Pixels, scale: f32) -> Arc<RenderImage> {
        let px = device(side, scale);
        if let Some(image) = self.roundup.years.get(&(year, px)) {
            return image.clone();
        }
        let hue = ROUNDUP_HUES[year.rem_euclid(ROUNDUP_HUES.len() as i32) as usize];
        let image = crate::art::into_render_image(roundup_field::flow(px, px, true, &roundup_field::flow_colors(hue)));
        self.roundup.years.insert((year, px), image.clone());
        image
    }

    pub fn open_roundup_year(&mut self, year: i32, cx: &mut Context<Self>) {
        let Some(page) = self.library.as_ref().and_then(|l| l.roundup_year(year)).filter(|p| p.cards.len() > 1) else { return };
        self.start_roundup(page, cx);
    }

    pub fn open_roundup(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.roundup_page().filter(|p| p.cards.len() > 1) else { return };
        self.start_roundup(page, cx);
    }

    fn start_roundup(&mut self, page: Arc<RoundupPage>, cx: &mut Context<Self>) {
        // a second story would take the first one's song as the listener's and never resume their own.
        if self.roundup.story.is_some() {
            return;
        }
        self.close_menu(cx);
        let resumes = self.player.playing;
        if resumes {
            self.toggle_play(cx);
        }
        let slides = crate::roundup_slides::slides(&page);
        let songs: Vec<RoundupItem> = {
            let mut seen: Vec<SharedString> = Vec::new();
            crate::roundup_slides::songs(&page, &slides).into_iter().flatten().filter(|s| !s.id.is_empty() && !seen.contains(&s.id) && {
                seen.push(s.id.clone());
                true
            }).collect()
        };
        let sound = match (self.make_quiet_player(), self.library.clone()) {
            (Some(player), Some(library)) => Some(crate::roundup_sound::RoundupSound::new(player, library, songs, self.quiet_level(), false)),
            _ => None,
        };
        for slide in &slides {
            if let Some((Some(key), _)) = crate::roundup_slides::lead(*slide, &page) {
                self.read_ring(key, cx);
            }
        }
        self.roundup.story = Some(Story::new(page, sound, resumes, self.quiet_level()));
        self.roundup.arrow_hovered = false;
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let open = this.update(cx, |this, cx| {
                    if this.roundup.story.is_some() && this.window_shown {
                        cx.notify();
                    }
                    this.roundup.story.is_some()
                });
                if !open.unwrap_or(false) {
                    return;
                }
            }
        });
        self.roundup.ticker = Some(ticker);
        cx.notify();
    }

    fn read_ring(&mut self, key: SharedString, cx: &mut Context<Self>) {
        if self.roundup.rings.contains_key(&key) {
            return;
        }
        let Some(library) = self.library.clone() else { return };
        let k = key.clone();
        cx.spawn(async move |this, cx| {
            let ring = cx.background_spawn(async move { crate::roundup_export::picture_colors(library.as_ref(), &k) }).await;
            let _ = this.update(cx, |this, cx| {
                this.roundup.rings.insert(key, ring);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_roundup(&mut self, cx: &mut Context<Self>) -> bool {
        self.end_roundup(true, cx)
    }

    pub fn cancel_roundup(&mut self, cx: &mut Context<Self>) {
        self.end_roundup(false, cx);
    }

    fn end_roundup(&mut self, resume: bool, cx: &mut Context<Self>) -> bool {
        let Some(story) = self.roundup.story.take() else { return false };
        let resumes = story.resumes && resume;
        drop(story);
        let ui = &mut self.roundup;
        ui.tool_open = None;
        ui.hidden_pause = false;
        ui.summary_pending = None;
        ui.ticker = None;
        ui.retired.extend(ui.summary.take().map(|(_, image)| image));
        ui.retired.extend(ui.turned.drain().filter_map(|(_, turned)| if let Turned::Drawn(image, _) = turned { Some(image) } else { None }));
        ui.rings.clear();
        if resumes && !self.player.playing {
            self.toggle_play(cx);
        }
        cx.notify();
        true
    }

    pub fn roundup_open(&self) -> bool {
        self.roundup.story.is_some()
    }

    pub fn roundup_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.menu.is_some() || self.roundup.story.is_none() {
            return false;
        }
        match key {
            "escape" if self.roundup.tool_open.is_some() => {
                self.roundup.tool_open = None;
                cx.notify();
            }
            "escape" => {
                self.close_roundup(cx);
            }
            "left" => self.roundup_step(false, cx),
            "right" => self.roundup_step(true, cx),
            "space" => self.roundup_toggle_pause(cx),
            _ => return false,
        }
        true
    }

    pub fn roundup_takeover(&mut self, command: &navia_integrations::PlayerCommand, cx: &mut Context<Self>) -> bool {
        use navia_integrations::PlayerCommand as C;
        let Some(story) = self.roundup.story.as_mut() else { return false };
        match command {
            C::PlayPause => self.roundup_toggle_pause(cx),
            C::Play | C::Pause | C::Stop => {
                story.set_paused(!matches!(command, C::Play));
                cx.notify();
            }
            C::Next => self.roundup_step(true, cx),
            C::Previous => self.roundup_step(false, cx),
            _ => return false,
        }
        true
    }

    pub fn roundup_window_shown(&mut self, shown: bool) {
        let Some(story) = self.roundup.story.as_mut() else { return };
        if !shown && !story.paused() {
            story.set_paused(true);
            self.roundup.hidden_pause = true;
        } else if shown && std::mem::take(&mut self.roundup.hidden_pause) {
            story.set_paused(false);
        }
    }

    fn roundup_toggle_pause(&mut self, cx: &mut Context<Self>) {
        if let Some(story) = self.roundup.story.as_mut() {
            let paused = story.paused();
            story.set_paused(!paused);
            cx.notify();
        }
    }

    pub fn roundup_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.roundup.tool_open = None;
        let Some(story) = self.roundup.story.as_mut() else { return };
        if forward {
            if !story.next() {
                self.close_roundup(cx);
                return;
            }
        } else {
            story.back();
        }
        cx.notify();
    }

    fn render_roundup_banner(&mut self, page: &RoundupPage, layout: &Layout, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let store = self.bounds_store("roundup-banner");
        let measured = Some(store.borrow().size.width).filter(|w| *w > px(0.0));
        let width = match (measured, self.roundup.banner_main.get()) {
            (Some(w), Some(main)) => w + layout.main_width - main,
            _ => layout.main_width - t.s(m.gutter) * 2.0,
        };
        let (laid_in, main_now) = (self.roundup.banner_main.clone(), layout.main_width);
        let size = (device(width, layout.scale), device(t.s(ROUNDUP_BANNER_H), layout.scale));
        let picture = self.roundup_banner_picture(page.year, size, layout.scale, layout.scale * t.zoom, cx);
        let hue = crate::roundup_slides::hue(Slide::Card(RoundupCard::Intro), t.accent);
        let ink = Inks::new(hue, &crate::roundup_slides::ring(hue)).display.hsla(1.0);
        let heading = title(page);
        let room = t.s(ROUNDUP_BANNER_TITLE_W).min(width - t.s(ROUNDUP_BANNER_PAD_X * 2.0));
        let title_size = self.fitted_family(window, &heading, ROUNDUP_BANNER_TITLE, crate::assets::DISPLAY_FAMILY, room, ROUNDUP_BANNER_TITLE_MIN);
        let face_ink = Srgb::hex(ROUNDUP_FACE_INK).hsla(1.0);
        let play = crate::ui_controls::primary_action_colored(&t, "roundup-play", Srgb::hex(0xffffff), face_ink)
            .child(crate::ui::icon(&t, "play-fill", CHIP_GLYPH, face_ink))
            .child(tr("Play Your Story"))
            .stop(&t)
            .on_click(cx.listener(|this, _, _, cx| this.open_roundup(cx)));
        let text = div()
            .relative()
            .flex()
            .flex_col()
            .items_start()
            .gap(t.s(ROUNDUP_BANNER_GAP))
            .child(div().text_size(title_size).font_family(crate::assets::DISPLAY_FAMILY).text_color(ink).line_height(relative(1.1)).truncate().child(heading))
            .child(div().text_size(t.text(TEXT_LG)).font_weight(EMPHASIS_WEIGHT).text_color(t.t1()).line_clamp(2).child(tr("Your year in music is ready.")))
            .child(div().mt(t.s(ROUNDUP_BANNER_BUTTON_GAP)).flex().child(play));
        div()
            .mx(t.s(m.gutter))
            .relative()
            .h(t.s(ROUNDUP_BANNER_H))
            .rounded(t.s(R_LG))
            .overflow_hidden()
            .bg(Srgb::hex(ROUNDUP_FIELD_BASE).hsla(1.0))
            .child(crate::ui_controls::track_bounds(store))
            .child(gpui::canvas(move |_, _, _| laid_in.set(Some(main_now)), |_, _, _, _| {}).absolute().inset_0())
            .when_some(picture, |d, image| d.child(crate::ui::image(image).absolute().inset_0().size_full()))
            .child(div().absolute().inset_0().px(t.s(ROUNDUP_BANNER_PAD_X)).flex().flex_row().items_center().child(text))
            .into_any_element()
    }

    fn roundup_banner_picture(&mut self, year: i32, size: (u32, u32), scale: f32, k: f32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let accent = hex_of(self.theme.accent);
        let current = self.roundup.banner.as_ref().is_some_and(|(s, a, _)| *s == size && *a == accent);
        if !current && self.roundup.banner_pending != Some((size, accent)) {
            self.roundup.banner_pending = Some((size, accent));
            let accent_color = self.theme.accent;
            cx.spawn(async move |this, cx| {
                let image = cx.background_spawn(async move { crate::roundup_export::banner(year, accent_color, size, scale, k) }).await;
                let _ = this.update(cx, |this, cx| {
                    if this.roundup.banner_pending == Some((size, accent)) {
                        this.roundup.banner_pending = None;
                    }
                    if let Some(image) = image
                        && let Some((_, _, old)) = this.roundup.banner.replace((size, accent, crate::art::into_render_image(image)))
                    {
                        this.roundup.retired.push(old);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        self.roundup.banner.as_ref().map(|(_, _, image)| image.clone())
    }

    fn fitted_family(&self, window: &mut Window, text: &str, size: f32, family: &str, max: Pixels, floor: f32) -> Pixels {
        let full = self.theme.text(size);
        let max = max - px(1.0 / window.scale_factor());
        let w = crate::ui::text_width_family(window, text, full, family);
        if w <= max { full } else { full * (f32::from(max) / f32::from(w)).max(floor) }
    }

    pub fn render_roundup(&mut self, layout: &Layout, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        for image in self.roundup.retired.drain(..) {
            let _ = window.drop_image(image);
        }
        let now = Instant::now();
        let is_reduced = reduced();
        let level = self.quiet_level();
        {
            let story = self.roundup.story.as_mut()?;
            if story.level != level {
                story.level = level;
                if let Some(sound) = &story.sound {
                    sound.set_level(level);
                }
            }
            if story.change(now).is_some_and(|x| x >= 1.0) {
                story.finish_change();
            }
            if !story.paused() && story.progress(now) >= 1.0 && story.slide() != Slide::Card(RoundupCard::Summary) && story.change_start.is_none() && !story.next() {
                self.close_roundup(cx);
                return None;
            }
        }
        let t = self.theme;
        let (vw, vh) = (layout.viewport.width, layout.viewport.height);
        let f = (f32::from(vw) / (ROUNDUP_SLIDE.0 * BASE_SCALE)).min(f32::from(vh) / (ROUNDUP_SLIDE.1 * BASE_SCALE));
        let device_f = f * layout.scale;
        let (slide, page) = {
            let story = self.roundup.story.as_ref()?;
            (story.slide(), story.page.clone())
        };
        let ready = self.roundup_pictures_ready(slide, &page, device_f, cx);
        if let Some(story) = self.roundup.story.as_mut() {
            if !ready {
                story.hold(now);
            } else if story.elapsed(now) >= 0.0 {
                story.running = true;
            }
            if story.held_since.is_some_and(|at| since(now, at) >= ROUNDUP_ART_WAIT) {
                story.running = true;
            }
        }
        let story = self.roundup.story.as_ref()?;
        let (index, from, left_at, paused, muted, has_sound) = (story.index, story.slides[story.from], story.left_at, story.paused(), story.muted, story.sound.is_some());
        let x = story.change(now);
        let s = story.elapsed(now);
        let fly = crate::roundup_slides::Fly::at(x, is_reduced);
        let clock = since(now, story.opened);
        let accent = t.accent;
        let rings = self.roundup.rings.clone();
        let picture = |key: &SharedString| rings.get(key).cloned().flatten();
        let colors = {
            let to = crate::roundup_slides::colors(slide, &page, accent, s, is_reduced, &picture);
            match x {
                Some(_) => {
                    let was = crate::roundup_slides::colors(from, &page, accent, left_at, is_reduced, &picture);
                    std::array::from_fn(|i| to[i].mix(was[i], fly.mix))
                }
                None => to,
            }
        };
        let frame = roundup_field::Frame {
            colors,
            quiet: quiet(slide),
            zoom: if is_reduced { 0.0 } else { story.zoom_base + fly.zoom },
            flash: fly.flash,
            t: if is_reduced { ROUNDUP_FIELD_STILL } else { clock },
            depth: ROUNDUP_SCAN_DEPTH,
        };
        let program = story.program.clone();
        let progress = story.progress(now);
        let settled = story.settled(now);
        let listener = self.library.as_ref().and_then(|l| l.account()).map(|a| a.username.to_string());
        let summary_shown = slide == Slide::Card(RoundupCard::Summary) && x.is_none();
        if self.window_shown && (!is_reduced || !settled) {
            window.request_animation_frame();
        }

        let origin = point((vw - px(ROUNDUP_SLIDE.0 * BASE_SCALE * f)) / 2.0, (vh - px(ROUNDUP_SLIDE.1 * BASE_SCALE * f)) / 2.0);
        let mut stage = div().absolute().inset_0();
        if let Some(x) = x
            && from != Slide::Card(RoundupCard::Summary)
        {
            let inks = crate::roundup_slides::inks(from, &page, accent, left_at, is_reduced, &picture);
            let pieces = crate::roundup_slides::layout(from, &Moment { page: &page, s: left_at, reduced: is_reduced, clock, listener: listener.as_deref() });
            let (alpha, grow) = if is_reduced { (1.0 - crate::roundup_slides::smooth(x * 2.0), 1.0) } else { (1.0 - crate::roundup_slides::smooth(x / 0.4), 1.0 + ROUNDUP_FLY_GROW * crate::roundup_slides::ease_out(x / 0.5)) };
            let leaving = self.paint_slide(&pieces, &inks, f * grow, point(vw / 2.0 - px(ROUNDUP_SLIDE.0 * BASE_SCALE * f * grow) / 2.0, vh / 2.0 - px(ROUNDUP_SLIDE.1 * BASE_SCALE * f * grow) / 2.0), layout, cx);
            stage = stage.child(div().absolute().inset_0().opacity(alpha).child(leaving));
        }
        if slide != Slide::Card(RoundupCard::Summary) && (x.is_none() || s > 0.0) {
            let inks = crate::roundup_slides::inks(slide, &page, accent, s, is_reduced, &picture);
            let pieces = crate::roundup_slides::layout(slide, &Moment { page: &page, s, reduced: is_reduced, clock, listener: listener.as_deref() });
            stage = stage.child(self.paint_slide(&pieces, &inks, f, origin, layout, cx));
        }

        let mut bars = div().flex().flex_row().gap(t.s(ROUNDUP_BAR_GAP)).w_full();
        let count = self.roundup.story.as_ref().map_or(0, |s| s.slides.len());
        for i in 0..count {
            let fill = if i < index { 1.0 } else if i > index { 0.0 } else { progress };
            bars = bars.child(div().flex_1().h(t.s(ROUNDUP_BAR_H)).rounded_full().bg(white(0.3)).child(div().h_full().rounded_full().bg(gpui::white()).w(relative(fill))));
        }
        let pause = icon_button(&t, "roundup-pause", if paused { tr("Play") } else { tr("Pause") }, if paused { "play-fill" } else { "pause-fill" }, false).stop(&t).on_click(cx.listener(|this, _, _, cx| this.roundup_toggle_pause(cx)));
        let mute = has_sound.then(|| {
            icon_button(&t, "roundup-mute", if muted { tr("Unmute") } else { tr("Mute") }, if muted { "speaker-slash-fill" } else { "speaker-high-fill" }, false).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                if let Some(s) = this.roundup.story.as_mut() {
                    let muted = s.muted;
                    s.set_muted(!muted);
                }
                cx.notify();
            }))
        });
        let close = icon_button(&t, "roundup-close", tr("Close"), "x-bold", false).stop(&t).on_click(cx.listener(|this, _, _, cx| {
            this.close_roundup(cx);
        }));
        let mut pill = glass_pill(&t).occlude().child(pause);
        if let Some(mute) = mute {
            pill = pill.child(divider(&t)).child(mute);
        }
        pill = pill.child(divider(&t)).child(close);
        let head_row = Shell::drag_area(div().id("roundup-head"), cx)
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .h(t.s(TOPBAR_H))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .px(t.s(ROUNDUP_TITLE_ROOM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().text_size(t.text(TEXT_MD)).font_weight(HEADING_WEIGHT).text_color(white(0.9)).truncate().child(crate::roundup_slides::title(slide, &page))),
            )
            .child(pill);
        let hovering = self.roundup.hovering || self.roundup.arrow_hovered;
        let arrow = |id: &'static str, label: &'static str, show: bool, forward: bool| {
            let (shown, ticker) = crate::ui::ease_to((id, 1usize), hovering && show, ROUNDUP_BEAT, motion::EASE_IN_OUT);
            crate::ui_controls::scroll_arrow(&t, id, label, if forward { 1.0 } else { -1.0 })
                .occlude()
                .child(ticker)
                .opacity(shown)
                .when(shown <= 0.0, |d| d.invisible())
                .on_hover(cx.listener(|this, on: &bool, _, cx| {
                    if this.roundup.arrow_hovered != *on {
                        this.roundup.arrow_hovered = *on;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.roundup_step(forward, cx)))
        };
        let steps = div()
            .absolute()
            .inset_0()
            .px(t.s(GUTTER * 0.6))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(arrow("roundup-prev", tr("Previous"), index > 0, false))
            .child(arrow("roundup-next-step", tr("Next"), true, true));
        let zones = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_row()
            .child(div().id("roundup-back").flex_1().h_full().on_click(cx.listener(|this, _, _, cx| this.roundup_step(false, cx))))
            .child(div().id("roundup-next").flex_1().h_full().on_click(cx.listener(|this, _, _, cx| this.roundup_step(true, cx))))
            .child(div().id("roundup-next-far").flex_1().h_full().on_click(cx.listener(|this, _, _, cx| this.roundup_step(true, cx))));
        let footer = (!summary_shown && slide != Slide::Card(RoundupCard::Summary)).then(|| {
            let share = div()
                .id("roundup-share")
                .flex()
                .items_center()
                .h(t.s(ROUNDUP_BUTTON_H))
                .px(t.s(ROUNDUP_BUTTON_PAD))
                .rounded_full()
                .bg(gpui::white())
                .text_color(gpui::black())
                .text_size(t.text(TEXT_LG))
                .font_weight(PRIMARY_BUTTON_WEIGHT)
                .cursor_pointer()
                .occlude()
                .child(tr("Share"))
                .stop(&t)
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| this.open_roundup_share(event, cx)));
            div().absolute().left_0().right_0().bottom(t.s(ROUNDUP_BOTTOM)).flex().justify_center().child(share)
        });
        let (summary_in, summary_ticker) = crate::ui::ease_to(("roundup-summary", 1usize), summary_shown, ROUNDUP_FADE, motion::EASE_IN_OUT);
        let summary = (summary_in > 0.0).then(|| {
            let page = page.clone();
            div().absolute().inset_0().opacity(summary_in).child(self.render_summary(&page, layout, window, cx))
        });
        Some(
            div()
                .id("roundup-story")
                .absolute()
                .inset_0()
                .occlude()
                .bg(Srgb::hex(ROUNDUP_FIELD_BASE).hsla(1.0))
                .on_hover(cx.listener(|this, on: &bool, _, cx| {
                    if this.roundup.hovering != *on {
                        this.roundup.hovering = *on;
                        cx.notify();
                    }
                }))
                .child(roundup_field::element(program, frame))
                .child(zones)
                .child(stage)
                .child(summary_ticker)
                .children(summary)
                .child(steps)
                .children(footer)
                .child(div().absolute().top_0().left_0().right_0().px(t.s(GUTTER)).flex().flex_col().gap(t.s(ROUNDUP_HEAD_GAP)).text_color(gpui::white()).child(head_row).child(bars))
                .into_any_element(),
        )
    }

    fn roundup_pictures_ready(&mut self, slide: Slide, page: &RoundupPage, device_f: f32, cx: &mut Context<Self>) -> bool {
        let Some(story) = self.roundup.story.as_ref() else { return true };
        let order: Vec<Slide> = std::iter::once(slide).chain(story.slides.iter().copied().filter(|s| *s != slide)).collect();
        let mut ready = true;
        for (n, each) in order.into_iter().enumerate() {
            let pieces = crate::roundup_slides::layout(each, &Moment { page, s: ROUNDUP_BUILD_END, reduced: true, clock: 0.0, listener: None });
            for p in &pieces {
                if let Kind::Art { key: Some(key), turn, radius, side, .. } = &p.kind {
                    let ok = if *turn != 0.0 { self.roundup_turned(key, *side, *radius, *turn, device_f, cx).is_some() || matches!(self.roundup.turned.get(&turned_id(key, *side, *radius, *turn, device_f)), Some(Turned::Missing)) } else { self.thumb_settled(key, (side * device_f).round() as u32) };
                    if n == 0 {
                        ready &= ok;
                    }
                }
            }
        }
        ready
    }

    fn paint_slide(&mut self, pieces: &[Piece], inks: &Inks, f: f32, origin: gpui::Point<Pixels>, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let device_f = f * layout.scale;
        let mut layer = div().absolute().left(origin.x).top(origin.y).w(px(ROUNDUP_SLIDE.0 * BASE_SCALE * f)).h(px(ROUNDUP_SLIDE.1 * BASE_SCALE * f));
        for p in pieces {
            let (x, y, w, h) = (px(p.x * f), px(p.y * f), px(p.w * f), px(p.h * f));
            let place = || div().absolute().left(x).top(y).w(w).h(h);
            let el: AnyElement = match &p.kind {
                Kind::Text { text, font, size, ink, opacity, glow } => {
                    let color = inks.of(*ink);
                    let line = |alpha: f32| {
                        let d = div().absolute().left(x).top(y).h(h).line_height(h).text_size(px(size * f)).whitespace_nowrap().text_color(color.hsla(alpha)).child(text.clone());
                        match font {
                            Font::Display => d.font_family(crate::assets::DISPLAY_FAMILY),
                            Font::Medium => d.font_weight(ROUNDUP_TEXT_WEIGHT),
                            Font::Bold => d.font_weight(ROUNDUP_LABEL_WEIGHT),
                        }
                    };
                    if *glow > 0.0 {
                        let mut group = div().absolute().inset_0().opacity(p.alpha);
                        for (radius, strength) in ROUNDUP_GLOW {
                            group = group.child(div().absolute().inset_0().blur(px(radius * f)).child(line(strength * glow)));
                        }
                        group.child(line(*opacity)).into_any_element()
                    } else {
                        line(*opacity).opacity(p.alpha).into_any_element()
                    }
                }
                Kind::Art { key, round, radius, turn, side } => {
                    if *turn != 0.0 {
                        match key.as_ref().and_then(|k| self.roundup_turned(k, *side, *radius, *turn, device_f, cx)) {
                            Some((image, room)) => crate::ui::image(image).absolute().left(px((p.x - room) * f)).top(px((p.y - room) * f)).w(px((p.w + room * 2.0) * f)).h(px((p.h + room * 2.0) * f)).opacity(p.alpha).into_any_element(),
                            None => place().into_any_element(),
                        }
                    } else {
                        let image = key.as_ref().and_then(|k| self.thumb_faded(k, (side * device_f).round() as u32));
                        let shape = place().overflow_hidden().opacity(p.alpha);
                        let shape = if *round { shape.rounded_full() } else { shape.rounded(px(radius * f)) };
                        match image {
                            Some((image, fade)) => shape.child(crate::ui::image(image).size_full().opacity(fade)).into_any_element(),
                            None => shape.bg(white(0.15)).into_any_element(),
                        }
                    }
                }
                Kind::Rule => place().h(px(1.0)).bg(inks.dim.hsla(ROUNDUP_RULE * p.alpha)).into_any_element(),
                Kind::Mark { trim, halo } => {
                    let ink = inks.display;
                    let stroke = |width: f32, alpha: f32, trim: f32| {
                        let side = p.w * f;
                        gpui::canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let mut b = gpui::PathBuilder::stroke(px(width));
                                const STEPS: usize = 192;
                                let end = (STEPS as f32 * trim.clamp(0.0, 1.0)).round() as usize;
                                for i in 0..=end {
                                    let (mx, my) = crate::roundup_slides::mark_point(i as f32 / STEPS as f32 * std::f32::consts::TAU, side, crate::roundup_slides::MARK_STROKE);
                                    let at = bounds.origin + point(px(mx), px(my));
                                    if i == 0 { b.move_to(at) } else { b.line_to(at) }
                                }
                                if end > 0
                                    && let Ok(path) = b.build()
                                {
                                    window.paint_path(path, ink.hsla(alpha));
                                }
                            },
                        )
                        .absolute()
                        .inset_0()
                    };
                    let side = p.w;
                    let mut mark = place().opacity(p.alpha);
                    if *halo > 0.0 {
                        mark = mark
                            .child(div().absolute().inset_0().blur(px(side * 0.045 * f)).child(stroke(6.0 * f, 0.75 * halo, *trim)))
                            .child(div().absolute().inset_0().blur(px(side * 0.16 * f)).child(stroke(8.0 * f, 0.3 * halo, *trim)));
                    }
                    mark.child(stroke(4.0 * f, 1.0, *trim)).into_any_element()
                }
                Kind::Laps { globe, station } => {
                    let side = p.w;
                    let (left, top) = (p.x, p.y + (p.h - side) / 2.0);
                    let g = side * ROUNDUP_LAPS_GLOBE;
                    let st = side * ROUNDUP_LAPS_STATION;
                    let (sx, sy) = ROUNDUP_LAPS_STATION_AT;
                    let ink = inks.display.hsla(1.0);
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(p.alpha)
                        .child(crate::ui::icon(&t, "globe-hemisphere-west-regular", 1.0, ink).absolute().left(px((left + (side - g) / 2.0) * f)).top(px((top + (side - g) / 2.0) * f)).size(px(g * f)).opacity(*globe))
                        .child(crate::ui::icon(&t, "tabler-satellite", 1.0, ink).absolute().left(px((left + side * (0.5 + sx) - st / 2.0) * f)).top(px((top + side * (0.5 + sy) - st / 2.0) * f)).size(px(st * f)).opacity(*station))
                        .into_any_element()
                }
                Kind::Bars(heights) => {
                    let bar = p.w * 3.0 / 13.0;
                    let mut row = place().flex().flex_row().items_end().gap(px(p.w * 2.0 / 13.0 * f)).opacity(p.alpha);
                    for hh in heights {
                        row = row.child(div().w(px(bar * f)).h(px(p.h * hh * f)).rounded_full().bg(inks.display.hsla(1.0)));
                    }
                    row.into_any_element()
                }
            };
            layer = layer.child(el);
        }
        layer.into_any_element()
    }

    fn roundup_turned(&mut self, key: &SharedString, side: f32, radius: f32, degrees: f32, device_f: f32, cx: &mut Context<Self>) -> Option<(Arc<RenderImage>, f32)> {
        let id = turned_id(key, side, radius, degrees, device_f);
        match self.roundup.turned.get(&id) {
            Some(Turned::Drawn(image, room)) => return Some((image.clone(), *room)),
            Some(_) => return None,
            None => {}
        }
        let Some(library) = self.library.clone() else {
            self.roundup.turned.insert(id, Turned::Missing);
            return None;
        };
        self.roundup.turned.insert(id.clone(), Turned::Drawing);
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let drawn = cx
                .background_spawn(async move {
                    let cover = crate::roundup_export::cover_image(library.as_ref(), Some(&key), crate::thumb_cache::size_bucket((side * device_f).round() as u32))?;
                    crate::roundup_export::turned_art(&cover, side, radius, degrees, (0, 0.0, 0.0), device_f)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(slot) = this.roundup.turned.get_mut(&id) {
                    *slot = match drawn {
                        Some((image, room)) => Turned::Drawn(crate::art::into_render_image(image), room / device_f),
                        None => Turned::Missing,
                    };
                    cx.notify();
                }
            });
        })
        .detach();
        None
    }

    fn open_roundup_share(&mut self, event: &gpui::ClickEvent, cx: &mut Context<Self>) {
        let Some(story) = self.roundup.story.as_mut() else { return };
        story.set_paused(true);
        let exportable = story.slide() != Slide::Landed;
        let mut rows = Vec::new();
        if exportable {
            rows.push(MenuRow::item(tr("Copy This Card"), "copy-regular", |this, cx| this.copy_roundup_card(cx)));
            rows.push(MenuRow::item(tr("Save This Card…"), "arrow-square-down-regular", |this, cx| this.save_roundup(false, cx)));
            rows.push(MenuRow::Divider);
        }
        rows.push(MenuRow::item(tr("Save All Cards…"), "image-regular", |this, cx| this.save_roundup(true, cx)));
        self.open_toolbar_menu(rows, event, cx);
        cx.notify();
    }

    fn render_summary(&mut self, page: &Arc<RoundupPage>, layout: &Layout, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let choices = self.roundup.story.as_ref().map(|s| s.summary).unwrap_or_default();
        let top = t.s(TOPBAR_H + ROUNDUP_HEAD_GAP + ROUNDUP_BAR_H + ROUNDUP_BELOW_BARS);
        let room = layout.viewport.height - top - t.s(ROUNDUP_SUMMARY_BELOW);
        let (pw, ph) = ROUNDUP_EXPORT_POINTS;
        let s = (f32::from(room) / ph).max(ROUNDUP_SUMMARY_MIN);
        let image = self.summary_picture(page, choices, s * layout.scale, cx);
        let face = div()
            .w(px(pw * s))
            .h(px(ph * s))
            .flex_none()
            .rounded(t.s(R_LG))
            .overflow_hidden()
            .shadow(vec![crate::ui::shadow_roundup_art(&t)])
            .when_some(image, |d, image| d.child(crate::ui::image(image).size_full()));
        let toolbar = self.summary_toolbar(choices, window, cx);
        div().absolute().inset_0().pt(top).flex().flex_col().items_center().gap(t.s(ROUNDUP_SUMMARY_GAP)).child(face).child(toolbar).into_any_element()
    }

    fn summary_picture(&mut self, page: &Arc<RoundupPage>, choices: crate::roundup_face::Choices, k: f32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let name = self.library.as_ref().and_then(|l| l.account()).map(|a| a.username.to_string());
        let accent = self.theme.accent;
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        let key = SummaryKey { choices, width: (ROUNDUP_EXPORT_POINTS.0 * k).round() as u32, accent: byte(accent.r) << 16 | byte(accent.g) << 8 | byte(accent.b), title: title_for(page, name.as_deref()) };
        let drawn = self.roundup.summary.as_ref().is_some_and(|(at, _)| *at == key);
        if !drawn
            && self.roundup.summary_pending.as_ref() != Some(&key)
            && let Some(library) = self.library.clone()
        {
            self.roundup.summary_pending = Some(key.clone());
            let labels = crate::roundup_export::Labels::now(page, name.as_deref(), accent, choices, roundup_art_px());
            let page = page.clone();
            cx.spawn(async move |this, cx| {
                let image = cx.background_spawn(async move { crate::roundup_face::render(&page, &labels, library.as_ref(), k).map(|p| crate::roundup_export::to_image(&p)) }).await;
                let _ = this.update(cx, |this, cx| {
                    if this.roundup.summary_pending.as_ref() == Some(&key) {
                        this.roundup.summary_pending = None;
                    }
                    if let Some(image) = image {
                        if let Some((_, old)) = this.roundup.summary.replace((key, crate::art::into_render_image(image))) {
                            this.roundup.retired.push(old);
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.roundup.summary.as_ref().map(|(_, image)| image.clone())
    }

    fn summary_toolbar(&mut self, choices: crate::roundup_face::Choices, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::roundup_face::{Lists, Look, Source, Style};
        let t = self.theme;
        let open = self.roundup.tool_open;
        let by_artist = choices.source == Source::Artist;
        let style = |s: Style| trf("Style: {name}", &[("name", s.name())]);
        let look = |l: Look| trf("Look: {name}", &[("name", l.name())]);
        let source = |artist: bool| if artist { tr("Top Artist") } else { tr("Top Album") }.to_string();
        let tools: [(&'static str, String, Vec<String>); 4] = [
            ("circle-half-regular", style(choices.style), Style::ALL.map(style).to_vec()),
            (if by_artist { "user-circle-regular" } else { "stack-regular" }, source(by_artist), vec![source(true), source(false)]),
            ("squares-four-regular", look(choices.look), Look::ALL.map(look).to_vec()),
            ("list-bullets-regular", choices.lists.name().to_string(), Lists::ALL.map(|l| l.name().to_string()).to_vec()),
        ];
        let mut bar = glass_pill(&t).occlude();
        for (i, (glyph, label, every)) in tools.into_iter().enumerate() {
            let store = self.bounds_store(&format!("roundup-tool-{i}"));
            let widest = every.iter().map(|l| crate::ui::text_width(window, l, t.text(TEXT_SM), BUTTON_WEIGHT)).fold(px(0.0), |a, b| a.max(b));
            let button = crate::ui::glass_menu_button(&t, ("roundup-tool", i), label, widest, glyph, open == Some(i)).relative().child(crate::ui_controls::track_bounds(store)).stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                this.roundup.tool_open = if this.roundup.tool_open == Some(i) { None } else { Some(i) };
                cx.notify();
            }));
            bar = bar.child(button);
        }
        let save = icon_button(&t, "roundup-summary-save", tr("Save Image…"), "arrow-square-down-regular", false).stop(&t).on_click(cx.listener(|this, _, _, cx| this.save_roundup(false, cx)));
        let again = icon_button(&t, "roundup-again", tr("Watch Again"), "arrow-counter-clockwise-regular", false).stop(&t).on_click(cx.listener(|this, _, _, cx| {
            if let Some(s) = this.roundup.story.as_mut() {
                s.restart();
            }
            this.roundup.tool_open = None;
            cx.notify();
        }));
        let ink = t.on_accent.hsla(1.0);
        let copy = crate::ui_controls::small_action(&t, crate::ui_controls::primary_action(&t, "roundup-copy", true))
            .ml(t.s(ROUNDUP_TOOL_LEAD))
            .child(crate::ui::icon(&t, "copy-regular", CHIP_GLYPH, ink))
            .child(tr("Copy"))
            .stop(&t)
            .on_click(cx.listener(|this, _, _, cx| this.copy_roundup_card(cx)));
        bar = bar.child(divider(&t)).child(save).child(again).child(copy);
        let pop = open.map(|i| self.summary_popover(i, choices, window, cx));
        div().flex_none().child(bar).children(pop).into_any_element()
    }

    fn summary_popover(&mut self, i: usize, choices: crate::roundup_face::Choices, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::roundup_face::{Lists, Look, PosterHead, Source, Style};
        use crate::ui_controls::segmented_glass;
        let t = self.theme;
        let content = match i {
            0 => segmented_glass(&t, "roundup-style", choices.style, &Style::ALL.map(|s| (s, s.name())), true, cx, |this, v, cx| this.set_summary(cx, |c| c.style = v)),
            1 => segmented_glass(&t, "roundup-source", choices.source, &[(Source::Artist, tr("Top Artist")), (Source::Album, tr("Top Album"))], true, cx, |this, v, cx| this.set_summary(cx, |c| c.source = v)),
            2 => div()
                .flex()
                .flex_col()
                .items_center()
                .gap(t.s(ROUNDUP_TOOL_POP_GAP))
                .child(segmented_glass(&t, "roundup-look", choices.look, &Look::ALL.map(|l| (l, l.name())), true, cx, |this, v, cx| this.set_summary(cx, |c| c.look = v)))
                .when(choices.look == Look::Poster, |d| {
                    d.child(segmented_glass(&t, "roundup-poster-head", choices.poster_head, &[(PosterHead::Roundup, tr("Roundup Title")), (PosterHead::Picture, tr("Picture Name"))], true, cx, |this, v, cx| {
                        this.set_summary(cx, |c| c.poster_head = v)
                    }))
                }),
            _ => segmented_glass(&t, "roundup-lists", choices.lists, &Lists::ALL.map(|l| (l, l.name())), true, cx, |this, v, cx| this.set_summary(cx, |c| c.lists = v)),
        };
        let button = *self.bounds_store(&format!("roundup-tool-{i}")).borrow();
        let panel = crate::ui::float_panel(&t)
            .id("roundup-tool-pop")
            .p(t.s(ROUNDUP_TOOL_POP_PAD))
            .child(content)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let shield = div().id("roundup-tool-shield").w(window.viewport_size().width).h(window.viewport_size().height).occlude().on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.roundup.tool_open = None;
                cx.notify();
            }),
        );
        let shield = gpui::deferred(gpui::anchored().position(point(px(0.0), px(0.0))).child(shield)).with_priority(8);
        let pop = gpui::deferred(
            gpui::anchored()
                .position(point(button.center().x, button.top() - t.s(ROUNDUP_TOOL_POP_GAP)))
                .anchor(gpui::Anchor::BottomCenter)
                .snap_to_window_with_margin(self.float_margin_by(t.s(ROUNDUP_TOOL_POP_GAP)))
                .child(panel),
        )
        .with_priority(9);
        div().child(shield).child(pop).into_any_element()
    }

    fn set_summary(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut crate::roundup_face::Choices)) {
        if let Some(story) = self.roundup.story.as_mut() {
            change(&mut story.summary);
        }
        cx.notify();
    }


    fn roundup_picture_job(&mut self) -> Option<(Arc<RoundupPage>, usize, Slide, crate::roundup_export::Labels, Arc<dyn crate::model::Library>)> {
        let name = self.library.as_ref().and_then(|l| l.account()).map(|a| a.username.to_string());
        let accent = self.theme.accent;
        let library = self.library.clone()?;
        let art_px = roundup_art_px();
        let story = self.roundup.story.as_mut()?;
        story.set_paused(true);
        let labels = crate::roundup_export::Labels::now(&story.page, name.as_deref(), accent, story.summary, art_px);
        Some((story.page.clone(), story.index, story.slide(), labels, library))
    }

    pub fn copy_roundup_card(&mut self, cx: &mut Context<Self>) {
        let Some((page, _, slide, labels, library)) = self.roundup_picture_job() else { return };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let png = cx.background_spawn(async move { crate::roundup_export::render_png(slide, &page, &labels, library.as_ref()) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(png) = png {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, png)));
                    this.show_toast(tr("Copied"), cx);
                }
            });
        })
        .detach();
    }

    pub fn save_roundup(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.roundup.saving {
            return;
        }
        let Some(exportable) = self.roundup.story.as_ref().map(Story::exportable) else { return };
        let Some((page, index, slide, labels, library)) = self.roundup_picture_job() else { return };
        cx.notify();
        let place = |i: usize| exportable.iter().position(|(at, _)| *at == i).unwrap_or(0);
        let cards: Vec<(usize, Slide)> = if all { exportable.iter().map(|(i, s)| (place(*i), *s)).collect() } else { vec![(place(index), slide)] };
        let title = labels.title.clone();
        let file_name = move |place: usize| format!("{title} {:02}.png", place + 1);
        let test_dir = crate::core_library::read_only_run().then(|| std::env::var_os("NAVIA_TEST_ROUNDUP_DIR")).flatten().map(std::path::PathBuf::from);
        let start = directories::UserDirs::new().and_then(|d| d.picture_dir().map(|p| p.to_path_buf()).or_else(|| Some(d.home_dir().to_path_buf()))).unwrap_or_default();
        let receiver = test_dir.is_none().then(|| {
            if all {
                cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(tr("Save All Cards").into()) })
            } else {
                let (tx, rx) = futures::channel::oneshot::channel();
                let asked = cx.prompt_for_new_path(&start, Some(&file_name(place(index))));
                cx.background_spawn(async move {
                    let _ = tx.send(asked.await.map(|r| r.map(|p| p.map(|p| vec![p]))).unwrap_or(Ok(None)));
                })
                .detach();
                rx
            }
        });
        self.roundup.saving = true;
        cx.spawn(async move |this, cx| {
            let target = match (test_dir, receiver) {
                (Some(dir), _) => Some(dir),
                (None, Some(receiver)) => match receiver.await {
                    Ok(Ok(Some(paths))) => paths.into_iter().next(),
                    Ok(Err(error)) => {
                        let _ = this.update(cx, |this, cx| this.show_toast(trf("Couldn't open a file picker: {error}", &[("error", &error.to_string())]), cx));
                        None
                    }
                    _ => None,
                },
                _ => None,
            };
            let Some(target) = target else {
                let _ = this.update(cx, |this, _| this.roundup.saving = false);
                return;
            };
            let names: Vec<String> = cards.iter().map(|(i, _)| file_name(*i)).collect();
            let into_folder = all || target.is_dir();
            let saved = cx
                .background_spawn(async move {
                    let mut saved = 0usize;
                    for ((_, slide), name) in cards.into_iter().zip(names) {
                        let path = if into_folder { target.join(name) } else { target.clone() };
                        if let Some(png) = crate::roundup_export::render_png(slide, &page, &labels, library.as_ref())
                            && std::fs::write(path, png).is_ok()
                        {
                            saved += 1;
                        }
                    }
                    saved
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.roundup.saving = false;
                let note = if saved == 0 { tr("Couldn't save the pictures.").to_string() } else { trn("Saved {count} picture", "Saved {count} pictures", saved) };
                this.show_toast(note, cx);
            });
        })
        .detach();
    }
}

fn roundup_art_px() -> u32 {
    crate::thumb_cache::size_bucket((ROUNDUP_ART * BASE_SCALE * ROUNDUP_SLIDE_EXPORT_SCALE).round() as u32)
}

fn turned_id(key: &SharedString, side: f32, radius: f32, degrees: f32, device_f: f32) -> String {
    format!("{key}:{side:.1}:{radius:.1}:{degrees}:{device_f:.3}")
}
