//! Spotify for the Navia mode: the generic song radio, artist radio, similar artists and playlist extender anyone
//! gets, asked without an account, and for Autoplay the [`station`] of a connected one. only while
//! [`crate::deezer::gate`] is open.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::client::Song;
use crate::deezer::{store, stored};
use crate::library::Library;
use crate::playlist_import::SourceTrack;
use crate::playlist_import::matcher::{Confidence, match_tracks};
use crate::playlist_import::spotify::{SPOTIFY_PARTNER, SPOTIFY_WEB};
use crate::playlist_import::spotify_library::{RemotePlaylist, SimilarArtist, SpotifyLibrary};

const CACHE_PREFIX: &str = "spotify_radio:";
const ARTIST_PREFIX: &str = "spotify_artist_radio:";
const ARTIST_ID_PREFIX: &str = "spotify_artist_id:";
const TRACK_ID_PREFIX: &str = "spotify_track_id:";
const SIMILAR_PREFIX: &str = "spotify_similar:";
pub const KEEP_MS: i64 = 86_400_000;
/// between two radios, so a run of quick skips can't flood Spotify.
pub const RADIO_GAP: Duration = Duration::from_secs(2);
pub const TIMEOUT: Duration = Duration::from_secs(8);
pub const SPREAD_DAYS: i64 = 30;
const DAY_MS: i64 = 86_400_000;
const ARTIST_ID_KEEP_MS: i64 = 90 * DAY_MS;
const ARTIST_MISS_KEEP_MS: i64 = 7 * DAY_MS;
/// an artist's similar artists change slowly.
const SIMILAR_KEEP_MS: i64 = 30 * DAY_MS;

static ANONYMOUS: OnceLock<Arc<SpotifyLibrary>> = OnceLock::new();
static ALLOWED: AtomicBool = AtomicBool::new(false);

/// lets the engine reach Spotify. apps call it at launch, test runs and tests don't.
pub fn allow() {
    ALLOWED.store(true, Ordering::Release);
}

/// the reader the engine asks Spotify with, the same for every account and never signed in. none until [`allow`].
pub fn anonymous() -> Option<Arc<SpotifyLibrary>> {
    ALLOWED.load(Ordering::Acquire).then(|| ANONYMOUS.get_or_init(|| Arc::new(SpotifyLibrary::anonymous(SPOTIFY_PARTNER, SPOTIFY_WEB, None))).clone())
}

