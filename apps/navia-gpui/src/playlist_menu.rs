
use std::rc::Rc;

use gpui::{Context, Pixels, Point, SharedString};
use navia_core::library::collections::CollectionKind;
use navia_core::queue_order::{QueueSource, SourceLink};

use crate::i18n::{tr, trf};
use crate::pages::Route;
use crate::shell::Shell;
use crate::view_connect::Confirm;
use crate::view_menu::{MenuIcon, MenuRow, PickedSongs, SongList, Submenu};

impl Shell {
    pub fn playlist_menu_rows(&self, id: &SharedString) -> Vec<MenuRow> {
        let Some(p) = self.playlists_full.iter().find(|p| &p.id == id).cloned() else { return Vec::new() };
        let has_songs = p.song_count > 0;
        let play_id = p.id.clone();
        let fetch_id = p.id.clone();
        let mut tail: Vec<MenuRow> = self.pin_row(&p.id).into_iter().collect();
        if p.owned {
            tail.push(MenuRow::Divider);
            tail.push(self.edit_details_row(&p.id));
            tail.push(self.delete_playlist_row(&p.id));
        }
        let fetch: PickedSongs = Rc::new(move |this, act, cx| {
            let read = Box::new(move |this: &mut Shell, songs: Vec<u32>, cx: &mut Context<Shell>| {
                if !songs.is_empty() {
                    act(this, songs, cx)
                }
            });
            this.with_playlist_songs(fetch_id.clone(), read, cx)
        });
        self.list_rows(
            &[],
            SongList {
                download: Some(self.collection_download_row(CollectionKind::Playlist, &p.id, &p.name, has_songs)),
                fetch: Some(fetch),
                play: Some(Rc::new(move |this, shuffle, cx| this.play_playlist(play_id.clone(), shuffle, cx))),
                playable: Some(has_songs),
                share: Some(self.share_row(navia_core::shares::ShareKind::Playlist, p.id.clone())),
                info: Some(self.info_row(crate::view_info::InfoTarget::Playlist(p.id.clone()))),
                tail,
                ..SongList::new(QueueSource { name: p.name.to_string(), radio: false, link: Some(SourceLink::Playlist(p.id.to_string())) })
            },
        )
    }

    pub fn open_playlist_menu(&mut self, id: SharedString, position: Point<Pixels>, cx: &mut Context<Self>) {
        let rows = self.playlist_menu_rows(&id);
        if rows.is_empty() {
            return;
        }
        self.open_menu(rows, position, false, cx);
    }

    pub fn album_menu_rows(&mut self, id: &SharedString) -> Vec<MenuRow> {
        let Some(album) = self.albums.iter().find(|a| &a.id == id).cloned() else { return Vec::new() };
        let songs = self.album_tracks_cached(&album.id);
        let starred = self.album_starred(&album.id);
        let star = album.id.clone();
        self.list_rows(
            &songs,
            SongList {
                favorite: Some(SongList::heart(starred, move |this, cx| this.toggle_album_star(&star, cx))),
                download: Some(self.collection_download_row(CollectionKind::Album, &album.id, &album.name, !songs.is_empty())),
                artist: Some(self.album_artist_row(&album)),
                share: Some(self.share_row(navia_core::shares::ShareKind::Album, album.id.clone())),
                info: Some(self.info_row(crate::view_info::InfoTarget::Album(album.id.clone()))),
                ..SongList::new(QueueSource { name: album.name.to_string(), radio: false, link: Some(SourceLink::Album(album.id.to_string())) })
            },
        )
    }

    pub fn open_album_menu(&mut self, id: SharedString, position: Point<Pixels>, cx: &mut Context<Self>) {
        let rows = self.album_menu_rows(&id);
        if !rows.is_empty() {
            self.open_menu(rows, position, false, cx);
        }
    }

