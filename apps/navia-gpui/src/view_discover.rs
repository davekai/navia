
use crate::ui::FullTextTip;
use crate::i18n::{tr, trf};
use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, SharedString, div, px, relative};

use crate::pages::{Block, CardItem, DiscoverTab, PageMetrics, Route};
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::ui::{divider, glass_pill, icon};
use crate::view_album::text_button;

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

    /// `key`'s picture blurred behind a card of this size.
    fn hero_glow(&mut self, key: &SharedString, width: f32, height: f32, scale: f32, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        // it's smooth, so half the screen's pixels carry it.
        let pixels = |v: f32| (f32::from(t.s(v)) * scale / 2.0).round() as u32;
        let image = self.bake_for(crate::art::BakeKind::HeroGlow, key, pixels(width), pixels(height), cx);
        let (shown, ticker) = crate::ui::ease_to(SharedString::from(format!("hero-glow:{key}")), image.is_some(), crate::theme::motion::ART_FADE, crate::theme::motion::EASE);
        div().absolute().inset_0().child(ticker).children(image.map(|image| crate::ui::image(image).size_full().opacity(HERO_GLOW_OPACITY * shown)))
    }

    fn render_features(&mut self, features: &[NewFeature], layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let main = f32::from(layout.main_width) / t.token_scale();
        let single = main <= BREAK_COMPACT;
        let columns = if single { 1.0 } else { features.len().max(1) as f32 };
        let card_w = (main - 2.0 * m.gutter - FEATURE_GAP * (columns - 1.0)) / columns;
        let mut row = div().flex().w_full().px(t.s(m.gutter)).gap(t.s(FEATURE_GAP));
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
            let glow = self.hero_glow(&key, card_w, FEATURE_H, layout.scale, cx);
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
                    .child(div().text_size(t.text(TEXT_SM)).font_weight(LABEL_WEIGHT).text_color(t.t2()).child(feature.label.to_uppercase()))
                    .child(div().mt(t.s(4.0)).text_size(t.text(TEXT_FEATURE)).font_weight(EMPHASIS_WEIGHT).truncate().id("name").child(title.clone()).full_text_tip(&t, title))
                    .child(div().mb(t.s(14.0)).text_size(t.text(TEXT_FEATURE)).font_weight(STRONG_WEIGHT).text_color(t.t2()).truncate().id("artist").child(artist.clone()).full_text_tip(&t, artist))
                    .child(
                        div()
                            .relative()
                            .h(t.s(FEATURE_H))
                            .rounded(t.s(R_MD))
                            .overflow_hidden()
                            .bg(tint.hsla(1.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(glow)
                            .when_some(cover, |d, (cover, fade)| {
                                d.child(crate::ui::hero_art_frame(&t, R_SM, crate::ui::image(cover).size(t.s(FEATURE_H * 0.8)).rounded(t.s(R_SM))).opacity(fade))
                            }),
                    )
                    .child(crate::ui::card_track(&group)),
            );
        }
        row.into_any_element()
    }

    fn build_radio(&mut self, m: PageMetrics, _layout: &Layout) -> Vec<Block> {
        let stations = self.library.as_ref().map(|l| l.radio_stations()).unwrap_or_default();
        if stations.is_empty() {
            return vec![Shell::plain_block(|this, _, _, _| this.library_empty_state("broadcast-regular", tr("No radio stations"), "", false).into_any_element())];
        }
        let mut sections: Vec<Vec<Block>> = Vec::new();
        let last = self.prefs.last_station.clone();
        let on_air = self.player.station.clone().or_else(|| last.and_then(|url| stations.iter().find(|s| s.url.as_ref() == url).cloned()));
        if let Some(station) = on_air {
            sections.push(vec![Shell::plain_block(move |this, layout, _, cx| this.render_on_air(&station, layout, cx))]);
        }
        let list = stations.clone();
        sections.push(vec![Shell::plain_block(move |this, layout, _, cx| this.render_station_list(&list, layout, cx))]);
        Shell::sections(m.section_gap, sections)
    }

    /// a station's picture: the server's cover, else its homepage's icon, else the radio glyph.
    fn station_art(&mut self, station: &crate::model::RadioStation, side: f32, radius: f32, scale: f32) -> AnyElement {
        let t = self.theme;
        let image = station.art().and_then(|key| self.thumb_faded(&key, (f32::from(t.s(side)) * scale).round() as u32));
        let frame = div().flex_none().size(t.s(side)).rounded(t.s(radius)).overflow_hidden().bg(t.hover()).flex().items_center().justify_center();
        match image {
            Some((image, fade)) => frame.child(crate::ui::image(image).size_full().opacity(fade)).into_any_element(),
            None => frame.child(icon(&t, "broadcast-regular", side * 0.45, t.t2())).into_any_element(),
        }
    }

    /// the playing or last played station, big: ON AIR, PAUSED or LAST PLAYED, the song the stream names, and its controls.
    fn render_on_air(&mut self, station: &crate::model::RadioStation, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let on = self.player.station.as_ref().is_some_and(|s| s.id == station.id);
        let playing = on && self.player.playing;
        let title = if playing { self.core.as_ref().and_then(|c| c.player.stream_title()) } else { None };
        let facts = station_facts(self.player.station_facts.get(&station.url), station.home_host.as_ref());
        let tint = station.art().map(|key| self.album_tint(&key)).unwrap_or(t.accent);
        let width = f32::from(layout.main_width) / t.token_scale() - 2.0 * m.gutter;
        let glow = station.art().map(|key| self.hero_glow(&key, width, STATION_HERO_ART + 2.0 * STATION_HERO_PAD, layout.scale, cx));
        let art = self.station_art(station, STATION_HERO_ART, R_SM, layout.scale);
        let (toggle, stop, menu) = (station.clone(), station.clone(), station.clone());
        let label = if playing { tr("Pause") } else { tr("Play") };
        let mut play = glass_pill(&t).child(
            text_button(&t, "on-air-play", if playing { "pause-fill" } else { "play-fill" }, label, true).stop(&t).on_click(cx.listener(move |this, _, _, cx| this.core_play_or_toggle_station(toggle.clone(), cx))),
        );
        if on {
            play = play.child(divider(&t)).child(crate::ui::icon_button(&t, "on-air-stop", tr("Stop Station"), "stop-fill", false).stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                let _ = &stop;
                this.core_stop_station(cx)
            })));
        }
        let home = station.home_page_url.clone().map(|url| {
            glass_pill(&t).child(text_button(&t, "on-air-home", "arrow-up-right-regular", tr("Homepage"), true).stop(&t).on_click(move |_, _, cx| cx.open_url(&url)))
        });
        let mut label_row = div().flex().flex_row().items_center().gap(t.s(STATION_HERO_LINE_GAP));
        if playing {
            label_row = label_row.child(div().size(t.s(STATION_LIVE_DOT)).rounded_full().bg(crate::color::Srgb::hex(crate::theme::STATION_ON_AIR).hsla(1.0)));
        }
        label_row = label_row.child(div().text_size(t.text(TEXT_SM)).font_weight(LABEL_WEIGHT).text_color(t.t2()).child(match (on, playing) {
            (true, true) => tr("On Air"),
            (true, false) => tr("Paused"),
            (false, _) => tr("Last Played"),
        }.to_uppercase()));
        let name = station.name.clone();
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .gap(t.s(STATION_HERO_LINE_GAP))
            .child(label_row)
            .child(div().id("on-air-name").text_size(t.text(STATION_HERO_TITLE)).font_weight(TITLE_WEIGHT).truncate().child(name.clone()).full_text_tip(&t, name))
            .when_some(title, |d, title| {
                let title = SharedString::from(title);
                d.child(div().flex().flex_row().items_center().gap(t.s(8.0)).min_w(px(0.0)).child(icon(&t, "music-note-fill", 16.0, t.t1())).child(div().id("on-air-title").text_size(t.text(TEXT_LG)).font_weight(EMPHASIS_WEIGHT).truncate().child(title.clone()).full_text_tip(&t, title)))
            })
            .when(!facts.is_empty(), |d| d.child(div().text_size(t.text(TEXT_MD)).text_color(t.t2()).truncate().child(facts)))
            .child(div().flex().flex_row().gap(t.s(BAR_TOOL_GAP)).mt(t.s(STATION_HERO_LINE_GAP)).child(play).children(home));
        div()
            .px(t.s(m.gutter))
            .child(
                div()
                    .id("on-air")
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(STATION_HERO_PAD))
                    .p(t.s(STATION_HERO_PAD))
                    .rounded(t.s(R_LG))
                    .overflow_hidden()
                    .bg(tint.mix(crate::color::Srgb::hex(0), STATION_HERO_SHADE).hsla(1.0))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_menu(this.station_rows(menu.clone()), event.position, false, cx)))
                    .children(glow)
                    .child(crate::ui::hero_art_frame(&t, R_SM, art))
                    .child(text),
            )
            .into_any_element()
    }

    /// every station as a row, grouped by a shared name or homepage, narrowed by the page's search.
    fn render_station_list(&mut self, stations: &[crate::model::RadioStation], layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let pairs: Vec<(&str, Option<&str>)> = stations.iter().map(|s| (s.name.as_ref(), s.home_page_url.as_deref())).collect();
        let groups = navia_core::internet_radio::group(&pairs);
        let named = groups.iter().any(|g| g.name.is_some());
        let needle = navia_core::library::text::Needle::new(&self.station_query);
        let heading = self.section_title(tr("Stations").into(), None, cx);
        let count = crate::i18n::trn("{count} station", "{count} stations", stations.len());
        let search = self.search_pill(tr("Search Stations"), self.station_query.clone(), cx);
        let mut page = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(SHELF_HEAD_GAP))
                    .px(t.s(m.gutter))
                    .pb(t.s(SHELF_HEAD_GAP))
                    .child(div().flex_1().min_w(px(0.0)).child(heading).child(div().mt(t.s(2.0)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(count)))
                    .child(search),
            );
        let mut list = div().flex().flex_col().px(t.s(m.gutter));
        let mut shown = 0;
        let mut ix = 0;
        for group in &groups {
            let rows: Vec<(usize, &String)> = group.members.iter().zip(&group.short_names).filter(|(i, _)| needle.matches_any([stations[**i].name.as_ref(), stations[**i].home_host.as_deref().unwrap_or("")])).map(|(i, n)| (*i, n)).collect();
            if rows.is_empty() {
                continue;
            }
            shown += rows.len();
            if groups.len() > 1 {
                let name: SharedString = group.name.clone().map(Into::into).unwrap_or_else(|| if named { tr("Other Stations") } else { tr("Stations") }.into());
                let icon_el = group.name.as_ref().and(stations[rows[0].0].art()).map(|_| self.station_art(&stations[rows[0].0], STATION_GROUP_ICON, R_SM, layout.scale));
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(SPLIT_ROW_GAP))
                        .pt(t.s(STATION_GROUP_TOP))
                        .pb(t.s(STATION_GROUP_BOTTOM))
                        .children(icon_el)
                        .child(div().text_size(t.text(TEXT_LG)).font_weight(HEADING_WEIGHT).child(name))
                        .child(div().text_color(t.t3()).child(rows.len().to_string())),
                );
            }
            let len = rows.len();
            for (k, (i, short)) in rows.into_iter().enumerate() {
                let station = stations[i].clone();
                let on = self.player.station.as_ref().is_some_and(|s| s.id == station.id);
                let line: SharedString = if on {
                    if self.player.playing { self.core.as_ref().and_then(|c| c.player.stream_title()).unwrap_or_else(|| tr("Playing now").to_string()).into() } else { tr("Paused").into() }
                } else {
                    station.home_host.clone().unwrap_or_else(|| tr("Internet radio").into())
                };
                let genre = self.player.station_facts.get(&station.url).and_then(|f| f.genre.clone());
                let art = self.station_art(&station, SPLIT_ART, R_SM, layout.scale);
                let (play, menu) = (station.clone(), station.clone());
                let row = self
                    .split_row("station-row", ix, on, k + 1 == len, art, short.clone().into(), line, cx, move |this, cx| this.core_play_or_toggle_station(play.clone(), cx))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_menu(this.station_rows(menu.clone()), event.position, false, cx)))
                    .when_some(genre, |d, genre| d.child(div().flex_1()).child(div().relative().flex_none().text_color(t.t3()).child(genre)));
                list = list.child(row);
                ix += 1;
            }
        }
        if shown == 0 {
            let query = self.station_query.trim().to_string();
            page = page.child(self.empty_state("magnifying-glass-regular", tr("No stations match"), trf("No stations match “{query}”.", &[("query", &query)]), true));
        }
        page.child(list).into_any_element()
    }
}

/// genre, format, bit rate and host, as far as the stream and the server say.
fn station_facts(facts: Option<&navia_core::audio::live::StreamFacts>, host: Option<&SharedString>) -> String {
    let bitrate = facts.and_then(|f| f.bitrate).map(|b| trf("{n} kbps", &[("n", &b.to_string())]));
    [facts.and_then(|f| f.genre.clone()), facts.and_then(|f| f.format.clone()), bitrate, host.map(|h| h.to_string())].into_iter().flatten().collect::<Vec<_>>().join(" • ")
}

use navia_core::library::home::DISCOVER_RECENT_ALBUMS as RECENT_ALBUMS;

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
