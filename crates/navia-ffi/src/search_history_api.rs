
use navia_core::library::search_history::{OpenedItem, OpenedKind};

use crate::core_api::NaviaCore;
use crate::{AlbumRow, ArtistRow, PlaylistRow, SongRow, album_row, artist_row, playlist_row, song_row};

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchOpenedKind {
    Artist,
    Album,
    Song,
    Playlist,
    Genre,
}

impl From<SearchOpenedKind> for OpenedKind {
    fn from(k: SearchOpenedKind) -> Self {
        match k {
            SearchOpenedKind::Artist => Self::Artist,
            SearchOpenedKind::Album => Self::Album,
            SearchOpenedKind::Song => Self::Song,
            SearchOpenedKind::Playlist => Self::Playlist,
            SearchOpenedKind::Genre => Self::Genre,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum SearchOpenedRow {
    Artist { artist: ArtistRow },
    Album { album: AlbumRow },
    Song { song: SongRow },
    Playlist { playlist: PlaylistRow },
    Genre { name: String },
}

#[derive(uniffi::Record)]
pub struct SearchHistoryRow {
    pub queries: Vec<String>,
    pub opened: Vec<SearchOpenedRow>,
}

#[uniffi::export]
impl NaviaCore {
    pub fn search_history(&self) -> SearchHistoryRow {
        let h = self.db.search_history().unwrap_or_default();
        SearchHistoryRow {
            queries: h.queries,
            opened: h
                .opened
                .into_iter()
                .map(|o| match o {
                    OpenedItem::Artist(a) => SearchOpenedRow::Artist { artist: artist_row(None, a) },
                    OpenedItem::Album(a) => SearchOpenedRow::Album { album: album_row(None, a) },
                    OpenedItem::Song(s) => SearchOpenedRow::Song { song: song_row(None, s) },
                    OpenedItem::Playlist(p) => SearchOpenedRow::Playlist { playlist: playlist_row(p) },
                    OpenedItem::Genre(name) => SearchOpenedRow::Genre { name },
                })
                .collect(),
        }
    }

    pub fn remember_search(&self, query: String) {
        if let Err(e) = self.db.remember_search(&query) {
            tracing::warn!("search history: {e}");
        }
    }

    pub fn forget_search(&self, query: String) {
        if let Err(e) = self.db.forget_search(&query) {
            tracing::warn!("search history: {e}");
        }
    }

    pub fn remember_opened(&self, kind: SearchOpenedKind, id: String) {
        if let Err(e) = self.db.remember_opened(kind.into(), &id) {
            tracing::warn!("search history: {e}");
        }
    }

    pub fn forget_opened(&self, kind: SearchOpenedKind, id: String) {
        if let Err(e) = self.db.forget_opened(kind.into(), &id) {
            tracing::warn!("search history: {e}");
        }
    }

    pub fn clear_search_history(&self) {
        if let Err(e) = self.db.clear_search_history() {
            tracing::warn!("search history: {e}");
        }
    }
}
