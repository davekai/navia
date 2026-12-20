
use crate::i18n::{tr, trn};
use gpui::prelude::*;
use gpui::{AnyElement, Context, SharedString, div, px};

use crate::focus::FocusStop;
use crate::pages::{Block, PageMetrics, Route};
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::ui::FullTextTip;
use crate::song_links::{LinkPiece, plain_piece};
use crate::view_cards::ArtShape;
use navia_core::library::search_history::OpenedKind;

#[derive(Clone)]
pub enum Opened {
    Artist(u32),
    Album(u32),
    Song(u32),
    Playlist(u32),
    Genre(SharedString),
}

impl Opened {
    fn kind(&self) -> OpenedKind {
        match self {
            Opened::Artist(_) => OpenedKind::Artist,
            Opened::Album(_) => OpenedKind::Album,
            Opened::Song(_) => OpenedKind::Song,
            Opened::Playlist(_) => OpenedKind::Playlist,
            Opened::Genre(_) => OpenedKind::Genre,
        }
    }
}

#[derive(Clone)]
struct OpenedRow {
    item: Opened,
    key: SharedString,
}

impl Shell {
    fn search_history_now(&self) -> (Vec<String>, Vec<OpenedRow>) {
        let Some(core) = self.core.as_ref() else { return Default::default() };
        let db = &core.lib.db;
        let queries = db.recent_searches().unwrap_or_default();
        let refs = db.opened_refs().unwrap_or_default();
        let opened = refs
            .into_iter()
            .filter_map(|r| {
                let item = match r.kind {
                    OpenedKind::Artist => Opened::Artist(self.artists.iter().position(|a| &*a.id == r.id)? as u32),
                    OpenedKind::Album => Opened::Album(self.albums.iter().position(|a| &*a.id == r.id)? as u32),
                    OpenedKind::Song => Opened::Song(*db.song_rowids(std::slice::from_ref(&r.id)).ok()?.first()?),
                    OpenedKind::Playlist => Opened::Playlist(self.playlists_full.iter().position(|p| &*p.id == r.id)? as u32),
                    OpenedKind::Genre => Opened::Genre(self.genres_view.page.all.iter().find(|g| &*g.name == r.id)?.name.clone()),
                };
                Some(OpenedRow { item, key: r.id.into() })
            })
            .collect();
        (queries, opened)
    }

    fn history_changed(&mut self, change: impl FnOnce(&navia_core::library::Library) -> navia_core::error::Result<()>, cx: &mut Context<Self>) {
        let Some(core) = self.core.as_ref() else { return };
        if let Err(e) = change(&core.lib.db) {
            eprintln!("navia: search history: {e}");
        }
        self.invalidate_page();
        cx.notify();
    }

