
use navia_core::deezer::Deezer;
use navia_core::playlist_import::public::{self, Opened, OpenedRow};
use navia_core::playlist_import::spotify_library::FoundPlaylist;
use navia_core::playlist_import::sync as sources;

use crate::import_api::{ImportFailure, ImportService, service_row};
use crate::spotify_connect_api::{MissingSongRow, SpotifyConnection, TwoWayRow};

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
    pub service: ImportService,
    /// the service's own id, `playlist.id` being the page's key.
    pub source_id: String,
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
    OpenedPlaylistRow { service: service_row(o.service), source_id: public::page_source(&o.playlist.id).1.to_string(), playlist: found_row(o.playlist.clone()), total: o.total, song_ids: o.song_ids.clone(), settled: o.settled, rows: opened_rows(&o.rows) }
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

    /// a playlist page by its key, read as an import reads it: through the account when signed in.
    pub async fn open_playlist(&self, key: String, listener: Box<dyn OpenedListener>) -> Result<OpenedPlaylistRow, ImportFailure> {
        let unavailable = |message: String| ImportFailure::Unavailable { message };
        if self.core.test_run {
            return Err(unavailable("test run".into()));
        }
        let (spotify, db) = (self.core.spotify_reader().map_err(|e| unavailable(e.to_string()))?, self.core.db.clone());
        let opened = self.core.on_runtime(async move { public::open(&db, Deezer::shared(), &spotify, &key, |o| listener.on_early(opened_row(o))).await }).await.map_err(|e| unavailable(e.to_string()))??;
        Ok(opened_row(&opened))
    }
}

#[uniffi::export]
impl SpotifyConnection {
    pub fn kept_playlist_search(&self, query: String, pages: u32) -> Option<FoundPlaylistsRow> {
        public::kept_search(&query, pages as usize).map(found_rows)
    }

    pub fn saved_as(&self, key: String) -> Option<String> {
        let (service, id) = public::page_source(&key);
        sources::imported_from(&self.core.db, service, id).map(|i| i.playlist_id)
    }
}

/// the playlist page's key for text pasted into Search, when it's a Deezer or Spotify playlist link.
#[uniffi::export]
pub fn public_playlist_key(text: String) -> Option<String> {
    public::link_key(&text)
}

#[uniffi::export]
pub fn public_playlist_service(key: String) -> ImportService {
    service_row(public::page_source(&key).0)
}
