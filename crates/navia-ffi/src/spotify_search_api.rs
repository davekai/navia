
use navia_core::deezer::Deezer;
use navia_core::playlist_import::public::{self, Opened, OpenedRow};
use navia_core::playlist_import::spotify_library::FoundPlaylist;
use navia_core::playlist_import::{Service, sync as sources};

use crate::spotify_connect_api::{MissingSongRow, SpotifyConnection, SyncFailure, TwoWayRow};

#[derive(uniffi::Record, Clone, Debug)]
pub struct FoundPlaylistRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub owner_name: String,
    pub picture: Option<String>,
    pub owner_picture: Option<String>,
}

fn found_row(p: FoundPlaylist) -> FoundPlaylistRow {
    FoundPlaylistRow { id: p.id, name: p.name, description: p.description, owner_name: p.owner_name, picture: p.picture, owner_picture: p.owner_picture }
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct FoundPlaylistsRow {
    pub playlists: Vec<FoundPlaylistRow>,
    pub more: bool,
}

fn found_rows(found: public::Found) -> FoundPlaylistsRow {
    FoundPlaylistsRow { playlists: found.playlists.into_iter().map(found_row).collect(), more: found.more }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct OpenedPlaylistRow {
    pub playlist: FoundPlaylistRow,
    pub total: u32,
    pub song_ids: Vec<String>,
    pub settled: bool,
    pub rows: Vec<TwoWayRow>,
}

fn opened_rows(rows: &[OpenedRow]) -> Vec<TwoWayRow> {
    let mut seen = std::collections::HashSet::new();
    rows.iter()
        .enumerate()
        .map(|(i, row)| match row {
            OpenedRow::Song(id) => TwoWayRow::Song { song_id: id.clone() },
            OpenedRow::Missing(t) => {
                let remote_id = if seen.insert(t.id.clone()) && !t.id.is_empty() { t.id.clone() } else { format!("{}#{i}", t.id) };
                TwoWayRow::Missing { song: MissingSongRow { remote_id, title: t.title.clone(), artists: t.artists.clone(), album: t.album.clone(), duration_seconds: t.duration_s } }
            }
        })
        .collect()
}

fn opened_row(o: &Opened) -> OpenedPlaylistRow {
    OpenedPlaylistRow { playlist: found_row(o.playlist.clone()), total: o.total, song_ids: o.song_ids.clone(), settled: o.settled, rows: opened_rows(&o.rows) }
}

#[uniffi::export(callback_interface)]
pub trait OpenedListener: Send + Sync {
    fn on_early(&self, opened: OpenedPlaylistRow);
}

#[uniffi::export(async_runtime = "tokio")]
impl SpotifyConnection {
    pub async fn search_playlists(&self, query: String, pages: u32) -> FoundPlaylistsRow {
        if self.core.test_run {
            return FoundPlaylistsRow::default();
        }
        let library = self.library.clone();
        let found = self.core.on_runtime(async move { public::search(&library, &query, pages as usize).await }).await;
        match found {
            Ok(Ok(found)) => found_rows(found),
            Ok(Err(e)) => {
                tracing::info!("playlist search on Spotify: {e}");
                FoundPlaylistsRow::default()
            }
            Err(_) => FoundPlaylistsRow::default(),
        }
    }

    pub async fn open_playlist(&self, id: String, listener: Box<dyn OpenedListener>) -> Result<OpenedPlaylistRow, SyncFailure> {
        if self.core.test_run {
            return Err(SyncFailure::Unavailable { message: "test run".into() });
        }
        let (library, db) = (self.library.clone(), self.core.db.clone());
        let opened = self.core.on_runtime(async move { public::open(&db, Deezer::shared(), &library, &id, |o| listener.on_early(opened_row(o))).await }).await??;
        Ok(opened_row(&opened))
    }
}

#[uniffi::export]
impl SpotifyConnection {
    pub fn kept_playlist_search(&self, query: String, pages: u32) -> Option<FoundPlaylistsRow> {
        public::kept_search(&query, pages as usize).map(found_rows)
    }

    pub fn saved_as(&self, id: String) -> Option<String> {
        sources::imported_from(&self.core.db, Service::Spotify, &id).map(|i| i.playlist_id)
    }
}
