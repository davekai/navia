//! The top bar: back and forward, title, center pill, and the Songs page controls.

use crate::i18n::{tr, trn};
use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, Pixels, SharedString, canvas, div, px};

use crate::persist::PlayerMode;
use crate::shell::{Layout, Route, Shell, SortKey};
use crate::theme::motion;
use crate::theme::size::*;
use crate::ui::{divider, glass_pill, icon, icon_button};
use crate::view_window_buttons::Side;

pub struct PageStep {
    pub search_query: String,
    albums_query: String,
    albums_part: Option<crate::model::ReleaseSection>,
    artists_query: String,
    playlists_query: String,
    playlists_kind: crate::view_playlists::PlaylistKind,
    playlists_scope: crate::view_playlists::PlaylistScope,
    top_range: Option<crate::model::TopRange>,
    album_query: String,
    album_filter: crate::view_album::SongFilter,
    playlist_query: String,
    playlist_filter: crate::view_album::SongFilter,
    liked_query: String,
    artist_query: String,
    genres_query: String,
    settings_query: String,
    album_filters: (navia_core::song_filters::FilterState, Vec<navia_core::song_filters::FilterId>),
    artist_filters: (navia_core::song_filters::FilterState, Vec<navia_core::song_filters::FilterId>),
    scroll: Option<gpui::ListOffset>,
    songs_y: f32,
}

const PILL_PAD: f32 = 4.0;
const PILL_TAB_H: f32 = 48.0;
const CORNER_GROUP_PAD: f32 = 4.0;

pub const NAV_GLIDE: &str = "nav-glide";

impl Shell {
    pub fn render_topbar(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.chrome_theme();
        let tokens_w = layout.tokens_w;
        let main_tokens = f32::from(layout.main_width) / t.token_scale();
        // Narrow windows give the left group its real width so the center pill can't cover it.
        let tight = main_tokens <= BREAK_STACK;
        let songs_page = self.route == Route::Songs;
        let settings_page = self.route == Route::Settings;
        let corner_buttons = (layout.mode != PlayerMode::Dock || !layout.player) && self.has_window_buttons(Side::Right);
        let pad_left = if layout.sidebar_in { GUTTER } else { WINDOW_CORNER_GAP };
        let pad_right = if corner_buttons { self.window_buttons_width(Side::Right) + WINDOW_CORNER_GAP * 2.0 } else { GUTTER };
        let search_bar = matches!(self.route, Route::Browse | Route::Search);
        let (left_store, fixed_store) = (self.bounds_store("bar-left"), self.bounds_store("bar-fixed"));
        let fit = search_bar.then(|| {
            let scale = t.token_scale();
            let left = f32::from(left_store.borrow().size.width) / scale;
            let fixed = f32::from(fixed_store.borrow().size.width) / scale + if corner_buttons { CORNER_GROUP_PAD } else { 0.0 };
            self.search_bar_fit(main_tokens - pad_left - pad_right, Shell::search_field_own(main_tokens, tokens_w), left, fixed)
        });
        let center: Option<AnyElement> = self.render_page_center(main_tokens, tokens_w, fit.as_ref().map_or(0.0, |f| f.field), cx);
        let centered = center.is_some();
        let (tools_in, tools_ticker) = crate::ui::swap("bar-tools", &self.route, motion::PAGE_FADE);
        let narrow = main_tokens <= 780.0;
        let shifted = centered && !search_bar && narrow;
        let own_width = tight || shifted || search_bar;
        let mut left = div().flex().flex_row().items_center().gap(t.s(10.0)).when(!own_width, |d| d.flex_1()).when(own_width, |d| d.flex_none());
        if !layout.sidebar_in {
            let controls = self.render_window_buttons(Side::Left, false);
            left = left.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .mr(t.s(8.0))
                    .when(self.has_window_buttons(Side::Left), |d| d.gap(t.s(WINDOW_CORNER_GAP)))
                    .child(controls)
                    .child(icon_button(&t, "show-sidebar", tr("Show sidebar"), "sidebar-simple-regular", false).occlude().stop(&t).on_click(cx.listener(move |this, _, _, cx| this.toggle_sidebar(tokens_w, cx)))),
            );
        }
        if !(layout.sidebar_in && self.nav_in_sidebar()) {
            left = left.child(self.render_nav_pill(cx));
        }
        // the page's title and its detail: whole or not at all, since a cut title says nothing
        let heading: Option<(SharedString, Option<SharedString>)> = if main_tokens <= BREAK_STACK {
            None
        } else if settings_page {
            Some((tr("Settings").into(), None))
        } else if songs_page {
            let count = if self.query.is_empty() && !self.song_filters.is_filtering() {
                trn("{count} song", "{count} songs", self.total)
            } else {
                trn("{count} match", "{count} matches", self.order.len())
            };
            Some((tr("Songs").into(), (main_tokens > BREAK_WIDE).then(|| count.into())))
        } else {
            self.page_title().map(|title| (title, self.page_title_detail().filter(|_| main_tokens > BREAK_WIDE)))
        };
        let (title_in, title_ticker) = crate::ui::swap("bar-title", &heading.as_ref().map(|(title, _)| title.clone()), motion::PAGE_FADE);
        if let Some((title, detail)) = heading {
            let size = t.text(TEXT_MD);
            let need = crate::ui::text_width_app(cx, &title, size, HEADING_WEIGHT).ceil()
                + detail.as_ref().map_or(px(0.0), |d| t.s(TITLE_DETAIL_GAP) + crate::ui::text_width_app(cx, d, size, BODY_WEIGHT).ceil());
            let store = self.bounds_store("page-title");
            let room = store.borrow().size.width;
            let fits = room + px(0.5) >= need;
            let mut slot = div().relative().flex().flex_row().flex_1().w(px(0.0)).min_w(px(0.0)).h_full().items_center().when(title_in.shown < 1.0, |d| d.opacity(title_in.shown)).child(crate::ui::watch_fit(store, need, fits));
            if fits {
                slot = slot
                    .child(div().font_weight(HEADING_WEIGHT).text_color(t.chrome_ink(t.t_em())).flex_none().whitespace_nowrap().child(title))
                    .children(detail.map(|d| div().ml(t.s(TITLE_DETAIL_GAP)).text_color(t.chrome_ink(t.t2())).flex_none().whitespace_nowrap().child(d)));
            }
            left = left.child(slot);
        }