    pub fn artist_menu_rows(&self, id: &SharedString) -> Vec<MenuRow> {
        let Some(artist) = self.artists.iter().find(|a| &a.id == id).cloned() else { return Vec::new() };
        let starred = self.artist_starred(&artist.id);
        let (star, radio, songs) = (artist.id.clone(), artist.id.clone(), artist.id.clone());
        let fetch: PickedSongs = Rc::new(move |this, act, cx| {
            let found = this.artist_playable(&songs);
            if !found.is_empty() {
                act(this, found, cx)
            }
        });
        let mut radios = vec![MenuRow::item(tr("Artist Radio"), "radio-regular", move |this, cx| this.start_artist_radio(&radio, cx))];
        radios.extend(self.not_recommended_artist_row(artist.id.clone(), artist.name.clone()));
        self.list_rows(
            &[],
            SongList {
                favorite: Some(SongList::heart(starred, move |this, cx| this.toggle_artist_star(&star, cx))),
                downloads: false,
                fetch: Some(fetch),
                playable: Some(true),
                radio: radios,
                share: Some(self.share_row(navia_core::shares::ShareKind::Artist, artist.id.clone())),
                info: Some(self.info_row(crate::view_info::InfoTarget::Artist(artist.id.clone()))),
                ..SongList::new(QueueSource { name: artist.name.to_string(), radio: false, link: Some(SourceLink::Artist(artist.id.to_string())) })
            },
        )
    }

    pub fn open_artist_menu(&mut self, id: SharedString, position: Point<Pixels>, cx: &mut Context<Self>) {
        let rows = self.artist_menu_rows(&id);
        if !rows.is_empty() {
            self.open_menu(rows, position, false, cx);
        }
    }

    fn album_artist_row(&self, album: &crate::model::Album) -> MenuRow {
        let mut credited: Vec<(SharedString, SharedString)> = match self.artist_named(&album.artist) {
            Some(a) => vec![(a.name.clone(), a.id.clone())],
            None => crate::song_links::split_credit(&album.artist)
                .into_iter()
                .filter(|(_, is_name)| *is_name)
                .filter_map(|(piece, _)| self.artist_named(&SharedString::from(piece)).map(|a| (a.name.clone(), a.id.clone())))
                .collect(),
        };
        credited.dedup_by(|a, b| a.1 == b.1);
        if credited.len() > 1 {
            let items = credited.into_iter().map(|(name, id)| MenuRow::plain(name, move |this, cx| this.navigate(Route::Artist(id.clone()), cx))).collect();
            return MenuRow::submenu(tr("Go to Artist"), "microphone-stage-regular", Submenu { lead: Vec::new(), items, find: None, empty: None });
        }
        match credited.into_iter().next().map(|(_, id)| id).or_else(|| album.artist_id.clone()) {
            Some(id) => MenuRow::item(tr("Go to Artist"), "microphone-stage-regular", move |this, cx| this.navigate(Route::Artist(id.clone()), cx)),
            None => MenuRow::plain_off(tr("Go to Artist")).with_icon("microphone-stage-regular"),
        }
    }

    fn collection_download_row(&self, kind: CollectionKind, id: &SharedString, name: &SharedString, has_songs: bool) -> MenuRow {
        if !has_songs {
            return MenuRow::disabled(tr("Download"), "arrow-down-regular", tr("No songs to download")).quick(MenuIcon::Named("arrow-down-regular"));
        }
        let (id, name) = (id.clone(), name.clone());
        let on = self.collection_status(kind, &id).is_some();
        let row = MenuRow::item(if on { tr("Remove Download") } else { tr("Download") }, if on { "x-regular" } else { "arrow-down-regular" }, move |this, cx| {
            this.toggle_collection_download(kind, id.clone(), name.clone(), cx)
        });
        row.quick(if on { MenuIcon::Downloaded } else { MenuIcon::Named("arrow-down-regular") })
    }

