
use gpui::prelude::*;
use gpui::{AnyElement, Context, SharedString, div};
use navia_core::playlist_import::Service;
use navia_core::playlist_import::public::{Opened, OpenedRow, page_source};
use navia_core::playlist_import::spotify_library::FoundPlaylist;

use crate::focus::FocusStop;
use crate::i18n::{tr, trf, trn, trnf};
use crate::pages::{Block, PageMetrics, Route, RowVariant};
use crate::shell::{Layout, Shell};
use crate::theme::size::{ACTION_ROW_GAP, ACTIONS_LIST_GAP, HEAD_ACTIONS_GAP, HEAD_META_GAP};
use crate::ui::icon_button;
use crate::view_album::{pill_group, text_button};
use crate::view_cards::long_duration;
use crate::view_menu::MenuRow;
use crate::view_playlist_import::ImportMode;

const OPEN_POLL: std::time::Duration = std::time::Duration::from_millis(100);
const OPEN_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

pub fn spotify_picture_key(url: &str) -> SharedString {
    format!("{}{url}", crate::art::AVATAR_PREFIX).into()
}

impl Shell {
    pub fn build_spotify_playlist(&mut self, id: &SharedString, _layout: &Layout) -> Vec<Block> {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return vec![Self::not_found(tr("This playlist isn't in the library"))] };
        lib.open_spotify_playlist(id);
        let opened = match lib.spotify_playlist_opened(id) {
            Some(Ok(opened)) => opened,
            Some(Err(e)) => {
                let said = crate::view_playlist_import::page_error_text(&e, page_source(id).0);
                return vec![Shell::plain_block(move |this, _, _, _| this.empty_state("warning-circle-regular", said.clone(), "", false).into_any_element())];
            }
            None => {
                let found = lib.spotify_playlist_seen(id);
                let mut blocks = Vec::new();
                if let Some(found) = found {
                    let pending = Opened { service: page_source(id).0, playlist: found, total: 0, song_ids: Vec::new(), settled: false, rows: Vec::new() };
                    blocks.push(Shell::plain_block(move |this, layout, _, cx| this.render_spotify_playlist_head(&pending, 0, layout, cx)));
                    blocks.push(Block::Spacer(ACTIONS_LIST_GAP));
                }
                blocks.push(Shell::plain_block(|this, _, _, _| this.loading_state(true)));
                return blocks;
            }
        };
        if self.link_page.as_ref() == Some(id) {
            // a pasted link is kept in Recent Searches as the playlist's name.
            self.link_page = None;
            if let Err(e) = lib.db.remember_search(&opened.playlist.name) {
                eprintln!("navia: search history: {e}");
            }
        }
        let rowids: Vec<(String, u32)> = opened.song_ids.iter().filter_map(|id| lib.db.song_rowids(std::slice::from_ref(id)).ok()?.first().map(|r| (id.clone(), *r))).collect();
        let songs: Vec<u32> = rowids.iter().map(|(_, r)| *r).collect();
        self.core_preload_rows(&songs);
        let length: u32 = opened.song_ids.iter().filter_map(|id| lib.db.song(id).ok().flatten()).filter_map(|s| s.duration).map(|d| d.max(0) as u32).sum();
        let list = self.add_list(songs.clone());
        let head_opened = opened.clone();
        let mut blocks = vec![Shell::plain_block(move |this, layout, _, cx| this.render_spotify_playlist_head(&head_opened, length, layout, cx)), Block::Spacer(HEAD_ACTIONS_GAP)];
        let actions_playlist = opened.playlist.clone();
        blocks.push(Shell::plain_block(move |this, layout, _, cx| this.render_spotify_playlist_actions(&actions_playlist, list, layout, cx)));
        blocks.push(Block::Spacer(ACTIONS_LIST_GAP));
        if opened.rows.is_empty() && opened.settled {
            let total = opened.total as usize;
            blocks.push(Shell::plain_block(move |this, _, _, _| this.empty_state("music-notes-regular", trn("The song isn’t in the library", "None of the {count} songs are in the library", total), "", true).into_any_element()));
        } else if opened.rows.is_empty() {
            blocks.push(Shell::plain_block(|this, _, _, _| this.loading_state(true)));
        } else {
            blocks.push(Shell::plain_block(move |this, layout, _, cx| this.render_table_header(layout, None, None, cx)));
            let places: std::collections::HashMap<&str, usize> = rowids.iter().enumerate().map(|(i, (id, _))| (id.as_str(), i)).collect();
            let count = opened.rows.len();
            let last_song = opened.rows.iter().rposition(|r| matches!(r, OpenedRow::Song(_)));
            for (i, row) in opened.rows.iter().enumerate() {
                match row {
                    OpenedRow::Song(id) => {
                        if let Some(pos) = places.get(id.as_str()).copied() {
                            blocks.push(Block::Table { list, pos, variant: RowVariant::Full });
                        }
                    }
                    OpenedRow::Missing(track) => {
                        let rule_above = last_song.is_some_and(|l| l + 1 == i);
                        let row = crate::view_spotify_account::not_in_library_row(&track.title, &track.artists, &track.album, track.duration_s.unwrap_or(0), rule_above, i + 1 == count);
                        blocks.push(Shell::plain_block(move |this, layout, _, _| this.render_unavailable_row(row.clone(), None, layout)));
                    }
                }
            }
        }
        blocks
    }

    fn render_spotify_playlist_head(&mut self, opened: &Opened, length: u32, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let p = &opened.playlist;
        let cover = p.picture.as_deref().map(spotify_picture_key).unwrap_or_default();
        let mut info = div().flex().flex_col();
        if opened.total > 0 {
            let available = trnf("{found} of {count} song available", "{found} of {count} songs available", opened.total as usize, &[("found", &opened.song_ids.len().to_string())]);
            let meta = if length > 0 { format!("{available} • {}", long_duration(length)) } else { available };
            info = info.child(div().mt(t.s(HEAD_META_GAP)).child(meta));
        }
        let line = self.source_line(opened.service, false, &p.owner_name, p.owner_picture.as_deref(), None, layout).id("spotify-source-line");
        let line = if opened.service == Service::Spotify {
            let link = crate::view_spotify_account::spotify_link(&p.id);
            line.cursor_pointer().on_click(move |_, _, cx| cx.open_url(&link))
        } else {
            line
        };
        info = info.child(div().mt(t.s(crate::theme::size::SHEET_LABEL_GAP)).child(line));
        let mut info = info.into_any_element();
        if !p.description.is_empty() {
            let by = SharedString::from(trf("By {name}", &[("name", &p.owner_name)]));
            let about = crate::view_about::AboutText { title: p.name.clone().into(), subtitle: Some(by), art: (!cover.is_empty()).then(|| cover.clone()), text: p.description.clone().into() };
            let more = self.header_more_text("spotify-playlist-desc", about, cx);
            info = div().child(info).child(more).into_any_element();
        }
        self.render_collection_head(&cover, p.name.clone().into(), info, layout, cx)
    }

    fn render_spotify_playlist_actions(&mut self, p: &FoundPlaylist, list: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let songs = self.page.lists.get(list).cloned().unwrap_or_default();
        let has_songs = !songs.is_empty();
        let (service, source_id) = page_source(&p.id);
        let saved = self.core.as_ref().and_then(|c| navia_core::playlist_import::sync::imported_from(&c.lib.db, service, source_id)).map(|s| s.playlist_id);
        let saving = self.spotify_saving.as_ref().is_some_and(|(id, _)| *id == p.id);
        let save = match saved {
            Some(playlist_id) => text_button(&t, "spotify-go", "playlist-regular", tr("Go to Playlist"), true).stop(&t).on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Playlist(playlist_id.clone().into()), cx))),
            None => {
                let (id, name) = (p.id.clone(), p.name.clone());
                text_button(&t, "spotify-save", "plus-fill", tr("Save"), has_songs && !saving).when(has_songs && !saving, |d| {
                    d.stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        let rows = [(ImportMode::Once, Some(tr("Makes a copy"))), (ImportMode::Sync, (service == Service::Spotify).then(|| tr("Adds what’s new on Spotify")))]
                            .into_iter()
                            .map(|(mode, detail)| {
                                let (id, name) = (id.clone(), name.clone());
                                let action: crate::view_menu::MenuAction = std::rc::Rc::new(move |this: &mut Shell, cx: &mut Context<Shell>| this.save_spotify_playlist(id.clone(), name.clone(), mode, cx));
                                MenuRow::detailed(mode.label(), detail.map(Into::into), false, false, Some(action))
                            })
                            .collect();
                        this.open_toolbar_menu(rows, event, cx);
                    }))
                })
            }
        };
        let (menu_songs, playlist) = (songs.as_ref().clone(), p.clone());
        let more = icon_button(&t, "spotify-more", tr("More"), "dots-three-bold", false).stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let rows = this.public_playlist_menu_rows(&playlist, Some(menu_songs.clone()));
            this.open_toolbar_menu(rows, event, cx);
        }));
        div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(t.s(ACTION_ROW_GAP))
            .px(t.s(m.gutter))
            .w(layout.main_width)
            .child(self.render_play_actions(list, has_songs, None, cx))
            .child(pill_group(&t, vec![save.into_any_element(), more.into_any_element()]))
            .into_any_element()
    }

    /// `songs` are the page's own, otherwise they're read when a row is picked.
    pub fn public_playlist_menu_rows(&mut self, p: &FoundPlaylist, songs: Option<Vec<u32>>) -> Vec<MenuRow> {
        let fetch_id = p.id.clone();
        let fetch: crate::view_menu::PickedSongs = std::rc::Rc::new(move |this, act, cx| this.with_public_songs(fetch_id.clone(), act, cx));
        let (service, source_id) = page_source(&p.id);
        let saved = self.core.as_ref().and_then(|c| navia_core::playlist_import::sync::imported_from(&c.lib.db, service, source_id)).map(|s| s.playlist_id);
        let save = match saved {
            Some(playlist_id) => MenuRow::item(tr("Go to Playlist"), "playlist-regular", move |this, cx| this.navigate(Route::Playlist(playlist_id.clone().into()), cx)),
            None => {
                let items = [(ImportMode::Once, Some(tr("Makes a copy"))), (ImportMode::Sync, (service == Service::Spotify).then(|| tr("Adds what’s new on Spotify")))]
                    .into_iter()
                    .map(|(mode, detail)| {
                        let (id, name) = (p.id.clone(), p.name.clone());
                        let action: crate::view_menu::MenuAction = std::rc::Rc::new(move |this: &mut Shell, cx: &mut Context<Shell>| this.save_spotify_playlist(id.clone(), name.clone(), mode, cx));
                        MenuRow::detailed(mode.label(), detail.map(Into::into), false, false, Some(action))
                    })
                    .collect();
                MenuRow::submenu(tr("Save"), "plus-fill", crate::view_menu::Submenu { lead: Vec::new(), items, find: None, empty: None })
            }
        };
        let source = navia_core::queue_order::QueueSource { name: p.name.clone(), radio: false, link: Some(navia_core::queue_order::SourceLink::PublicPlaylist(p.id.clone())) };
        let playable = songs.as_ref().is_none_or(|s| !s.is_empty());
        self.list_rows(
            songs.as_deref().unwrap_or_default(),
            crate::view_menu::SongList {
                fetch: songs.is_none().then_some(fetch),
                playable: Some(playable),
                downloads: false,
                shares: false,
                tail: [MenuRow::Divider, save].into_iter().chain((service == Service::Spotify).then(|| self.spotify_open_row(&p.id))).collect(),
                ..crate::view_menu::SongList::new(source)
            },
        )
    }

    pub fn open_public_playlist_menu(&mut self, p: &FoundPlaylist, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let rows = self.public_playlist_menu_rows(p, None);
        self.open_menu(rows, position, false, cx);
    }

    fn with_public_songs(&mut self, id: String, act: Box<dyn FnOnce(&mut Shell, Vec<u32>, &mut Context<Shell>)>, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        lib.open_spotify_playlist(&id);
        cx.spawn(async move |this, cx| {
            let since = std::time::Instant::now();
            let answer = loop {
                match lib.spotify_playlist_opened(&id) {
                    Some(Ok(opened)) if opened.settled => break Some(Ok(opened)),
                    Some(Err(e)) => break Some(Err(e)),
                    _ if since.elapsed() > OPEN_WAIT => break None,
                    _ => cx.background_executor().timer(OPEN_POLL).await,
                }
            };
            let _ = this.update(cx, |this, cx| match answer {
                Some(Ok(opened)) => {
                    let songs = lib.db.song_rowids(&opened.song_ids).unwrap_or_default();
                    if songs.is_empty() {
                        this.show_toast(trn("The song isn’t in the library", "None of the {count} songs are in the library", opened.total as usize), cx);
                    } else {
                        act(this, songs, cx);
                    }
                }
                Some(Err(e)) => this.show_toast(crate::view_playlist_import::page_error_text(&e, page_source(&id).0), cx),
                None => this.show_toast(crate::view_playlist_import::read_failed_text(page_source(&id).0), cx),
            });
        })
        .detach();
    }

    fn save_spotify_playlist(&mut self, id: String, name: String, mode: ImportMode, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        if self.spotify_saving.is_some() || lib.with_sources(|s| s.batch.as_ref().is_some_and(|b| !b.finished)) {
            return;
        }
        self.spotify_saving = Some((id.clone(), name));
        let (service, source_id) = page_source(&id);
        lib.import_playlists(vec![(service, source_id.to_string(), mode.keep())], None);
        self.invalidate_page();
        cx.notify();
    }

    pub fn spotify_save_results(&mut self, cx: &mut Context<Self>) {
        let Some((_, name)) = self.spotify_saving.clone() else { return };
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let Some(outcome) = lib.with_sources(|s| s.batch.as_ref().filter(|b| b.finished).and_then(|b| b.done.first().cloned().flatten())) else { return };
        lib.clear_batch_import();
        self.spotify_saving = None;
        let text = match (&outcome.playlist_id, &outcome.problem) {
            (Some(_), _) => match &outcome.cover_problem {
                Some(reason) => trf("Created {name}, but couldn’t set its cover: {reason}", &[("name", &name), ("reason", reason)]),
                None => trnf("Created {name} with {count} song", "Created {name} with {count} songs", outcome.found, &[("name", &name)]),
            },
            (None, Some(problem)) => problem.clone(),
            (None, None) => trn("The song isn’t in the library", "None of the {count} songs are in the library", outcome.total),
        };
        self.show_toast(text, cx);
        if let Some(made) = outcome.playlist_id {
            if let Some(library) = self.library.clone() {
                self.set_playlists(library.playlists());
                self.refresh_sidebar_order();
                self.load_catalog(&library);
            }
            self.navigate(Route::Playlist(made.into()), cx);
        }
        self.invalidate_page();
    }

    pub fn spotify_search_script(&mut self, op: &str, cx: &mut Context<Self>) {
        let (name, value) = op.split_once('+').unwrap_or((op, ""));
        match name {
            "query" => {
                self.navigate(Route::Search, cx);
                self.set_text_value(&crate::ui_controls::TextTarget::Page, value.replace('_', " "), cx);
            }
            "scope" => {
                self.search_view.scope = if value == "playlists" { crate::view_search::SearchScope::Playlists } else { crate::view_search::SearchScope::All };
                self.invalidate_page();
            }
            "open" => self.navigate(Route::SpotifyPlaylist(value.to_string().into()), cx),
            "play" => self.play_page_list(0, 0, false, cx),
            "save" => {
                let Route::SpotifyPlaylist(id) = self.route.clone() else { return };
                let name = self.core.as_ref().and_then(|c| c.lib.spotify_playlist_opened(&id)).and_then(|o| o.ok()).map(|o| o.playlist.name).unwrap_or_default();
                self.save_spotify_playlist(id.to_string(), name, if value == "sync" { ImportMode::Sync } else { ImportMode::Once }, cx);
            }
            _ => {}
        }
        cx.notify();
    }
}