        let left = if search_bar {
            div().flex().flex_row().items_center().flex_1().min_w(px(0.0)).child(left.relative().child(crate::ui::watch_width(left_store))).into_any_element()
        } else {
            left.into_any_element()
        };
        let center = center.map(|c| {
            if shifted {
                div().flex().flex_1().min_w(px(0.0)).justify_center().child(c).into_any_element()
            } else {
                c
            }
        });

        let right: AnyElement = if songs_page {
            let search_w = crate::ui::pill_search_width(main_tokens);
            let compact = self.compact;
            let query = self.query.clone();
            let search = self.fitted_search(crate::ui_controls::TextTarget::Page, ["search-pill", "search-pill-clear", "songs-query"], tr("Search Songs"), query, search_w, cx);
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .gap(t.s(10.0))
                .child(
                    glass_pill(&t)
                        .occlude()
                        .child(icon_button(&t, "sort", tr("Sort"), "arrows-down-up-regular", false).stop(&t).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                            let position = event.position() + gpui::point(px(0.0), this.theme.s(14.0));
                            this.open_sort_menu(position, cx);
                        }))),
                )
                .when(main_tokens > 620.0, |d| d.child(
                    glass_pill(&t)
                        .occlude()
                        .child(icon_button(&t, "comfortable", tr("Comfortable rows"), if compact { "list-bullets-regular" } else { "list-bullets-fill" }, !compact).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                            this.compact = false;
                            cx.notify();
                        })))
                        .child(icon_button(&t, "compact", tr("Compact rows"), if compact { "rows-fill" } else { "rows-regular" }, compact).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                            this.compact = true;
                            cx.notify();
                        }))),
                ))
                .child(search)
                .into_any_element()
        } else if let Some(fit) = fit.as_ref() {
            if self.route == Route::Search { self.render_search_tools(cx) } else { div().flex_none().w(t.s(fit.tools)).into_any_element() }
        } else {
            self.render_page_tools(main_tokens, cx)
        };

        let mut bar = div()
            .id("topbar")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .right(px(0.0))
            .h(t.s(TOPBAR_H))
            .pl(t.s(pad_left))
            .pr(t.s(pad_right))
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(TOPBAR_GAP))
            // The bar's empty space belongs to the window, not to what has scrolled under it.
            .block_mouse_except_scroll()
            .map(|d| Shell::drag_area(d, cx))
            .child(div().absolute().child(title_ticker).child(tools_ticker))
            .child(left);
        if let Some(c) = center {
            bar = bar.child(c);
        }
        // The account button ends the right group, just left of any corner window buttons.
        let update = self.render_update_pill(cx);
        let refresh = self.render_refresh(cx);
        let account = self.render_account_button(crate::view_account::AccountPlace::TopBar, cx);
        let right = div().flex().flex_row().items_center().justify_end().flex_shrink(1.0).min_w(px(0.0)).when(tools_in.shown < 1.0, |d| d.opacity(tools_in.shown)).child(right);
        let fixed = div().flex().flex_row().items_center().flex_none().gap(t.s(BAR_TOOL_GAP)).children(update).children(refresh).child(account).when(search_bar, |d| d.relative().child(crate::ui::watch_width(fixed_store)));
        let right = div().flex().flex_row().items_center().justify_end().flex_shrink(1.0).min_w(px(0.0)).gap(t.s(BAR_TOOL_GAP)).child(right).child(fixed);
        // the bar's full height, so a clip on a tight bar never cuts a focus ring
        let group = div().flex().flex_row().justify_end().items_center().h_full().child(right);
        let mut group = if shifted { group.flex_none() } else if centered { group.flex_1().min_w(px(0.0)).when(tight, |d| d.overflow_hidden()) } else { group.flex_shrink(1.0).min_w(px(0.0)).when(narrow, |d| d.overflow_hidden()) };
        if corner_buttons {
            group = group.pr(t.s(CORNER_GROUP_PAD));
        }
        let mut bar = bar.child(group);
        if corner_buttons {
            bar = bar.child(div().absolute().top(px(0.0)).bottom(px(0.0)).right(t.s(WINDOW_CORNER_GAP)).flex().items_center().child(self.render_window_buttons(Side::Right, false)));
        }
        bar.into_any_element()
    }

    pub fn render_nav_pill(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.chrome_theme();
        let (can_back, can_forward) = (self.history_pos > 0, self.history_pos + 1 < self.history.len());
        glass_pill(&t)
            .occlude()
            .child(icon_button(&t, "back", tr("Back"), "caret-left-bold", false).stop(&t).when(!can_back, |d| d.opacity(ICON_DISABLED)).when(can_back, |d| d.on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))))
            .child(divider(&t))
            .child(icon_button(&t, "forward", tr("Forward"), "caret-right-bold", false).stop(&t).when(!can_forward, |d| d.opacity(ICON_DISABLED)).when(can_forward, |d| d.on_click(cx.listener(|this, _, _, cx| this.go_forward(cx)))))
            .into_any_element()
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.history_pos > 0 {
            self.keep_page_step();
            self.history_pos -= 1;
            self.route = self.history[self.history_pos].clone();
            self.restore_page_step();
            self.page_entered(-1.0);
            self.focus_arrival();
            self.route_arrival(cx);
            cx.notify();
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.history_pos + 1 < self.history.len() {
            self.keep_page_step();
            self.history_pos += 1;
            self.route = self.history[self.history_pos].clone();
            self.restore_page_step();
            self.page_entered(1.0);
            self.focus_arrival();
            self.route_arrival(cx);
            cx.notify();
        }
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if route == Route::Liked && !self.favorites_on {
            return;
        }
        // a page opened from the expanded player would be hidden under it
        self.expanded = false;
        if self.route != route {
            self.keep_page_step();
            self.history.truncate(self.history_pos + 1);
            self.history.push(route.clone());
            self.history_pos = self.history.len() - 1;
            self.page_steps.retain(|&at, _| at < self.history_pos);
            self.route = route;
            self.scroll_restore = None;
            self.reset_page_state();
            self.page_entered(1.0);
            self.focus_arrival();
            self.route_arrival(cx);
            cx.notify();
        }
    }

    /// takes `gone` out of the history, and shows `instead` in its place when it's open.
    pub fn drop_from_history(&mut self, gone: &Route, instead: Route, cx: &mut Context<Self>) {
        let (mut history, mut steps, mut pos) = (Vec::new(), std::collections::HashMap::new(), 0);
        for (i, r) in std::mem::take(&mut self.history).into_iter().enumerate() {
            let was_gone = r == *gone;
            let r = if was_gone { instead.clone() } else { r };
            if history.last() != Some(&r) {
                if let Some(step) = self.page_steps.remove(&i).filter(|_| !was_gone) {
                    steps.insert(history.len(), step);
                }
                history.push(r);
            }
            if i == self.history_pos {
                pos = history.len() - 1;
            }
        }
        if history.is_empty() {
            history.push(instead.clone());
        }
        self.history = history;
        self.page_steps = steps;
        self.history_pos = pos;
        if self.route == *gone {
            self.route = instead;
            self.scroll_restore = None;
            self.reset_page_state();
            self.page_entered(1.0);
            self.focus_arrival();
            self.route_arrival(cx);
        }
        cx.notify();
    }

    /// `navigate` from the sidebar or the top bar's pages.
    pub fn switch_to(&mut self, route: Route, cx: &mut Context<Self>) {
        self.navigate(route, cx);
        self.page_switched = true;
    }

    fn page_entered(&mut self, direction: f32) {
        self.page_entry = (self.page_entry.0 + 1, direction);
        self.page_switched = false;
        // the old page's link never sees the pointer leave.
        self.hovered_link = None;
    }

    /// pages read fresh each time they're opened. what was opened over the old page closes.
    fn route_arrival(&mut self, cx: &mut Context<Self>) {
        // back and forward arrive as a new visit too, so an artist's header is chosen again from what's known now.
        self.artist_detail.head = None;
        self.artist_detail.head_wake = None;
        self.controls.select = None;
        self.close_new_playlist(cx);
        match &self.route {
            Route::CachedSongs => self.refresh_cached(cx),
            Route::Album(id) => {
                if let Some(library) = &self.library {
                    library.reask_missing_heat(id);
                }
            }
            _ => {}
        }
    }

    /// Browse and Search open with focus in their field.
    fn focus_arrival(&mut self) {
        self.search_active = matches!(self.route, Route::Browse | Route::Search);
        // the search index is built when first needed, so Search starts it as it opens.
        if self.search_active
            && let Some(library) = self.library.clone()
        {
            library.warm_search();
        }
        let query = if self.route == Route::Search { self.page_steps.get(&self.history_pos).map(|step| step.search_query.clone()).unwrap_or_default() } else { String::new() };
        if query != self.search_query {
            self.search_query = query;
            self.invalidate_page();
        }
        self.edit_restart();
    }

    fn keep_page_step(&mut self) {
        let songs_y = -f32::from(self.list_scroll.0.borrow().base_handle.offset().y);
        let step = PageStep {
            search_query: if self.route == Route::Search { self.search_query.clone() } else { String::new() },
            albums_query: self.albums_view.query.clone(),
            albums_part: self.albums_view.part,
            artists_query: self.artists_view.query.clone(),
            playlists_query: self.playlists_view.query.clone(),
            playlists_kind: self.playlists_view.kind,
            playlists_scope: self.playlists_view.scope,
            top_range: self.top_range,
            album_query: self.album_detail.query.clone(),
            album_filter: self.album_detail.filter,
            playlist_query: self.playlist_detail.query.clone(),
            playlist_filter: self.playlist_detail.filter,
            liked_query: self.liked_view.query.clone(),
            artist_query: self.artist_detail.query.clone(),
            genres_query: self.genres_view.query.clone(),
            settings_query: self.settings_query.clone(),
            album_filters: self.album_filters.visit(),
            artist_filters: self.artist_filters.visit(),
            scroll: if self.page_uses_list() { Some(self.page.state.logical_scroll_top()) } else { None },
            songs_y,
        };
        self.page_steps.insert(self.history_pos, step);
    }

    fn restore_page_step(&mut self) {
        let Some(step) = self.page_steps.remove(&self.history_pos) else {
            self.scroll_restore = None;
            return;
        };
        self.albums_view.query = step.albums_query.clone();
        self.albums_view.part = step.albums_part;
        self.artists_view.query = step.artists_query.clone();
        self.playlists_view.query = step.playlists_query.clone();
        self.playlists_view.kind = step.playlists_kind;
        self.playlists_view.scope = step.playlists_scope;
        self.top_range = step.top_range;
        self.album_detail.query = step.album_query.clone();
        self.album_detail.filter = step.album_filter;
        self.playlist_detail.query = step.playlist_query.clone();
        self.playlist_detail.filter = step.playlist_filter;
        self.liked_view.query = step.liked_query.clone();
        self.artist_detail.query = step.artist_query.clone();
        self.genres_view.query = step.genres_query.clone();
        self.settings_query = step.settings_query.clone();
        self.album_filters.restore_visit(step.album_filters.clone());
        self.artist_filters.restore_visit(step.artist_filters.clone());
        let (scroll, songs_y) = (step.scroll.as_ref().map(|at| gpui::ListOffset { item_ix: at.item_ix, offset_in_item: at.offset_in_item }), step.songs_y);
        self.scroll_restore = scroll.map(|at| (at, std::time::Instant::now()));
        self.page_steps.insert(self.history_pos, step);
        if self.route == Route::Songs {
            self.pending_scroll = Some(songs_y);
        }
        if self.route == Route::Artists {
            self.artists_query_changed();
        }
        self.invalidate_page();
    }

    pub fn open_sort_menu(&mut self, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let current = self.sort;
        let mut rows: Vec<crate::view_menu::MenuRow> = SortKey::ALL
            .into_iter()
            .map(|(key, label)| {
                crate::view_menu::MenuRow::check(tr(label), current == key, move |this, cx| {
                    if this.sort != key {
                        this.sort = key;
                        this.sort_desc = false;
                        this.songs_added_head = false;
                    }
                    this.rebuild_order();
                    cx.notify();
                })
            })
            .collect();
        rows.extend(crate::view_menu::MenuRow::directions(self.songs_descending(), |this, descending, cx| {
            this.set_songs_descending(descending);
            this.rebuild_order();
            cx.notify();
        }));
        self.open_menu(rows, position, true, cx);
    }

    pub fn songs_descending(&self) -> bool {
        match self.sort {
            SortKey::Title | SortKey::Artist | SortKey::Album | SortKey::Length => self.sort_desc,
            SortKey::MostPlayed | SortKey::Year => !self.sort_desc,
            SortKey::Added => !self.songs_added_head || self.sort_desc,
        }
    }

    pub fn set_songs_descending(&mut self, descending: bool) {
        match self.sort {
            SortKey::Title | SortKey::Artist | SortKey::Album | SortKey::Length => self.sort_desc = descending,
            SortKey::MostPlayed | SortKey::Year => self.sort_desc = !descending,
            SortKey::Added => {
                self.songs_added_head = !descending;
                self.sort_desc = false;
            }
        }
    }

    pub fn render_icon_nav_public(&mut self, main_tokens: f32, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = self.chrome_theme();
        let width = if main_tokens <= BREAK_STACK {
            42.0
        } else if main_tokens <= 900.0 {
            54.0
        } else {
            75.0
        };
        let items: [(&str, &str, Route); 4] = [
            ("house-regular", "house-fill", Route::Home),
            ("star-four-regular", "star-four-fill", Route::Discover(crate::pages::DiscoverTab::ForYou)),
            ("flame-regular", "flame-fill", Route::Discover(crate::pages::DiscoverTab::New)),
            ("magnifying-glass-regular", "magnifying-glass-regular", Route::Browse),
        ];
        let lit = items.iter().position(|(regular, _, route)| match *regular {
            "magnifying-glass-regular" => matches!(self.route, Route::Browse | Route::Search),
            "star-four-regular" => matches!(self.route, Route::Discover(crate::pages::DiscoverTab::ForYou | crate::pages::DiscoverTab::Radio)),
            _ => self.route == *route,
        });
        let mut pill = div()
            .id("icon-nav")
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .h(t.s(PILL_H))
            .p(t.s(PILL_PAD))
            .rounded_full()
            .map(|d| crate::ui::system_glass_on(d, &t, crate::ui::GlassGround::Page, crate::ui::ROUND_FULL, vec![crate::ui::shadow_pill(&t)]))
            .occlude()
            .children(crate::ui::glide_capsule(
                NAV_GLIDE,
                lit,
                crate::ui::GlideCells { width: t.s(width), height: t.s(PILL_TAB_H), pad: t.s(PILL_PAD) },
                t.glass_on(),
                lit.is_some_and(|i| crate::ui::ink(("nav", i)).pressed),
                false,
            ));
        for (i, (regular, fill, route)) in items.into_iter().enumerate() {
            let active = lit == Some(i);
            let name = if active { fill } else { regular };
            let (segment, ink) = crate::ui::segment(&t, ("nav", i), active, t.t2());
            pill = pill.child(
                segment
                    .w(t.s(width))
                    .h(t.s(PILL_TAB_H))
                    .flex()
                    .items_center()
                    .justify_center()
                    .stop(&t)
                    .on_click(cx.listener(move |this, _, _, cx| this.switch_to(route.clone(), cx)))
                    .child(icon(&t, name, 24.0, ink)),
            );
        }
        pill
    }

    pub fn render_bar_glow(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let width = t.s(crate::view_bar::bar_width_tokens(&t, layout.main_width) + 2.0 * BAR_GLOW_SPILL);
        let height = t.bar_inset() + t.s(BAR_H + BAR_GLOW_RISE);
        let colors = self.current_song().map(|s| s.album_id.clone()).and_then(|album| self.bar_glow_colors(&album));
        let shape = crate::bar_glow::Shape { width: f32::from(width), height: f32::from(height), side: f32::from(t.s(BAR_GLOW_SIDE)) };
        let glow = self.bar_glow.get_or_insert_with(|| cx.new(|_| crate::bar_glow::BarGlow::new())).clone();
        glow.update(cx, |glow, cx| glow.set(colors, shape, cx));
        let style = gpui::StyleRefinement::default().absolute().left((layout.main_width - width) / 2.0).bottom(px(0.0)).w(width).h(height).opacity(layout.bar_shown);
        gpui::AnyView::from(glow).cached(style).into_any_element()
    }

    fn bar_glow_colors(&mut self, album_id: &SharedString) -> Option<Vec<crate::color::Srgb>> {
        let _ = self.album_tint(album_id);
        let tint = *self.tints.get(album_id)?;
        let palette = self.palettes.get(album_id)?;
        let glow = crate::color::tint_bar_glow;
        Some(if palette.is_empty() { vec![glow(tint)] } else { palette.iter().map(|c| glow(*c)).collect() })
    }

    pub fn render_bar_under_blur(&mut self, layout: &Layout) -> AnyElement {
        let t = self.theme;
        if !crate::ui::has_backdrop_blur() {
            return div().into_any_element();
        }
        // shaped as the bar carried down to the window's edge, running a radius past it so the corners keep the bar's.
        let height = t.bar_inset() + t.s(BAR_UNDER_BLUR_UNDER + BAR_R);
        let width = t.s(crate::view_bar::bar_width_tokens(&t, layout.main_width));
        let corners = gpui::Corners { top_left: t.s(BAR_R), top_right: t.s(BAR_R), ..Default::default() };
        // the top and both ends fade alike, following the round corners.
        let fade = t.s(BAR_UNDER_BLUR_FADE);
        div()
            .absolute()
            .left((layout.main_width - width) / 2.0)
            .bottom(-t.s(BAR_R))
            .w(width)
            .h(height)
            .opacity(layout.bar_shown)
            .child(crate::ui::backdrop_blur_faded(corners, t.s(BAR_UNDER_BLUR), 1.0, gpui::Edges { top: fade, left: fade, right: fade, bottom: px(0.0) }))
            .into_any_element()
    }
}

/// Records an element's window bounds so mouse x can be turned into a fraction.
pub fn track_bounds(store: std::rc::Rc<std::cell::RefCell<gpui::Bounds<Pixels>>>) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            *store.borrow_mut() = bounds;
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}
