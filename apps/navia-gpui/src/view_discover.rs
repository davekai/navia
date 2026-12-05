
use crate::ui::FullTextTip;
use crate::i18n::{tr, trf};
use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, FontWeight, SharedString, div, px, relative};

use crate::pages::{Block, CardItem, DiscoverTab, PageMetrics, Route};
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::ui::icon;

impl Shell {
    pub fn build_discover(&mut self, tab: DiscoverTab, layout: &Layout) -> Vec<Block> {
        let m = PageMetrics::of(layout);
        match tab {
            DiscoverTab::ForYou => self.build_for_you(m, layout),
            DiscoverTab::New => self.build_new(m, layout),
            DiscoverTab::Radio => self.build_radio(m, layout),
        }
    }

    fn build_new(&mut self, m: PageMetrics, layout: &Layout) -> Vec<Block> {
        use navia_core::library::new_releases::{Facts, pick};
        use navia_core::library::taste::{local_day, now_unix};
        let albums = self.albums.clone();
        let today = local_day(now_unix());
        let releases = pick(0..albums.len() as u32, |i| {
            let a = &albums[*i as usize];
            Facts { release_day: a.release_day, year: (a.year > 0).then_some(a.year as i32), added: a.added }
        }, today);
        let upcoming = self.upcoming_home_list();
        let mut recent: Vec<u32> = (0..albums.len() as u32).collect();
        recent.sort_by_key(|i| std::cmp::Reverse(albums[*i as usize].added));
        recent.truncate(RECENT_ALBUMS);
        let features = NewFeature::pick(&albums, &releases.albums, releases.year, &upcoming, &recent);
        if features.is_empty() {
            return vec![Shell::plain_block(|this, _, _, _| this.library_empty_state("music-notes-regular", tr("Nothing here yet"), "", false).into_any_element())];
        }
        let featured_albums: Vec<u32> = features.iter().filter_map(|f| match f.kind { NewFeatureKind::Album(ix) => Some(ix), _ => None }).collect();
        let featured_upcoming: Vec<u64> = features.iter().filter_map(|f| match &f.kind { NewFeatureKind::Upcoming(u) => Some(u.id), _ => None }).collect();
        let features = std::rc::Rc::new(features);
        let mut sections: Vec<Vec<Block>> = vec![vec![Shell::plain_block(move |this, layout, _, cx| this.render_features(&features, layout, cx))]];
        let released = releases.year.is_none();
        let shelf: Vec<CardItem> = releases.albums.iter().filter(|ix| !featured_albums.contains(ix)).map(|index| CardItem::Album { index: *index, by_artist: false, released }).collect();
        let mut new_releases = self.shelf_block(tr("New Releases"), None, shelf, false, 2);
        if let Some(year) = releases.year
            && let Some(Block::Shelf(shelf)) = new_releases.first_mut()
            && let Some(shelf) = std::rc::Rc::get_mut(shelf)
        {
            shelf.note = Some(trf("Released in {year}", &[("year", &year.to_string())]).into());
        }
        sections.push(new_releases);
        let upcoming: Vec<CardItem> = upcoming.into_iter().filter(|u| !featured_upcoming.contains(&u.id)).map(|album| CardItem::Upcoming { album: std::rc::Rc::new(album), tag: false }).collect();
        sections.push(self.shelf_block(tr("Upcoming"), None, upcoming, false, 1));
        let latest: Vec<u32> = recent.iter().take(40).filter_map(|i| self.album_tracks_cached(&albums[*i as usize].id).first().copied()).take(8).collect();
        if !latest.is_empty() {
            self.page_mini_artist = true;
            let mut block = vec![Self::section_heading(tr("Recently Added Songs").into())];
            block.extend(self.mini_blocks(latest, layout, false, Some(tr("Recently Added Songs"))));
            sections.push(block);
        }
        let rest: Vec<CardItem> = recent.iter().filter(|ix| !featured_albums.contains(ix)).map(|index| CardItem::Album { index: *index, by_artist: false, released: false }).collect();
        sections.push(self.shelf_block(tr("Recently Added Albums"), None, rest, false, 2));
        Shell::sections(m.section_gap, sections)
    }

