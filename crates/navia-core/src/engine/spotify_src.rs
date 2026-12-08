
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

use crate::client::Song;
use crate::deezer::{store, stored};
use crate::library::Library;
use crate::playlist_import::SourceTrack;
use crate::playlist_import::matcher::{Confidence, match_tracks};
use crate::playlist_import::spotify_library::{RemotePlaylist, SpotifyLibrary};

const SETTING_KEY: &str = "spotify_recommendations";
const CACHE_PREFIX: &str = "spotify_radio:";
const ARTIST_PREFIX: &str = "spotify_artist_radio:";
const ARTIST_ID_PREFIX: &str = "spotify_artist_id:";
pub const KEEP_MS: i64 = 86_400_000;
pub const RADIO_GAP: Duration = Duration::from_secs(2);
pub const TIMEOUT: Duration = Duration::from_secs(8);
pub const SPREAD_DAYS: i64 = 30;
const DAY_MS: i64 = 86_400_000;
const ARTIST_ID_KEEP_MS: i64 = 90 * DAY_MS;
const ARTIST_MISS_KEEP_MS: i64 = 7 * DAY_MS;

pub fn setting(db: &Library) -> Option<bool> {
    match db.meta(SETTING_KEY).ok().flatten().as_deref() {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

pub fn set_setting(db: &Library, on: Option<bool>) -> crate::Result<()> {
    db.set_meta(SETTING_KEY, on.map(|on| if on { "1" } else { "0" }))
}

pub fn enabled(db: &Library) -> bool {
    setting(db) != Some(false)
}

static READER: Mutex<Option<Arc<SpotifyLibrary>>> = Mutex::new(None);

/// the open server account's reader, or none. answers kept for another account's reader go.
pub fn set_reader(reader: Option<Arc<SpotifyLibrary>>) {
    let mut held = READER.lock().expect("spotify reader");
    let same = match (held.as_ref(), reader.as_ref()) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (a, b) => a.is_none() && b.is_none(),
    };
    *held = reader;
    drop(held);
    if !same {
        crate::playlist_import::public::forget();
    }
}

/// the account `reader` belongs to is closing: the engine stops asking with it, a newer account's reader stays.
pub fn release(reader: &Arc<SpotifyLibrary>) {
    let mut held = READER.lock().expect("spotify reader");
    if held.as_ref().is_some_and(|r| Arc::ptr_eq(r, reader)) {
        *held = None;
        drop(held);
        crate::playlist_import::public::forget();
    }
}

pub fn reader() -> Option<Arc<SpotifyLibrary>> {
    READER.lock().expect("spotify reader").clone()
}

pub fn usable(db: &Library, reader: Option<&SpotifyLibrary>) -> bool {
    reader.is_some_and(|r| !r.offline() && r.signed_in()) && enabled(db)
}

pub fn open(db: &Library, reader: Option<&SpotifyLibrary>) -> bool {
    usable(db, reader) && super::mode(db) == super::AutoplayMode::Navia
}

#[derive(Debug, Default)]
pub struct Spread {
    seeds: HashMap<String, (Song, String)>,
    named_by: HashMap<String, Vec<String>>,
}

pub(crate) type SpreadMark = (i64, i64, i64);

impl Spread {
    pub fn of(db: &Library) -> Arc<Spread> {
        let now = super::playlog::now_ms();
        let (from, to) = (CACHE_PREFIX.to_string(), format!("{CACHE_PREFIX}\u{10FFFF}"));
        let (count, newest): (i64, i64) = db
            .read(|c| Ok(c.query_row("SELECT count(*), coalesce(max(fetched_ms), 0) FROM deezer_cache WHERE key >= ?1 AND key < ?2", [&from, &to], |r| Ok((r.get(0)?, r.get(1)?)))?))
            .unwrap_or_default();
        let mark = (count, newest, now.div_euclid(DAY_MS));
        let shared = db.engine_shared();
        if let Some(kept) = shared.spread(mark) {
            return kept;
        }
        let rows: Vec<(String, String)> = db
            .read(|c| {
                let mut st = c.prepare_cached("SELECT key, value FROM deezer_cache WHERE key >= ?1 AND key < ?2 AND fetched_ms >= ?3")?;
                let rows = st.query_map(rusqlite::params![from, to, now - SPREAD_DAYS * DAY_MS], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap_or_default();
        let mut spread = Spread::default();
        for (key, value) in rows {
            let seed = key[CACHE_PREFIX.len()..].to_string();
            let Ok(ids) = serde_json::from_str::<Vec<String>>(&value) else { continue };
            let Some(song) = db.song(&seed).ok().flatten() else { continue };
            for id in ids {
                spread.named_by.entry(id).or_default().push(seed.clone());
            }
            let version = crate::autoplay::song_version(&song);
            spread.seeds.insert(seed, (song, version));
        }
        let spread = Arc::new(spread);
        shared.keep_spread(mark, spread.clone());
        spread
    }

    pub fn seeds(&self) -> impl Iterator<Item = (&str, &Song, &str)> {
        self.seeds.iter().map(|(id, (s, v))| (id.as_str(), s, v.as_str()))
    }

    pub fn named_by(&self, song_id: &str) -> &[String] {
        self.named_by.get(song_id).map(Vec::as_slice).unwrap_or(&[])
    }
}

pub fn kept(db: &Library, seed: &str) -> Option<Vec<String>> {
    cached(db, &format!("{CACHE_PREFIX}{seed}"), super::playlog::now_ms())
}

fn cached(db: &Library, key: &str, now_ms: i64) -> Option<Vec<String>> {
    let (at, value) = stored(db, key)?;
    (now_ms - at < KEEP_MS).then(|| serde_json::from_str(&value).ok()).flatten()
}

static LAST: tokio::sync::Mutex<Option<Instant>> = tokio::sync::Mutex::const_new(None);

pub async fn radio(db: &Library, reader: &SpotifyLibrary, seed: &Song) -> Vec<Song> {
    kept_or_asked(db, &format!("{CACHE_PREFIX}{}", seed.id), || ask(db, reader, seed)).await
}

pub async fn artist_radio(db: &Library, reader: &SpotifyLibrary, artist_id: &str, name: &str) -> Vec<Song> {
    kept_or_asked(db, &format!("{ARTIST_PREFIX}{artist_id}"), || ask_artist(db, reader, name)).await
}

async fn kept_or_asked<F: std::future::Future<Output = Option<Vec<String>>>>(db: &Library, key: &str, ask: impl FnOnce() -> F) -> Vec<Song> {
    let ids = match cached(db, key, super::playlog::now_ms()) {
        Some(ids) => ids,
        None => {
            let mut last = LAST.lock().await;
            if let Some(ids) = cached(db, key, super::playlog::now_ms()) {
                return ids.iter().filter_map(|id| db.song(id).ok().flatten()).collect();
            }
            if let Some(at) = *last {
                tokio::time::sleep_until(at + RADIO_GAP).await;
            }
            let asked = ask().await;
            *last = Some(Instant::now());
            match asked {
                Some(ids) => {
                    store(db, key, &serde_json::to_string(&ids).unwrap_or_default(), super::playlog::now_ms());
                    ids
                }
                None => return Vec::new(),
            }
        }
    };
    ids.iter().filter_map(|id| db.song(id).ok().flatten()).collect()
}

async fn ask(db: &Library, reader: &SpotifyLibrary, seed: &Song) -> Option<Vec<String>> {
    let Some(track) = crate::playlist_import::spotify_sync::find_on_spotify(reader, seed).await.ok()? else {
        return Some(Vec::new());
    };
    let Some(radio) = reader.radio(&track.id).await.ok()? else {
        return Some(Vec::new());
    };
    matched(db, radio, Some(&seed.id)).await
}

async fn ask_artist(db: &Library, reader: &SpotifyLibrary, name: &str) -> Option<Vec<String>> {
    let Some(artist) = artist_id(db, reader, name).await? else {
        return Some(Vec::new());
    };
    let Some(radio) = reader.artist_radio(&artist).await.ok()? else {
        return Some(Vec::new());
    };
    matched(db, radio, None).await
}

/// The artist's id on Spotify by name, looked up once and kept, a name it doesn't know for a week.
/// `None` when the lookup failed.
pub async fn artist_id(db: &Library, reader: &SpotifyLibrary, name: &str) -> Option<Option<String>> {
    let key = format!("{ARTIST_ID_PREFIX}{}", crate::lanyard::matching::key(name));
    let now = super::playlog::now_ms();
    if let Some((at, id)) = stored(db, &key) {
        let keep = if id.is_empty() { ARTIST_MISS_KEEP_MS } else { ARTIST_ID_KEEP_MS };
        if now - at < keep {
            return Some(Some(id).filter(|id| !id.is_empty()));
        }
    }
    let found = reader.find_artist(name).await.ok()?.into_iter().next();
    store(db, &key, found.as_deref().unwrap_or_default(), now);
    Some(found)
}

async fn matched(db: &Library, radio: RemotePlaylist, leave_out: Option<&str>) -> Option<Vec<String>> {
    let found = library_ids(db, radio.items.into_iter().map(|i| i.track).collect()).await?;
    let mut ids: Vec<String> = Vec::new();
    for id in found.into_iter().flatten() {
        if Some(id.as_str()) != leave_out && !ids.contains(&id) {
            ids.push(id);
        }
    }
    Some(ids)
}

/// each track's library song id, when the import's matcher is sure enough (exact or likely).
pub(crate) async fn library_ids(db: &Library, tracks: Vec<SourceTrack>) -> Option<Vec<Option<String>>> {
    let db = db.clone();
    let found = tokio::task::spawn_blocking(move || match_tracks(&db, &tracks, |_, _| {})).await.ok()?;
    Some(found.into_iter().map(|m| m.found.filter(|c| matches!(c.confidence, Confidence::Exact | Confidence::Likely)).map(|c| c.song.id)).collect())
}