/// whether recommendations may ask Spotify now.
pub fn on(db: &Library, offline: bool) -> bool {
    !offline && crate::deezer::gate(db).is_open()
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

/// a song's radio as library songs, kept a day. `wanted` is asked while waiting for a turn: once false, nothing is
/// sent. an ask that started finishes and is kept, even if no longer wanted.
pub async fn radio(db: &Library, reader: &SpotifyLibrary, seed: &Song, wanted: impl Fn() -> bool) -> Vec<Song> {
    kept_or_asked(db, reader, &format!("{CACHE_PREFIX}{}", seed.id), wanted, || ask(db, reader, seed)).await
}

pub async fn artist_radio(db: &Library, reader: &SpotifyLibrary, artist_id: &str, name: &str) -> Vec<Song> {
    kept_or_asked(db, reader, &format!("{ARTIST_PREFIX}{artist_id}"), || true, || ask_artist(db, reader, name)).await
}

async fn kept_or_asked<F: std::future::Future<Output = Option<Vec<String>>>>(db: &Library, reader: &SpotifyLibrary, key: &str, wanted: impl Fn() -> bool, ask: impl FnOnce() -> F) -> Vec<Song> {
    let ids = match cached(db, key, super::playlog::now_ms()) {
        Some(ids) => ids,
        None => {
            let Some(_turn) = reader.radios.take(wanted).await else { return Vec::new() };
            if let Some(ids) = cached(db, key, super::playlog::now_ms()) {
                return ids.iter().filter_map(|id| db.song(id).ok().flatten()).collect();
            }
            match ask().await {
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

/// pages of an account's Autoplay read for one ask at most. each has 50 songs, and a small library has few of them.
pub const STATION_PAGES: usize = 4;
/// ...and then to find the songs suggested before that fit.
pub const EARLIER_PAGES: usize = 2;

/// what a connected account's Autoplay named.
#[derive(Clone, Debug, Default)]
pub struct Station {
    /// the library's songs among it, best first.
    pub songs: Vec<Song>,
    /// their Spotify ids.
    pub tracks: HashMap<String, String>,
    /// the Spotify ids of the rest.
    pub lacking: Vec<String>,
    /// all its pages were read and the library still has too few of the songs.
    pub spent: bool,
}

impl Station {
    /// the Spotify ids of everything it named.
    pub fn named(&self) -> impl Iterator<Item = &String> {
        self.lacking.iter().chain(self.tracks.values())
    }
}

/// the Autoplay of the account `reader` is signed in to, after `seed` and without the songs of `left_out` (Spotify ids,
/// the ones that matter most last): up to `pages` until `deadline`, each other songs than the ones before, while `short`
/// says the library has too few of them. `None` when Spotify didn't answer. never kept, so asking again can bring other
/// songs.
pub async fn station(db: &Library, reader: &SpotifyLibrary, seed: &Song, left_out: &[String], pages: usize, deadline: tokio::time::Instant, short: impl Fn(&[Song]) -> bool) -> Option<Station> {
    let seed_track = tokio::time::timeout_at(deadline, track_id(db, reader, seed)).await.ok()???;
    let mut named = left_out.to_vec();
    let mut station = Station::default();
    for page in 0..pages {
        let tracks = match tokio::time::timeout_at(deadline, reader.autoplay(&seed_track, &named)).await {
            Ok(Ok(tracks)) if !tracks.is_empty() => tracks,
            answered => {
                if let Ok(Err(e)) = answered {
                    tracing::debug!(page, "the account's Autoplay didn't answer: {e}");
                }
                if page == 0 {
                    return None;
                }
                break;
            }
        };
        let ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
        let found = library_ids(db, tracks).await?;
        for (track, song) in ids.iter().zip(found) {
            match song.filter(|id| *id != seed.id) {
                Some(id) if !station.tracks.contains_key(&id) => {
                    station.songs.extend(db.song(&id).ok().flatten());
                    station.tracks.insert(id, track.clone());
                }
                _ => station.lacking.push(track.clone()),
            }
        }
        named.extend(ids);
        if !short(&station.songs) {
            break;
        }
    }
    Some(station)
}

/// the song's track id on Spotify, looked up once and kept, a song it doesn't have for a week. `None` when the lookup
/// failed.
pub async fn track_id(db: &Library, reader: &SpotifyLibrary, song: &Song) -> Option<Option<String>> {
    let key = format!("{TRACK_ID_PREFIX}{}", song.id);
    let now = super::playlog::now_ms();
    if let Some(id) = kept_id(db, &key, now) {
        return Some(id);
    }
    let found = crate::playlist_import::spotify_sync::find_recording(reader, song, true).await.ok()?.map(|t| t.id);
    store(db, &key, found.as_deref().unwrap_or_default(), now);
    Some(found)
}

/// Spotify ids of a playlist's songs, the newest added first, up to `max`: those known, and while fewer than `ready`
/// are known, the newest unknown ones looked up now, at most `lookups`. also how many were looked up.
pub async fn playlist_tracks(db: &Library, reader: &SpotifyLibrary, playlist: &[Song], max: usize, ready: usize, lookups: usize) -> (Vec<String>, usize) {
    let mut asked = 0;
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let (known, unknown) = known_tracks(db, playlist, max);
        if known.len() >= ready || asked >= lookups || unknown.is_empty() {
            return (known, asked);
        }
        let Some((song, _claim)) = unknown.into_iter().find_map(|s| Looking::claim(&s.id).map(|c| (s, c))) else {
            // every unknown song is being looked up by an earlier ask: wait for its answers.
            if tokio::time::Instant::now() >= deadline {
                return (known, asked);
            }
            tokio::time::sleep(LOOKING_POLL).await;
            continue;
        };
        asked += 1;
        if track_id(db, reader, &song).await.is_none() {
            return (known_tracks(db, playlist, max).0, asked);
        }
    }
}

/// looks up at most `lookups` of the playlist's unknown songs one at a time on a spawned task, so later asks know them.
pub fn look_up_later(db: &Library, reader: Arc<SpotifyLibrary>, playlist: &[Song], max: usize, lookups: usize) {
    let unknown: Vec<Song> = known_tracks(db, playlist, max).1.into_iter().take(lookups).collect();
    if unknown.is_empty() {
        return;
    }
    let db = db.clone();
    tokio::spawn(async move {
        for song in unknown {
            let Some(_claim) = Looking::claim(&song.id) else { continue };
            if kept_track_id(&db, &song.id).is_none() && track_id(&db, &reader, &song).await.is_none() {
                break;
            }
        }
    });
}

/// the ids known among the playlist's newest songs, up to `max`, and the songs on the way there not yet looked up.
fn known_tracks(db: &Library, playlist: &[Song], max: usize) -> (Vec<String>, Vec<Song>) {
    let (mut known, mut unknown): (Vec<String>, Vec<Song>) = (Vec::new(), Vec::new());
    for song in playlist.iter().rev() {
        if known.len() >= max {
            break;
        }
        match kept_track_id(db, &song.id) {
            Some(Some(id)) if !known.contains(&id) => known.push(id),
            Some(_) => {}
            None => unknown.push(song.clone()),
        }
    }
    (known, unknown)
}

/// a playlist song being looked up, so a spawned lookup and the next ask never search for the same song at once.
struct Looking(String);

static LOOKING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
const LOOKING_POLL: Duration = Duration::from_millis(100);

impl Looking {
    fn claim(song_id: &str) -> Option<Looking> {
        let mut held = LOOKING.lock().unwrap();
        (!held.iter().any(|h| h == song_id)).then(|| {
            held.push(song_id.to_string());
            Looking(song_id.to_string())
        })
    }
}

impl Drop for Looking {
    fn drop(&mut self) {
        LOOKING.lock().unwrap().retain(|h| h != &self.0);
    }
}

/// a song's Spotify track id from the cache only: `Some(None)` when Spotify lacks it.
pub fn kept_track_id(db: &Library, song_id: &str) -> Option<Option<String>> {
    kept_id(db, &format!("{TRACK_ID_PREFIX}{song_id}"), super::playlog::now_ms())
}

fn kept_id(db: &Library, key: &str, now: i64) -> Option<Option<String>> {
    let (at, id) = stored(db, key)?;
    let keep = if id.is_empty() { ARTIST_MISS_KEEP_MS } else { ARTIST_ID_KEEP_MS };
    (now - at < keep).then(|| Some(id).filter(|id| !id.is_empty()))
}

async fn ask(db: &Library, reader: &SpotifyLibrary, seed: &Song) -> Option<Vec<String>> {
    let Some(track) = track_id(db, reader, seed).await? else {
        return Some(Vec::new());
    };
    let Some(radio) = reader.radio(&track).await.ok()? else {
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
    if let Some(id) = kept_id(db, &key, now) {
        return Some(id);
    }
    let found = reader.find_artist(name).await.ok()?.into_iter().next();
    store(db, &key, found.as_deref().unwrap_or_default(), now);
    Some(found)
}

/// keeps the similar artists an artist page read brought, so whatever reads the page pays for them too.
pub fn keep_similar(db: &Library, artist_id: &str, similar: &[SimilarArtist]) {
    store(db, &format!("{SIMILAR_PREFIX}{artist_id}"), &serde_json::to_string(similar).unwrap_or_default(), super::playlog::now_ms());
}

/// an artist's similar artists (by Spotify id) from the cache only.
pub fn kept_similar(db: &Library, artist_id: &str) -> Option<Vec<SimilarArtist>> {
    let (at, value) = stored(db, &format!("{SIMILAR_PREFIX}{artist_id}"))?;
    (super::playlog::now_ms() - at < SIMILAR_KEEP_MS).then(|| serde_json::from_str(&value).ok()).flatten()
}

/// the similar artists of the artist with this name from the cache only, none when Spotify doesn't know it. `None` when
/// they have to be asked for.
pub fn kept_similar_to(db: &Library, name: &str) -> Option<Vec<SimilarArtist>> {
    match kept_id(db, &format!("{ARTIST_ID_PREFIX}{}", crate::lanyard::matching::key(name)), super::playlog::now_ms())? {
        Some(id) => kept_similar(db, &id),
        None => Some(Vec::new()),
    }
}

/// the library artists similar to the one with this name, as far as they're kept.
pub fn kept_near(db: &Library, name: &str) -> Vec<String> {
    kept_similar_to(db, name).map(|found| in_library(db, &found)).unwrap_or_default()
}

/// the similar artists of the artist with this name, closest first: kept, else read from its page in a turn while
/// `wanted`. without a reader only what's kept.
pub async fn similar_to(db: &Library, reader: Option<&SpotifyLibrary>, name: &str, wanted: impl Fn() -> bool) -> Vec<SimilarArtist> {
    if let Some(found) = kept_similar_to(db, name) {
        return found;
    }
    let Some(reader) = reader else { return Vec::new() };
    let Some(_turn) = reader.radios.take(wanted).await else { return Vec::new() };
    let Some(Some(id)) = artist_id(db, reader, name).await else { return Vec::new() };
    match kept_similar(db, &id) {
        Some(found) => found,
        None => ask_similar(db, reader, &id).await.unwrap_or_default(),
    }
}

async fn ask_similar(db: &Library, reader: &SpotifyLibrary, artist_id: &str) -> Option<Vec<SimilarArtist>> {
    let found = reader.artist_overview(artist_id).await.ok()?.similar;
    keep_similar(db, artist_id, &found);
    Some(found)
}

/// the library artists among `similar`, closest first, each once. matched by name.
pub fn in_library(db: &Library, similar: &[SimilarArtist]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in similar {
        if let Some(a) = db.artist_by_name(&s.name).ok().flatten()
            && !out.contains(&a.id)
        {
            out.push(a.id);
        }
    }
    out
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