    pub fn section_heading(title: SharedString) -> Block {
        Shell::plain_block(move |this, layout, _, cx| {
            let t = this.theme;
            let m = PageMetrics::of(layout);
            let heading = this.section_title(title.clone(), None, cx);
            div().px(t.s(m.gutter)).pb(t.s(SHELF_HEAD_GAP)).child(heading).into_any_element()
        })
    }

    pub fn section_heading_with_note(title: SharedString, note: SharedString) -> Block {
        Shell::plain_block(move |this, layout, _, cx| {
            let t = this.theme;
            let m = PageMetrics::of(layout);
            let heading = this.section_title(title.clone(), None, cx);
            div().px(t.s(m.gutter)).pb(t.s(SHELF_HEAD_GAP)).child(heading).child(div().mt(t.s(2.0)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(note.clone())).into_any_element()
        })
    }

    fn render_features(&mut self, features: &[NewFeature], layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let main = f32::from(layout.main_width) / t.token_scale();
        let single = main <= 760.0;
        let mut row = div().flex().w_full().px(t.s(m.gutter)).gap(t.s(13.0));
        row = if single { row.flex_col() } else { row.flex_row() };
        for (slot, feature) in features.iter().enumerate() {
            let (key, title, artist, route, menu, tint) = match &feature.kind {
                NewFeatureKind::Album(ix) => {
                    let Some(album) = self.albums.get(*ix as usize).cloned() else { continue };
                    let tint = self.album_tint(&album.id);
                    (album.id.clone(), album.name.clone(), album.artist.clone(), Route::Album(album.id.clone()), FeatureMenu::Album(album.id.clone()), tint)
                }
                NewFeatureKind::Upcoming(album) => (album.cover.clone(), album.title.clone(), album.artist.clone(), Route::Upcoming(album.id), FeatureMenu::Upcoming(album.clone()), crate::color::Srgb::hex(crate::theme::TINT_FALLBACK)),
            };
            let cover_px = (f32::from(t.s(240.0)) * layout.scale).round() as u32;
            let cover = self.thumb_faded(&key, cover_px);
            let wash = self.thumb_faded(&key, 24);
            let group = format!("feature-{slot}");
            row = row.child(
                crate::ui::press_dim(div().id(("feature", slot)))
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .line_height(relative(1.3))
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| match &menu {
                        FeatureMenu::Album(id) => this.open_album_menu(id.clone(), event.position, cx),
                        FeatureMenu::Upcoming(album) => this.open_menu_rows(this.upcoming_rows(album), event.position, cx),
                    }))
                    .child(div().text_size(t.text(TEXT_SM)).font_weight(FontWeight::SEMIBOLD).text_color(t.t2()).child(feature.label.to_uppercase()))
                    .child(div().mt(t.s(4.0)).text_size(t.text(TEXT_FEATURE)).font_weight(FontWeight::MEDIUM).truncate().id("name").child(title.clone()).full_text_tip(&t, title))
                    .child(div().mb(t.s(14.0)).text_size(t.text(TEXT_FEATURE)).font_weight(FontWeight::SEMIBOLD).text_color(t.t2()).truncate().id("artist").child(artist.clone()).full_text_tip(&t, artist))
                    .child(
                        div()
                            .relative()
                            .h(t.s(284.0))
                            .rounded(t.s(R_MD))
                            .overflow_hidden()
                            .bg(tint.hsla(1.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(wash, |d, (wash, fade)| d.child(crate::ui::image(wash).absolute().inset_0().size_full().opacity(HERO_GLOW_OPACITY * fade)))
                            .when_some(cover, |d, (cover, fade)| {
                                d.child(crate::ui::hero_art_frame(&t, R_SM, crate::ui::image(cover).size(t.s(284.0 * 0.8)).rounded(t.s(R_SM))).opacity(fade))
                            }),
                    )
                    .child(crate::ui::card_track(&group)),
            );
        }
        row.into_any_element()
    }

    fn build_radio(&mut self, m: PageMetrics, _layout: &Layout) -> Vec<Block> {
        let stations = self.library.as_ref().map(|l| l.radio_stations()).unwrap_or_default();
        let mut sections: Vec<Vec<Block>> = Vec::new();
        if !stations.is_empty() {
            let mut block = vec![Self::section_heading(tr("Stations").into())];
            block.push(Shell::plain_block(move |this, layout, _, cx| this.render_stations(&stations, layout, cx)));
            sections.push(block);
        }
        let page = Shell::sections(m.section_gap, sections);
        if page.is_empty() {
            return vec![Shell::plain_block(|this, _, _, _| this.library_empty_state("broadcast-regular", tr("No radio stations"), "", false).into_any_element())];
        }
        page
    }

    fn render_stations(&mut self, stations: &[crate::model::RadioStation], layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let mut wrap = div().flex().flex_wrap().gap(t.s(m.card_gap)).px(t.s(m.gutter));
        for (i, station) in stations.iter().enumerate() {
            let (selected, menu) = (station.clone(), station.clone());
            let label: SharedString = match self.player.station.as_ref().filter(|s| s.id == station.id) {
                Some(_) if self.player.playing => tr("Playing now").into(),
                Some(_) => tr("Paused").into(),
                None => tr("Internet radio").into(),
            };
            let group = format!("station-{i}");
            let (hover, ticker) = crate::ui::card_hover(&group, crate::theme::motion::FAST);
            wrap = wrap.child(
                crate::ui::press_dim(div().id(("station", i)))
                    .relative()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .w(t.s(300.0))
                    .h(t.s(150.0))
                    .p(t.s(16.0))
                    .rounded(t.s(R_MD))
                    .bg(gpui::linear_gradient(135.0, gpui::linear_color_stop(t.accent.hsla(1.0), 0.0), gpui::linear_color_stop(t.accent.mix(crate::color::Srgb::hex(0), 0.4).hsla(1.0), 1.0)))
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| this.core_play_or_toggle_station(selected.clone(), cx)))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_menu(this.station_rows(menu.clone()), event.position, false, cx)))
                    .child(div().text_size(t.text(TEXT_FEATURE)).font_weight(FontWeight::SEMIBOLD).truncate().id("name").child(station.name.clone()).full_text_tip(&t, station.name.clone()))
                    .child(div().text_color(t.t2()).child(label))
                    .child(
                        div()
                            .absolute()
                            .top(t.s(14.0))
                            .right(t.s(14.0))
                            .size(t.s(34.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(t.hover())
                            .opacity(hover)
                            .child(icon(&t, "play-fill", 16.0, t.t_on_art())),
                    )
                    .child(ticker)
                    .child(crate::ui::card_track(&group)),
            );
        }
        wrap.into_any_element()
    }
}