    pub fn with_playlist_songs(&mut self, id: SharedString, act: Box<dyn FnOnce(&mut Shell, Vec<u32>, &mut Context<Shell>)>, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else {
            let songs = self.library.as_ref().map(|l| l.stored_playlist_songs(&id)).unwrap_or_default();
            act(self, songs, cx);
            return;
        };
        let key = id.to_string();
        let fetch = !crate::core_library::read_only_run();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move {
                    if fetch && lib.db.collection_needs_fetch(CollectionKind::Playlist, &key).unwrap_or(false) {
                        lib.fetch_playlist_songs(&key);
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let songs = this.library.as_ref().map(|l| l.stored_playlist_songs(&id)).unwrap_or_default();
                act(this, songs, cx);
            });
        })
        .detach();
    }

    pub fn edit_details_row(&self, id: &SharedString) -> MenuRow {
        let id = id.clone();
        MenuRow::item(tr("Edit Details\u{2026}"), "pencil-simple-regular", move |this, cx| this.open_edit_playlist(id.clone(), cx))
    }

    pub fn delete_playlist_row(&self, id: &SharedString) -> MenuRow {
        let id = id.clone();
        MenuRow::item(tr("Delete Playlist\u{2026}"), "trash-regular", move |this, cx| this.ask_delete_playlist(id.clone(), cx))
    }

    /// fetches its songs first when this device has none yet.
    pub fn play_playlist(&mut self, id: SharedString, shuffle: bool, cx: &mut Context<Self>) {
        let key = id.clone();
        self.with_playlist_songs(
            id,
            Box::new(move |this, songs, cx| {
                let Some(name) = this.playlists_full.iter().find(|p| p.id == key).map(|p| p.name.to_string()).filter(|_| !songs.is_empty()) else { return };
                this.play_source = Some(QueueSource { name, radio: false, link: Some(SourceLink::Playlist(key.to_string())) });
                this.play_songs(songs, 0, shuffle, cx);
            }),
            cx,
        );
    }

    fn ask_delete_playlist(&mut self, id: SharedString, cx: &mut Context<Self>) {
        let Some(name) = self.playlists_full.iter().find(|p| p.id == id).map(|p| p.name.clone()) else { return };
        let removed = match (self.collection_status(CollectionKind::Playlist, &id), self.core.as_ref()) {
            (Some(_), Some(core)) => core.lib.downloads.removal_plan(CollectionKind::Playlist, &id).map_or(0, |p| p.remove as usize),
            _ => 0,
        };
        self.close_menu(cx);
        self.confirm = Some(Confirm::DeletePlaylist { id, name, removed });
        cx.notify();
    }

    pub fn delete_playlist(&mut self, id: SharedString, cx: &mut Context<Self>) {
        self.confirm = None;
        if let Some(core) = self.core.as_ref() {
            core.lib.delete_playlist(id.to_string());
        }
        cx.notify();
    }

    /// it leaves the sidebar, the Playlists page, the saved order and the pins; its page goes to Playlists.
    pub fn on_playlist_deleted(&mut self, id: String, result: Result<(), String>, cx: &mut Context<Self>) {
        if let Err(message) = result {
            self.show_toast(message, cx);
            return;
        }
        let mut forgot = false;
        for order in self.prefs.sidebar_orders.values_mut() {
            let before = order.len();
            order.retain(|o| *o != id);
            forgot |= order.len() != before;
        }
        for pins in self.prefs.sidebar_pins.values_mut() {
            let before = pins.pinned.len() + pins.unpinned.len();
            pins.pinned.retain(|p| *p != id);
            pins.unpinned.retain(|p| *p != id);
            forgot |= pins.pinned.len() + pins.unpinned.len() != before;
        }
        if forgot {
            self.prefs.save();
        }
        if let Some(library) = self.library.clone() {
            self.playlists = library.playlists();
            self.playlists_full = library.playlist_details();
            self.refresh_sidebar_order();
        }
        let on_page = matches!(&self.route, Route::Playlist(p) | Route::SmartEditor(Some(p)) if p.as_ref() == id);
        if on_page {
            self.navigate(Route::Playlists, cx);
        }
        self.invalidate_page();
        cx.notify();
    }

    /// what goes, for everyone and from this device.
    pub fn delete_playlist_text(name: &str, removed: usize) -> (String, String) {
        let mut body = tr("It\u{2019}s removed from the server for everyone.").to_string();
        if removed > 0 {
            body.push(' ');
            body.push_str(&crate::i18n::trn("Its {count} downloaded song is removed from this device too.", "Its {count} downloaded songs are removed from this device too.", removed));
        }
        (trf("Delete \u{201c}{name}\u{201d}?", &[("name", name)]), body)
    }
}
