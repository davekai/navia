//! The glass sidebar. Content passing behind it, on shelf pages or in the narrow-window drawer, gets a real backdrop
//! blur. Elsewhere it's just the fill.

use crate::i18n::{tr, trf};
use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, FontWeight, div, px};

use crate::pages::{AlbumScope, DiscoverTab};
use crate::shell::{Layout, Route, Shell};
use crate::sidebar_playlists::SidebarGroup;
use crate::theme::size::*;
use crate::ui::{icon, icon_button};
use crate::view_window_buttons::Side;

fn top_items() -> [(&'static str, &'static str, Route); 5] {
    [
        ("magnifying-glass-regular", tr("Search"), Route::Browse),
        ("house-regular", tr("Home"), Route::Home),
        ("star-four-regular", tr("For You"), Route::Discover(DiscoverTab::ForYou)),
        ("squares-four-regular", tr("New"), Route::Discover(DiscoverTab::New)),
        ("broadcast-regular", tr("Radio"), Route::Discover(DiscoverTab::Radio)),
    ]
}

/// Liked Songs comes first. Recently Added is a sort on Albums and Songs, not an item here.
fn library_items() -> [(&'static str, &'static str, Route); 5] {
    [
        ("heart-regular", tr("Liked Songs"), Route::Liked),
        ("music-note-regular", tr("Songs"), Route::Songs),
        ("microphone-stage-regular", tr("Artists"), Route::Artists),
        ("stack-regular", tr("Albums"), Route::Albums(AlbumScope::All)),
        ("guitar-regular", tr("Genres"), Route::Genres),
    ]
}

pub fn go_pages() -> Vec<(&'static str, Route)> {
    top_items().into_iter().chain(library_items()).map(|(_, label, route)| (label, route)).chain([(tr("All Playlists"), Route::Playlists)]).collect()
}