const RECENT_ALBUMS: usize = 22;

enum FeatureMenu {
    Album(SharedString),
    Upcoming(std::rc::Rc<crate::model::Upcoming>),
}

pub struct NewFeature {
    kind: NewFeatureKind,
    label: String,
}

enum NewFeatureKind {
    Album(u32),
    Upcoming(std::rc::Rc<crate::model::Upcoming>),
}

impl NewFeature {
    const COUNT: usize = 3;

    fn pick(albums: &[crate::model::Album], releases: &[u32], year: Option<i32>, upcoming: &[crate::model::Upcoming], recent: &[u32]) -> Vec<NewFeature> {
        let day = crate::i18n::fmt_day_month;
        let mut out: Vec<NewFeature> = releases
            .iter()
            .take(Self::COUNT)
            .map(|ix| {
                let when = albums[*ix as usize].release_day.map(day).or_else(|| year.map(|y| y.to_string())).unwrap_or_default();
                NewFeature { kind: NewFeatureKind::Album(*ix), label: trf("New Release • {date}", &[("date", &when)]) }
            })
            .collect();
        let room = Self::COUNT - out.len();
        out.extend(upcoming.iter().take(room).map(|album| {
            let when = navia_core::smart_editor::preview::days_from_iso(&album.release_date).map(day).unwrap_or_default();
            let vars = [("date", when.as_str())];
            let label = if crate::view_upcoming::TimeLeft::of(album).out { trf("Out Now • {date}", &vars) } else { trf("Coming • {date}", &vars) };
            NewFeature { kind: NewFeatureKind::Upcoming(std::rc::Rc::new(album.clone())), label }
        }));
        if !out.is_empty() {
            return out;
        }
        recent
            .iter()
            .take(Self::COUNT)
            .map(|ix| {
                let when = day(navia_core::library::taste::local_day(albums[*ix as usize].added));
                NewFeature { kind: NewFeatureKind::Album(*ix), label: trf("Recently Added • {date}", &[("date", &when)]) }
            })
            .collect()
    }
}
