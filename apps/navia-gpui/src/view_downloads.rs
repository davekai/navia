//! Downloads: what's on this device, with real file sizes, per-song remove and Clear All.

use crate::ui::FullTextTip;
use crate::i18n::{tr, trf, trn};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, SharedString, div, px};

use crate::focus::FocusStop;
use crate::pages::Block;
use crate::shell::{Layout, ListId, Route, Shell};
use crate::view_menu::MenuRow;
use crate::theme::size::*;
use crate::ui::icon;
use crate::ui_controls::glass_action;
use crate::song_links::plain_piece;
use crate::view_cards::ArtShape;
use crate::view_connect::Confirm;
use navia_core::library::collections::CollectionKind;

#[derive(Clone)]
pub struct DownloadEntry {
    id: SharedString,
    rowid: Option<u32>,
    title: SharedString,
    artist: SharedString,
    album: SharedString,
    album_id: SharedString,
    size: u64,
    /// Downloaded by itself, not only as part of a kept playlist or album.
    single: bool,
    /// held by a kept Liked Songs.
    liked: bool,
    /// the selection key: the library row, or a key past every row for a song the server no longer lists.
    key: u32,
}

/// see [`Shell::list_song_row`].
#[derive(Clone)]
pub struct ListSong {
    pub rowid: Option<u32>,
    pub title: SharedString,
    pub artist: SharedString,
    pub album: SharedString,
    pub album_id: SharedString,
    pub size: u64,
}

#[derive(Default)]
pub struct DownloadsView {
    pub rows: Rc<Vec<DownloadEntry>>,
    pub total: u64,
    pub loaded: bool,
    pub generation: u64,
    /// the page block of the first song row, after the page's own top spacer.
    pub song_block: usize,
}

impl DownloadsView {
    /// the songs downloaded on their own, as listed: places in `rows`.
    fn songs(&self) -> Vec<usize> {
        (0..self.rows.len()).filter(|i| self.rows[*i].single).collect()
    }

    pub fn keys(&self) -> Vec<u32> {
        self.songs().into_iter().map(|i| self.rows[i].key).collect()
    }

    pub fn library_rows(&self) -> Vec<u32> {
        self.songs().into_iter().filter_map(|i| self.rows[i].rowid).collect()
    }
}

/// a size in bytes: "34 MB" in lists, or `fine` as file browsers show a file, "34.2 MB". nothing is "0 KB".
pub fn byte_size(bytes: u64, fine: bool) -> String {
    use crate::i18n::{fmt_dec, fmt_int};
    let b = bytes as f64;
    if b >= 1e9 {
        trf("{size} GB", &[("size", &fmt_dec(b / 1e9, if fine { 2 } else { 1 }))])
    } else if b >= 1e6 {
        trf("{size} MB", &[("size", &if fine { fmt_dec(b / 1e6, 1) } else { fmt_int((b / 1e6).round() as i64) })])
    } else {
        let kb = if bytes == 0 { 0 } else { ((b / 1e3).round() as i64).max(1) };
        trf("{size} KB", &[("size", &fmt_int(kb))])
    }
}

/// "1 song" or "n songs".
pub fn songs_on_device(count: usize) -> String {
    trn("{count} song", "{count} songs", count)
}