impl Shell {
    fn nav_item(&mut self, id: (&'static str, usize), name: &str, label: &'static str, route: Route, cx: &mut Context<Self>) -> AnyElement {
        let t = self.chrome_theme();
        let active = self.route == route || (matches!(route, Route::Browse) && self.route == Route::Search);
        let ink = t.chrome_ink(if active { t.t_em() } else { t.t_nav() });
        let glyph = t.chrome_glyph(t.accent_hsla());
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(12.0))
            .h(t.s(45.0))
            .px(t.s(SIDEBAR_ITEM_PAD_X))
            .rounded(t.s(R_MD))
            .when(active, |d| d.bg(t.chrome_selected()))
            .when(!active, |d| d.hover(|s| s.bg(t.row())))
            .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                this.navigate(route.clone(), cx);
                this.sidebar_drawer = false;
            }))
            .child(icon(&t, name, 22.0, glyph))
            .child(div().truncate().text_color(ink).when(active, |d| d.font_weight(SIDEBAR_ACTIVE_WEIGHT)).child(label))
            .into_any_element()
    }

    /// A heading line without a toggle, as used by Listening Now.
    pub(crate) fn heading_line(&self, title: &'static str) -> gpui::Div {
        let t = self.chrome_theme();
        div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .pt(t.s(SIDEBAR_HEADING_TOP))
            .pr(t.s(12.0))
            .pb(t.s(SIDEBAR_HEADING_PAD_Y))
            .pl(t.s(SIDEBAR_ITEM_PAD_X))
            .text_size(t.text(TEXT_SM))
            .text_color(t.chrome_glyph(t.t_nav_section()))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title)
    }

    /// A group's heading. Its chevron folds and unfolds the group.
    fn heading(&mut self, group: usize, title: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.chrome_theme();
        let open = !self.sidebar_folded[group];
        let label = trf(if open { "Collapse {section}" } else { "Expand {section}" }, &[("section", title)]);
        let row_group = gpui::SharedString::from(format!("sidebar-fold-{group}"));
        self.heading_line(title)
            .id(("sidebar-fold", group))
            .group(row_group.clone())
            .mt(t.s(SIDEBAR_HEADING_TOP - SIDEBAR_HEADING_PAD_Y))
            .pt(t.s(SIDEBAR_HEADING_PAD_Y))
            .rounded(t.s(R_MD))
            .hover(|s| s.bg(t.row()))
            .tooltip(crate::ui::tip(&t, label))
            .stop(&t)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sidebar_folded[group] = !this.sidebar_folded[group];
                cx.notify();
            }))
            .child(icon(&t, if open { "caret-down-bold" } else { "caret-right-bold" }, 11.0, t.chrome_glyph(t.t_nav_section())).group_hover(row_group.clone(), move |s| s.text_color(t.chrome_ink(t.t1()))))
            .when(group == 1, |d| d.relative().child(self.heading_add(row_group, cx)))
            .into_any_element()
    }

    fn heading_add(&mut self, row_group: gpui::SharedString, cx: &mut Context<Self>) -> AnyElement {
        let t = self.chrome_theme();
        let open = self.menu.as_ref().is_some_and(|m| m.from_heading);
        let button = div()
            .id("sidebar-playlists-add")
            .flex()
            .items_center()
            .justify_center()
            .size(t.s(SIDEBAR_HEADING_ADD_BOX))
            .rounded(t.s(R_XS))
            .hover(|s| s.bg(t.row()))
            .tooltip(crate::ui::tip(&t, tr("New||create")))
            .child(icon(&t, "plus-bold", SIDEBAR_HEADING_ADD_GLYPH, t.chrome_glyph(t.t_nav_section())))
            .stop(&t)
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                let rows = this.new_playlist_rows();
                this.open_toolbar_menu(rows, event, cx);
                if let Some(menu) = this.menu.as_mut() {
                    menu.from_heading = true;
                }
            }));
        div()
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .right(t.s(SIDEBAR_HEADING_ADD_RIGHT))
            .flex()
            .items_center()
            .opacity(if open { 1.0 } else { 0.0 })
            .group_hover(row_group, |s| s.opacity(1.0))
            .child(button)
            .into_any_element()
    }

    /// The resize strip on the sidebar's right edge. Drag to resize, double-click for the default.
    pub fn render_sidebar_grab(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let width = t.s(SIDEBAR_GRAB_W);
        div()
            .id("sidebar-grab")
            .absolute()
            .left(layout.sidebar_width - width / 2.0)
            .top(px(0.0))
            .bottom(px(0.0))
            .w(width)
            .cursor(gpui::CursorStyle::ResizeColumn)
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if event.click_count >= 2 {
                    this.dragging = None;
                    this.reset_sidebar_width(cx);
                } else {
                    this.begin_sidebar_drag(event.position.x - this.edge.left, this.edge.content_size(window.viewport_size()), window.scale_factor());
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    pub fn render_sidebar(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.chrome_theme();
        let tokens_w = layout.tokens_w;
        let mut scroll = div().id("sidebar-scroll").size_full().overflow_y_scroll().track_scroll(&self.sidebar_scroll).px(t.s(SIDEBAR_ROW_INSET)).pb(t.s(12.0));
        let mut group = div().flex().flex_col();
        for (i, (name, label, route)) in top_items().into_iter().enumerate() {
            group = group.child(self.nav_item(("nav-top", i), name, label, route, cx));
        }
        scroll = scroll.child(group).child(self.heading(0, tr("Library"), cx));
        if !self.sidebar_folded[0] {
            let mut group = div().flex().flex_col();
            let favorites = self.favorites_on;
            for (i, (name, label, route)) in library_items().into_iter().enumerate().filter(|(_, (_, _, r))| *r != Route::Liked || favorites) {
                group = group.child(self.nav_item(("nav-lib", i), name, label, route, cx));
            }
            scroll = scroll.child(group);
        }
        // Listening Now goes between Library and Playlists while anyone is listed.
        if let Some(listening) = self.render_listening_now(layout, cx) {
            scroll = scroll.child(listening);
        }
        scroll = scroll.child(self.heading(1, tr("Playlists"), cx));
        if !self.sidebar_folded[1] {
            let mut group = div().flex().flex_col();
            group = group.child(self.nav_item(("nav-all-playlists", 0), "playlist-regular", tr("All Playlists"), Route::Playlists, cx));
            group = group.child(self.render_sidebar_playlists(SidebarGroup::Mine, layout, cx));
            scroll = scroll.child(group);
        }
        // Other people's public playlists. Hidden when there are none.
        if !self.sidebar_shared.is_empty() {
            scroll = scroll.child(self.heading(2, tr("Shared||playlists"), cx));
            if !self.sidebar_folded[2] {
                scroll = scroll.child(div().flex().flex_col().child(self.render_sidebar_playlists(SidebarGroup::Shared, layout, cx)));
            }
        }

        let lead = if self.nav_in_sidebar() && !layout.sidebar_overlay { self.render_nav_pill(cx) } else { self.render_window_buttons(Side::Left, false) };
        let top = div()
            .id("sidebar-top")
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(t.s(TOPBAR_H))
            .pl(t.s(WINDOW_CORNER_GAP))
            .pr(t.s(WINDOW_CORNER_GAP))
            .flex_none()
            .map(|d| Shell::drag_area(d, cx))
            .child(lead)
            .child(icon_button(&t, "hide-sidebar", tr("Hide sidebar"), "sidebar-simple-regular", false).occlude().stop(&t).on_click(cx.listener(move |this, _, _, cx| this.toggle_sidebar(tokens_w, cx))));

        let offline = (self.core.is_some() && self.is_offline()).then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(10.0))
                .mx(t.s(12.0))
                .mt(t.s(6.0))
                .px(t.s(12.0))
                .py(t.s(10.0))
                .rounded(t.s(R_MD))
                .bg(t.row())
                .child(icon(&t, "cloud-slash-fill", 20.0, t.chrome_ink(t.t_nav())))
                .child(div().flex_1().min_w(px(0.0)).line_height(gpui::relative(1.25)).text_color(t.chrome_ink(t.t_nav())).child(div().font_weight(FontWeight::MEDIUM).child(tr("Offline"))).child(div().text_size(t.text(TEXT_XS)).truncate().child(tr("Downloads only"))))
                .mb(t.s(12.0))
                // the switch is the way back, so no Retry while it's on
                .when(!self.offline_switch, |d| d.child(
                    div()
                        .id("offline-retry")
                        .flex_none()
                        .flex()
                        .items_center()
                        .h(t.s(30.0))
                        .px(t.s(12.0))
                        .rounded_full()
                        .bg(t.glass_fill())
                        .shadow(crate::ui::glass_edge())
                        .text_size(t.text(TEXT_XS))
                        .font_weight(FontWeight::MEDIUM)
                        .stop(&t).on_click(cx.listener(|this, _, _, cx| this.core_retry_connection(cx)))
                        .child(tr("Retry")),
                ))
        });

        let window = self.edge.corners;
        let corners = gpui::Corners { top_left: window.top_left, bottom_left: window.bottom_left, top_right: px(0.0), bottom_right: px(0.0) };
        let drawer = layout.sidebar_overlay;
        let frosted = !drawer && crate::ui::has_backdrop_blur();
        let placed = div().id("sidebar").absolute().top(px(0.0)).bottom(px(0.0));
        let placed = if drawer { placed.left(px(0.0)) } else { crate::animation::at_left(placed, layout.sidebar_room - layout.sidebar_width, px(0.0), layout.scale) };
        let placed = if frosted {
            let blur = |radius: f32, reach: f32| {
                crate::ui::backdrop_blur_reaching(corners, t.s(radius), gpui::Edges { right: t.s(reach), ..Default::default() })
            };
            placed
                // keeps alpha, or the clear pixels past the window's rounded corners thin the corners
                .child(blur(SIDEBAR_UNDER_BLUR, 0.0))
                .child(div().absolute().inset_0().opacity(SIDEBAR_NEAR_SHARE).child(blur(SIDEBAR_BLUR, 3.0 * SIDEBAR_BLUR)))
                .child(div().absolute().inset_0().opacity(SIDEBAR_WIDE_SHARE).child(blur(SIDEBAR_BLUR_WIDE, SIDEBAR_BLEED)))
                .child(crate::chrome::round_corners(div().absolute().inset_0(), corners).bg(t.sidebar_material(false)))
        } else {
            placed.bg(t.sidebar_material(drawer))
        };
        crate::chrome::round_corners(placed, corners)
            .flex()
            .flex_col()
            .w(layout.sidebar_width)
            .occlude()
            .overflow_hidden()
            .children(self.drop_mark("sidebar", crate::song_drop::SongTarget::Surface, 0.0, 0.0))
            .child(top)
            .child({
                let bar = self.render_scrollbar("sidebar", crate::ui_scroll::ScrollSource::Handle(self.sidebar_scroll.clone()), px(0.0), px(0.0), cx);
                let lifted = self.render_sidebar_lifted(layout);
                div().relative().flex_1().min_h(px(0.0)).child(scroll).child(bar).children(lifted)
            })
            // Settings is in the account menu, so the playlists end the sidebar.
            .children(self.render_sync_card())
            .children(offline)
            .child(div().absolute().top(px(0.0)).bottom(px(0.0)).right(px(0.0)).w(px(1.0)).bg(t.sidebar_seam()))
            .into_any_element()
    }

    pub fn render_sidebar_overlay(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let sidebar = self.render_sidebar(layout, cx);
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_row()
            .child(
                div().absolute().inset_0().id("drawer-scrim").occlude().bg(self.theme.scrim())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_drawer = false;
                        cx.notify();
                    })),
            )
            .child(sidebar)
            .into_any_element()
    }
}