    pub fn remember_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_query.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.history_changed(|db| db.remember_search(&query), cx);
    }

    pub fn opened_from_search(&mut self, kind: OpenedKind, id: &str, cx: &mut Context<Self>) {
        if self.route != Route::Search {
            return;
        }
        let query = self.search_query.trim().to_string();
        let id = id.to_string();
        self.history_changed(
            |db| {
                if !query.is_empty() {
                    db.remember_search(&query)?;
                }
                db.remember_opened(kind, &id)
            },
            cx,
        );
    }

    pub fn search_history_sections(&mut self) -> Vec<Vec<Block>> {
        let (queries, opened) = self.search_history_now();
        let mut sections = Vec::new();
        let has_queries = !queries.is_empty();
        if has_queries {
            let queries: Vec<String> = queries.into_iter().take(RECENT_QUERIES_SHOWN).collect();
            sections.push(vec![
                Self::history_heading(tr("Recent Searches"), true),
                Shell::plain_block(move |this, layout, _, cx| this.render_recent_chips(&queries, layout, cx)),
            ]);
        }
        if !opened.is_empty() {
            let mut blocks = vec![Self::history_heading(tr("Recently Opened"), !has_queries)];
            for (ix, row) in opened.into_iter().take(RECENT_OPENED_SHOWN).enumerate() {
                blocks.push(Shell::plain_block(move |this, layout, _, cx| this.render_opened_row(&row, ix, layout, cx)));
            }
            sections.push(blocks);
        }
        sections
    }

    fn history_heading(title: &'static str, clear: bool) -> Block {
        Shell::plain_block(move |this, layout, _, cx| {
            let t = this.theme;
            let m = PageMetrics::of(layout);
            let heading = this.section_title(title.into(), None, cx);
            let clear_all = clear.then(|| {
                crate::ui_controls::small_glass_action(&t, ("history-clear", title.len())).flex_none().child(tr("Clear All")).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                    this.history_changed(|db| db.clear_search_history(), cx);
                }))
            });
            let head = div().flex().flex_row().items_center().justify_between().gap(t.s(SHELF_HEAD_GAP)).child(div().min_w(px(0.0)).child(heading)).children(clear_all);
            div().px(t.s(m.gutter)).pb(t.s(SHELF_HEAD_GAP)).child(head).into_any_element()
        })
    }

    fn render_recent_chips(&mut self, queries: &[String], layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let mut row = div().flex().flex_row().flex_wrap().gap(t.s(RECENT_CHIP_GAP)).px(t.s(m.gutter));
        for (ix, query) in queries.iter().enumerate() {
            let (go, gone) = (query.clone(), query.clone());
            let main = div().id(("recent-search", ix)).stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                let q = go.clone();
                this.history_changed(|db| db.remember_search(&q), cx);
                this.set_page_field(q, cx);
                this.edit_restart();
            }));
            let remove = crate::ui::filter_chip_hover_x(&t, ("recent-search-x", ix), tr("Remove from Recent Searches")).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let q = gone.clone();
                this.history_changed(|db| db.forget_search(&q), cx);
            }));
            let hovered = self.recent_chip_hover == Some(ix);
            let chip = crate::ui::filter_chip_hover_remove(&t, ("recent-chip", ix), query.clone().into(), hovered, main, remove).on_hover(cx.listener(move |this, on: &bool, _, cx| {
                let next = if *on { Some(ix) } else if this.recent_chip_hover == Some(ix) { None } else { return };
                this.recent_chip_hover = next;
                cx.notify();
            }));
            row = row.child(chip);
        }
        row.into_any_element()
    }

    fn render_opened_row(&mut self, row: &OpenedRow, ix: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let thumb_px = (f32::from(t.s(THUMB)) * self.window_scale).round() as u32;
        let rounded = ArtShape::Rounded(R_SM);
        let (name, line, cover): (SharedString, Vec<Vec<LinkPiece>>, AnyElement) = match &row.item {
            Opened::Artist(i) => {
                let Some(a) = self.artists.get(*i as usize).cloned() else { return div().into_any_element() };
                (a.name.clone(), vec![plain_piece(tr("Artist"))], self.artwork(a.image.as_ref(), "user-fill", THUMB, ArtShape::Circle, layout))
            }
            Opened::Album(i) => {
                let Some(a) = self.albums.get(*i as usize).cloned() else { return div().into_any_element() };
                (a.name.clone(), vec![plain_piece(tr("Album")), self.album_artist_pieces(&a)], crate::view_rows::row_thumb(&t, self.thumb_faded(&a.id, thumb_px)))
            }
            Opened::Song(i) => {
                let Some(s) = self.song_at(*i) else { return div().into_any_element() };
                (s.title.clone(), vec![plain_piece(tr("Song")), self.song_artist_pieces(&s)], crate::view_rows::row_thumb(&t, self.thumb_faded(&s.album_id, thumb_px)))
            }
            Opened::Playlist(i) => {
                let Some(p) = self.playlists_full.get(*i as usize).cloned() else { return div().into_any_element() };
                let key = self.playlist_art_key(&p.id);
                (p.name.clone(), vec![plain_piece(tr("Playlist")), plain_piece(trn("{count} song", "{count} songs", p.song_count as usize))], self.artwork(Some(&key), "playlist-regular", THUMB, rounded, layout))
            }
            Opened::Genre(g) => {
                let cover = self.genres_view.page.all.iter().find(|e| &e.name == g).and_then(|e| e.covers.first()).and_then(|c| self.albums.get(*c as usize)).map(|a| a.id.clone());
                (g.clone(), vec![plain_piece(tr("Genre"))], self.artwork(cover.as_ref(), "guitar-regular", THUMB, rounded, layout))
            }
        };
        let group = SharedString::from(format!("opened-row-{ix}"));
        let (open, gone, menu) = (row.clone(), row.clone(), row.clone());
        let remove = crate::ui::ink_button(&t, ("opened-x", ix), tr("Remove from Recently Opened"), "x-regular", 17.0, t.t2().into(), t.hover_ink()).stop(&t).on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            let (kind, key) = (gone.item.kind(), gone.key.clone());
            this.history_changed(|db| db.forget_opened(kind, &key), cx);
        }));
        let width = f32::from(layout.main_width) / t.token_scale() - m.gutter * 2.0;
        let line_el = self.joined_links(("opened-line", ix), line, t.t2().into(), cx);
        div().px(t.s(m.gutter)).child(
            crate::view_rows::mini_row_frame(&t, ("opened-row", ix), group.clone(), width)
                .hover(|s| s.bg(t.row()))
                .stop_row(&t, px(0.0))
                .on_click(cx.listener(move |this, _, _, cx| this.reopen(&open, cx)))
                .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_opened_menu(&menu, event.position, cx)))
                .child(div().flex_none().size(t.s(THUMB)).child(cover))
                .child(crate::view_rows::mini_row_text(div().id("name").truncate().font_weight(EMPHASIS_WEIGHT).child(name.clone()).full_text_tip(&t, name), line_el))
                .child(div().flex_none().opacity(0.0).group_hover(group, |s| s.opacity(1.0)).child(remove)),
        )
        .into_any_element()
    }

    fn open_opened_menu(&mut self, row: &OpenedRow, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let key = row.key.clone();
        let mut rows = match &row.item {
            Opened::Artist(_) => self.artist_menu_rows(&key),
            Opened::Album(_) => self.album_menu_rows(&key),
            Opened::Playlist(_) => self.playlist_menu_rows(&key),
            Opened::Song(i) => self.song_rows(&[*i], None, None),
            Opened::Genre(g) => Shell::genre_rows(g.clone()),
        };
        if !rows.is_empty() {
            rows.push(crate::view_menu::MenuRow::Divider);
        }
        let kind = row.item.kind();
        rows.push(crate::view_menu::MenuRow::plain(tr("Remove from Recently Opened"), move |this, cx| this.history_changed(|db| db.forget_opened(kind, &key), cx)));
        self.open_menu(rows, position, false, cx);
    }

    fn reopen(&mut self, row: &OpenedRow, cx: &mut Context<Self>) {
        let (kind, key) = (row.item.kind(), row.key.clone());
        self.history_changed(|db| db.remember_opened(kind, &key), cx);
        match &row.item {
            Opened::Artist(_) => self.navigate(Route::Artist(key), cx),
            Opened::Album(_) => self.navigate(Route::Album(key), cx),
            Opened::Song(i) => self.play_alone(*i, cx),
            Opened::Playlist(_) => self.navigate(Route::Playlist(key), cx),
            Opened::Genre(g) => self.open_genre(g.clone(), cx),
        }
    }
}