impl Shell {
    /// Reloads the finished downloads off the UI thread.
    pub fn refresh_downloads(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.as_ref() else { return };
        let lib = core.lib.clone();
        self.downloads_view.generation += 1;
        let generation = self.downloads_view.generation;
        cx.spawn(async move |this, cx| {
            let rows = cx.background_spawn(async move {
                let singles: std::collections::HashSet<String> = lib.downloads.single_download_ids().unwrap_or_default().into_iter().collect();
                let liked = lib.downloads.held_by(CollectionKind::Liked).unwrap_or_default();
                let mut rows: Vec<DownloadEntry> = lib.downloads.entries().unwrap_or_default().into_iter().enumerate().map(|(i, (id, size))| {
                    let rowid = lib.rowid_for_song(&id);
                    let found = rowid.and_then(|r| lib.rows(&[r]).into_iter().next());
                    let (title, artist, album, album_id) = match found {
                        Some((_, s)) => (s.title, s.artist, s.album, s.album_id),
                        // Downloaded, but the server no longer lists it.
                        None => (tr("Song no longer on the server").into(), SharedString::default(), SharedString::default(), SharedString::default()),
                    };
                    let (single, in_liked) = (singles.contains(&id), liked.contains(&id));
                    DownloadEntry { id: id.into(), rowid, title, artist, album, album_id, size, single, liked: in_liked, key: rowid.unwrap_or(u32::MAX - i as u32) }
                }).collect();
                rows.sort_by_cached_key(|r| navia_core::library::text::sort_key(&r.title));
                rows
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.downloads_view.generation != generation {
                    return;
                }
                this.downloads_view.total = rows.iter().map(|r| r.size).sum();
                this.downloads_view.rows = Rc::new(rows);
                this.downloads_view.loaded = true;
                if this.route == Route::Downloads {
                    this.invalidate_page();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn downloads_count(&self) -> usize {
        if self.downloads_view.loaded { self.downloads_view.rows.len() } else { self.downloaded.len() }
    }

    /// Kept playlists and albums first, then the songs downloaded on their own.
    pub fn build_downloads(&mut self, _layout: &Layout) -> Vec<Block> {
        let rows = self.downloads_view.rows.clone();
        // kept Liked Songs stays on disk while the server has favorites off, unlisted until they're back.
        let kept: Vec<usize> = (0..self.synced.rows.len()).filter(|i| self.favorites_on || self.synced.rows[*i].kind != CollectionKind::Liked).collect();
        let collections = kept.len();
        if rows.is_empty() && collections == 0 {
            return vec![Shell::plain_block(|this, layout, _, _| {
                let empty = this.empty_state("arrow-down-regular", tr("No downloads yet"), tr("Choose Download in the menu of a song, album or playlist to play it offline."), false);
                this.list_page(layout, empty.into_any_element())
            })];
        }
        let mut blocks = vec![Shell::plain_block(|this, layout, _, cx| this.render_downloads_summary(layout, cx)), Block::Spacer(LIST_PAGE_GAP)];
        if collections > 0 {
            blocks.push(Shell::plain_block(|this, layout, _, _| this.downloads_heading(tr("Playlists and Albums"), Some(tr("Kept in step with the server: songs added download by themselves, and songs taken out are removed unless another download holds them.")), layout)));
            blocks.extend(kept.into_iter().map(|i| Shell::plain_block(move |this, layout, _, cx| this.render_collection_row(i, layout, cx))));
        }
        let singles = self.downloads_view.songs();
        if !singles.is_empty() {
            if collections > 0 {
                blocks.push(Block::Spacer(LIST_PAGE_GAP));
                blocks.push(Shell::plain_block(|this, layout, _, _| this.downloads_heading(tr("Songs"), None, layout)));
            }
            self.downloads_view.song_block = blocks.len() + 1;
            blocks.extend(singles.into_iter().enumerate().map(|(pos, i)| Shell::plain_block(move |this, layout, _, cx| this.render_download_row(pos, i, layout, cx))));
        }
        blocks
    }

    /// A section's title and note.
    fn downloads_heading(&self, title: &'static str, note: Option<&'static str>, layout: &Layout) -> AnyElement {
        let t = self.theme;
        let head = div()
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .pb(t.s(6.0))
            .child(div().text_size(t.text(TEXT_SECTION)).font_weight(SECTION_WEIGHT).text_color(t.t1()).child(title))
            .children(note.map(|n| div().mb(t.s(4.0)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(n)));
        self.download_frame(layout, head)
    }

    fn render_collection_row(&mut self, ix: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let main_tokens = f32::from(layout.main_width) / t.token_scale();
        let Some(row) = self.synced.rows.get(ix).cloned() else { return div().into_any_element() };
        let (name, sub, cover, route) = match row.kind {
            CollectionKind::Playlist => {
                let Some(p) = self.playlists_full.iter().find(|p| p.id == row.id).cloned() else { return div().into_any_element() };
                let kind = if p.smart { tr("Smart Playlist") } else { tr("Playlist") };
                let key = self.playlist_art_key(&p.id);
                (p.name.clone(), vec![plain_piece(kind), plain_piece(songs_on_device(p.song_count as usize))], self.artwork(Some(&key), "playlist-regular", 42.0, ArtShape::Rounded(R_SM), layout), Route::Playlist(p.id.clone()))
            }
            CollectionKind::Album => {
                let Some(a) = self.albums.iter().find(|a| a.id == row.id).cloned() else { return div().into_any_element() };
                (a.name.clone(), vec![plain_piece(tr("Album")), self.album_artist_pieces(&a), plain_piece(songs_on_device(a.song_count as usize))], self.artwork(Some(&a.id), "music-notes-fill", 42.0, ArtShape::Rounded(R_SM), layout), Route::Album(a.id.clone()))
            }
            CollectionKind::Liked => {
                let cover = self.artwork(Some(&crate::art::LIKED_COVER.into()), "heart-regular", 42.0, ArtShape::Rounded(R_SM), layout);
                (tr("Liked Songs").into(), vec![plain_piece(songs_on_device(row.status.total as usize))], cover, Route::Liked)
            }
        };
        let sub = self.joined_links(("collection-sub", ix), sub, t.t2().into(), cx);
        let status = &row.status;
        let state = div()
            .flex_grow(1.3)
            .flex_basis(gpui::relative(0.0))
            .min_w(px(0.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(DOWNLOAD_MARK_GAP))
            .text_size(t.text(TEXT_SM))
            .text_color(t.t2())
            .when(status.phase != navia_core::downloads::CollectionPhase::Done, |d| {
                d.child(crate::ui::download_glyph(&t, crate::collection_download::glyph_for(status), crate::collection_download::progress_of(status), DOWNLOAD_MARK, t.t2().into()))
            })
            .child(div().min_w(px(0.0)).truncate().child(crate::collection_download::status_text(status)));
        let open = route.clone();
        let label = div()
            .id(("collection-name", ix))
            .flex()
            .flex_col()
            .min_w(px(0.0))
            .when(main_tokens <= BREAK_STACK, |d| d.flex_1())
            .when(main_tokens > BREAK_STACK, |d| d.flex_grow(2.0).flex_basis(gpui::relative(0.0)))
            .line_height(gpui::relative(1.3))
            .child(div().id("name").font_weight(ROW_TITLE_WEIGHT).truncate().child(name.clone()).full_text_tip(&t, name.clone()))
            .child(div().min_w(px(0.0)).text_size(t.text(TEXT_SM)).child(sub))
            .stop(&t)
            .on_click(cx.listener(move |this, _, _, cx| this.navigate(open.clone(), cx)));
        let (kind, id) = (row.kind, row.id.clone());
        let remove = crate::ui::ink_button(&t, ("collection-remove", ix), tr("Remove Download"), "x-regular", 17.0, t.t2().into(), t.hover_ink())
            .stop(&t)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_collection_download(kind, id.clone(), name.clone(), cx)));
        let line = div()
            .id(("collection-row", ix))
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(14.0))
            .h(t.s(LIST_ROW_H))
            .px(t.s(LIST_ROW_PAD_X))
            .rounded(t.s(R_ROW))
            .hover(|s| s.bg(t.row()))
            .child(div().flex_none().child(cover))
            .child(label)
            .when(main_tokens > BREAK_STACK, |d| d.child(state))
            .child(div().flex_none().w(t.s(72.0)).text_right().text_size(t.text(TEXT_SM)).text_color(t.t2()).child(byte_size(status.bytes, false)))
            .child(remove);
        self.download_frame(layout, line)
    }

    fn download_frame(&self, layout: &Layout, content: impl IntoElement) -> AnyElement {
        self.list_page(layout, content.into_any_element())
    }

    fn render_downloads_summary(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let count = self.downloads_view.rows.len();
        let total = self.downloads_view.total;
        let summary = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(t.s(16.0))
            .text_color(t.t2())
            .child(div().flex().flex_row().child(div().font_weight(EMPHASIS_WEIGHT).text_color(t.t1()).child(songs_on_device(count))).child(div().child(format!(" \u{b7} {}", trf("{size} on this device", &[("size", &byte_size(total, false))])))))
            .child(glass_action(&t, "downloads-clear").child(icon(&t, "trash-regular", 16.0, t.t1())).child(tr("Clear All")).stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                // a hidden Liked Songs and its songs stay while the server has favorites off.
                let keep_liked = !this.favorites_on;
                let cleared: Vec<&DownloadEntry> = this.downloads_view.rows.iter().filter(|r| !(keep_liked && r.liked)).collect();
                let (count, total) = (cleared.len(), cleared.iter().map(|r| r.size).sum());
                let collections = this.synced.rows.iter().filter(|r| !(keep_liked && r.kind == CollectionKind::Liked)).count();
                this.confirm = Some(Confirm::ClearDownloads { count, total, collections });
                cx.notify();
            })));
        self.download_frame(layout, summary)
    }

    /// one song downloaded on its own: `pos` in the listed songs, `ix` in all downloads. it selects like Cached Songs.
    fn render_download_row(&mut self, pos: usize, ix: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(entry) = self.downloads_view.rows.get(ix).cloned() else { return div().into_any_element() };
        let song = ListSong { rowid: entry.rowid, title: entry.title.clone(), artist: entry.artist.clone(), album: entry.album.clone(), album_id: entry.album_id.clone(), size: entry.size };
        let selected = self.selection_list == ListId::Downloads && self.selection.contains(entry.key);
        let id = entry.id.clone();
        let remove = crate::ui::ink_button(&t, "remove", tr("Remove Download"), "x-regular", 17.0, t.t2().into(), t.hover_ink())
            .stop(&t)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.remove_downloads(vec![id.to_string()], cx);
            }))
            .into_any_element();
        let row = self
            .list_song_row(("download-row", ix), &song, selected, vec![remove], layout)
            .stop_row(&t, gpui::px(0.0))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let m = event.modifiers();
                let count = if event.is_keyboard() { 2 } else { event.click_count() };
                this.click_download_row(pos, m.secondary(cx), m.shift, count, cx);
            }))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_download_menu(pos, event.position, cx)));
        self.download_frame(layout, row)
    }

    fn click_download_row(&mut self, pos: usize, ctrl: bool, shift: bool, count: usize, cx: &mut Context<Self>) {
        if count >= 2 && !ctrl && !shift {
            self.play_download_at(pos, cx);
            return;
        }
        self.select_in(ListId::Downloads);
        let keys = self.downloads_view.keys();
        self.selection.click(pos, &keys, ctrl, shift);
        self.invalidate_page();
        cx.notify();
    }

    fn downloads_selected(&self) -> Vec<DownloadEntry> {
        if self.selection_list != ListId::Downloads {
            return Vec::new();
        }
        self.downloads_view.songs().into_iter().map(|i| self.downloads_view.rows[i].clone()).filter(|r| self.selection.contains(r.key)).collect()
    }

    fn open_download_menu(&mut self, pos: usize, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        self.select_in(ListId::Downloads);
        let keys = self.downloads_view.keys();
        self.selection.prepare_context(pos, &keys);
        let chosen = self.downloads_selected();
        let n = chosen.len();
        let mut rows = Vec::new();
        if n == 1 && chosen[0].rowid.is_some() {
            rows.push(MenuRow::item(tr("Play"), "play-regular", move |this, cx| this.play_download_at(pos, cx)));
        }
        let ids: Vec<String> = chosen.iter().map(|r| r.id.to_string()).collect();
        let label: SharedString = if n == 1 { tr("Remove Download").into() } else { trn("Remove {count} Download", "Remove {count} Downloads", n).into() };
        rows.push(MenuRow::item(label, "x-regular", move |this, cx| this.remove_downloads(ids.clone(), cx)));
        self.invalidate_page();
        self.open_menu(rows, position, false, cx);
    }

    /// Delete or Backspace with downloaded songs selected.
    pub fn downloads_remove_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let rows = self.downloads_selected();
        if self.route != Route::Downloads || rows.is_empty() {
            return false;
        }
        self.remove_downloads(rows.iter().map(|r| r.id.to_string()).collect(), cx);
        true
    }

    /// a selectable song row on a list page like Downloads or Cached Songs.
    pub fn list_song_row(&mut self, id: impl Into<gpui::ElementId>, song: &ListSong, selected: bool, buttons: Vec<AnyElement>, layout: &Layout) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let main_tokens = f32::from(layout.main_width) / t.token_scale();
        let playing = song.rowid.is_some_and(|r| self.player.song_ix == Some(r as usize));
        let art = self.artwork(Some(&song.album_id), "music-note-regular", THUMB, ArtShape::Rounded(R_SM), layout);
        let name = div()
            .id("list-song-name")
            .flex()
            .flex_col()
            .min_w(px(0.0))
            .when(main_tokens <= BREAK_STACK, |d| d.flex_1())
            .when(main_tokens > BREAK_STACK, |d| d.flex_grow(2.0).flex_basis(gpui::relative(0.0)))
            .line_height(gpui::relative(1.3))
            .child(div().id("title").font_weight(ROW_TITLE_WEIGHT).truncate().when(playing, |d| d.text_color(t.accent_soft_hsla())).child(song.title.clone()).full_text_tip(&t, song.title.clone()))
            .child(div().id("artist").text_size(t.text(TEXT_SM)).text_color(t.t2()).truncate().child(song.artist.clone()).full_text_tip(&t, song.artist.clone()));
        let (rest, hover) = crate::view_rows::row_fills(&t, selected, false);
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(14.0))
            .h(t.s(LIST_ROW_H))
            .px(t.s(LIST_ROW_PAD_X))
            .rounded(t.s(R_ROW))
            .when_some(rest, |d, bg| d.bg(bg))
            .hover(move |s| s.bg(hover))
            .child(div().flex_none().child(art))
            .child(name)
            .when(main_tokens > BREAK_STACK, |d| d.child(div().flex_grow(1.3).flex_basis(gpui::relative(0.0)).min_w(px(0.0)).text_size(t.text(TEXT_SM)).text_color(t.t2()).truncate().id("album").child(song.album.clone()).full_text_tip(&t, song.album.clone())))
            .child(div().flex_none().w(t.s(72.0)).text_right().text_size(t.text(TEXT_SM)).text_color(t.t2()).child(byte_size(song.size, false)))
            .children(buttons)
    }

    /// plays the listed songs from the one at `pos`, using the songs the library still has.
    pub fn play_download_at(&mut self, pos: usize, cx: &mut Context<Self>) {
        let songs = self.downloads_view.songs();
        if songs.get(pos).is_none_or(|i| self.downloads_view.rows[*i].rowid.is_none()) {
            return;
        }
        let at = songs[..pos].iter().filter(|i| self.downloads_view.rows[**i].rowid.is_some()).count();
        self.core_play_list(self.downloads_view.library_rows(), at, false, cx);
    }

    fn remove_downloads(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(core) = self.core.as_ref() else { return };
        let lib = core.lib.clone();
        self.selection.clear();
        self.invalidate_page();
        cx.background_executor().spawn(async move {
            let _ = lib.downloads.remove(&ids);
        }).detach();
        cx.notify();
    }

    /// Clears all downloads after the dialog, and cancels anything still fetching.
    pub fn clear_all_downloads(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.as_ref() else { return };
        let lib = core.lib.clone();
        self.download_progress.clear();
        let keep = (!self.favorites_on).then_some(CollectionKind::Liked);
        // Kept playlists and albums stop too, so nothing downloads again.
        cx.background_executor().spawn(async move {
            let _ = lib.downloads.clear_all_but(keep);
        }).detach();
        cx.notify();
    }
}
