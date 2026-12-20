//! an artist's top songs from the best source the settings allow (Spotify, then Deezer, then the
//! server), matched to the library so the regular version wins, and kept for the day and source.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use rusqlite::{OptionalExtension, params};
use tokio::time::Instant;

use super::Library;
use crate::autoplay::{Externals, main_artist, song_version};
use crate::client::{Client, Song};
use crate::deezer::{Deezer, DeezerTrack};
use crate::engine::{deezer_src, spotify_src};
use crate::error::Result;
use crate::lanyard::matching::bare_title;
use crate::playlist_import::SourceTrack;
use crate::playlist_import::spotify_library::SpotifyLibrary;
use crate::playlist_import::version::Version;

/// tiles at most.
pub const ESSENTIALS: usize = 12;
/// the fewest library songs that make a tile.
pub const ESSENTIALS_MIN: usize = 8;
/// how far down the top artists to look, so the work stays bounded.
pub const LOOK_AT: usize = 80;
/// artists asked about at once. each answer can mean an external lookup on the server.
pub const ASK_AT_ONCE: usize = 3;
/// songs asked for. the count applies before the server matches its library, so ask for plenty.
pub const TOP_COUNT: u32 = 50;
/// the list's length: Spotify's 10 most popular songs, topped up from Deezer's top tracks.
pub const FULL: usize = 25;
/// Artists asked about on Spotify in one refresh, so the account isn't asked too much at once.
/// The rest take the next source, and a later refresh asks Spotify about them.
pub const SPOTIFY_ASKS: usize = 20;
/// time Deezer gets for one artist, from the name lookup to the top tracks.
/// a stored answer that is never today's.
const NO_DAY: i64 = 0;
const DEEZER_TIME: Duration = Duration::from_secs(6);
/// artists waiting for a prefetch at most. the newest stay, as the likeliest to be opened next.
pub const PREFETCH_QUEUE: usize = 8;
/// how often a prefetch checks whether the pages' lookups are done.
const PREFETCH_YIELD: Duration = Duration::from_millis(50);

/// one ask per artist and library at a time, so a page opened while its prefetch runs waits for that answer.
static ASKING: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Mutex::default);
/// the pages' lookups running, which prefetches wait behind.
static FOREGROUND: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopSource {
    Spotify,
    Deezer,
    Server,
}

impl TopSource {
    pub fn key(self) -> &'static str {
        match self {
            TopSource::Spotify => "spotify",
            TopSource::Deezer => "deezer",
            TopSource::Server => "server",
        }
    }
}

/// the sources the settings allow, best first, the server always last.
pub fn top_sources(library: &Library, ext: &Externals) -> Vec<TopSource> {
    let mut out = Vec::new();
    if ext.spotify.is_some() && crate::deezer::gate(library).is_open() {
        out.push(TopSource::Spotify);
    }
    if crate::deezer::gate(library).is_open() {
        out.push(TopSource::Deezer);
    }
    out.push(TopSource::Server);
    out
}

/// a tile: the artist and their top songs in the library, without other versions of a song.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Essential {
    pub artist_id: String,
    pub songs: Vec<u32>,
}

impl Library {
    /// an artist's top song ids as stored today, from whichever source, if it was asked today.
    pub fn top_songs_for_day(&self, artist_id: &str, local_day: i64) -> Result<Option<Vec<String>>> {
        Ok(self.stored_top_songs(artist_id, local_day)?.map(|(_, ids)| ids))
    }

    /// today's answer from the best source the settings allow, without asking anyone, empty when it found nothing.
    /// `None` when it has to be asked.
    pub fn kept_top_songs(&self, artist_id: &str, local_day: i64) -> Result<Option<Vec<String>>> {
        let best = top_sources(self, &Externals::shared())[0];
        Ok(self.stored_top_songs(artist_id, local_day)?.filter(|(source, _)| source == best.key()).map(|(_, ids)| ids))
    }

    fn stored_top_songs(&self, artist_id: &str, local_day: i64) -> Result<Option<(String, Vec<String>)>> {
        let stored: Option<(i64, String, String)> = self.read(|c| Ok(c.query_row("SELECT day, source, ids FROM top_songs WHERE artist_id = ?1", [artist_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?))?;
        Ok(stored.filter(|(day, _, _)| *day == local_day).map(|(_, source, ids)| (source, serde_json::from_str(&ids).unwrap_or_default())))
    }

    /// an artist's top song ids from any day, best first, for an order and not for a page.
    pub(crate) fn last_top_songs(&self, artist_id: &str) -> Vec<String> {
        let stored: Result<Option<String>> = self.read(|c| Ok(c.query_row("SELECT ids FROM top_songs WHERE artist_id = ?1", [artist_id], |r| r.get(0)).optional()?));
        stored.ok().flatten().and_then(|ids| serde_json::from_str(&ids).ok()).unwrap_or_default()
    }

    /// keeps the popular songs an artist page read brought when nothing is stored, under no day, so a page still asks.
    pub(crate) fn note_top_songs(&self, artist_id: &str, ids: &[String]) {
        if !ids.is_empty() && self.last_top_songs(artist_id).is_empty() {
            let _ = self.store_top_songs(artist_id, TopSource::Spotify, NO_DAY, ids);
        }
    }

    /// `source` is the best source the settings allowed when asked, whichever answered.
    pub fn store_top_songs(&self, artist_id: &str, source: TopSource, local_day: i64, ids: &[String]) -> Result<()> {
        let json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        self.write_quiet(|tx| {
            tx.execute(
                "INSERT INTO top_songs (artist_id, day, source, ids) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(artist_id) DO UPDATE SET day = excluded.day, source = excluded.source, ids = excluded.ids",
                params![artist_id, local_day, source.key(), json],
            )?;
            Ok(())
        })
    }

    /// library rows for top song ids, in order, each song once.
    pub fn top_song_rows(&self, ids: &[String]) -> Result<Vec<u32>> {
        let mut seen = HashSet::new();
        Ok(self.song_rowids(ids)?.into_iter().filter(|r| seen.insert(*r)).collect())
    }

    /// Essentials from what's stored for today, without asking the server.
    pub fn essentials(&self, local_day: i64) -> Result<Vec<Essential>> {
        let mut out = Vec::new();
        let no = self.not_recommended_filter();
        for a in self.home_taste()?.artists_now().into_iter().filter(|a| !no.blocks_artist(&a.id)).take(LOOK_AT) {
            if out.len() == ESSENTIALS {
                break;
            }
            if let Some(ids) = self.top_songs_for_day(&a.id, local_day)?
                && let Some(e) = self.essential(&a.id, &ids)?
            {
                out.push(e);
            }
        }
        Ok(out)
    }

    pub fn essential_songs(&self, artist_id: &str, local_day: i64) -> Result<Vec<u32>> {
        match self.top_songs_for_day(artist_id, local_day)? {
            Some(ids) => self.essential_rows(&ids),
            None => Ok(Vec::new()),
        }
    }

    fn essential(&self, artist_id: &str, ids: &[String]) -> Result<Option<Essential>> {
        let songs = self.essential_rows(ids)?;
        Ok((songs.len() >= ESSENTIALS_MIN).then(|| Essential { artist_id: artist_id.to_string(), songs }))
    }

    fn essential_rows(&self, ids: &[String]) -> Result<Vec<u32>> {
        let rows = self.top_song_rows(ids)?;
        let mut versions = HashSet::new();
        let no = self.not_recommended_filter();
        Ok(self.songs_by_rowid(&rows)?.into_iter().filter(|(_, s)| !no.blocks(s) && versions.insert(song_version(s))).map(|(r, _)| r).collect())
    }
}

/// an artist's top song ids: today's stored answer from the best source the settings allow, else
/// asked anew (read-only everywhere) and kept for the day. a failed server ask with nothing else
/// found isn't kept, so it's tried again.
pub async fn top_songs(client: &Client, library: &Library, artist_id: &str, artist_name: &str, by_id: bool, local_day: i64) -> Result<Vec<String>> {
    FOREGROUND.fetch_add(1, Ordering::SeqCst);
    let found = top_songs_with(client, library, &Externals::shared(), artist_id, artist_name, by_id, local_day).await;
    FOREGROUND.fetch_sub(1, Ordering::SeqCst);
    found
}

pub async fn top_songs_with(client: &Client, library: &Library, ext: &Externals<'_>, artist_id: &str, artist_name: &str, by_id: bool, local_day: i64) -> Result<Vec<String>> {
    let best = top_sources(library, ext)[0];
    // an empty answer is asked again: the server can come up empty for a while, such as before its agents answer.
    let kept = |any: bool| -> Result<Option<Vec<String>>> { Ok(library.stored_top_songs(artist_id, local_day)?.filter(|(source, ids)| source == best.key() && (any || !ids.is_empty())).map(|(_, ids)| ids)) };
    if let Some(ids) = kept(false)? {
        return Ok(ids);
    }
    let key = format!("{}\n{artist_id}", library.path().display());
    let gate = ASKING.lock().unwrap().entry(key.clone()).or_default().clone();
    let (turn, waited) = match gate.clone().try_lock_owned() {
        Ok(turn) => (turn, false),
        Err(_) => (gate.clone().lock_owned().await, true),
    };
    // after waiting on another ask for the artist, its answer stands, even an empty one.
    let found = match kept(waited)? {
        Some(ids) => Ok(ids),
        None => ask_top_songs(client, library, ext, artist_id, artist_name, by_id, local_day).await,
    };
    drop(turn);
    let mut asking = ASKING.lock().unwrap();
    if Arc::strong_count(&gate) == 2 {
        asking.remove(&key);
    }
    found
}

async fn ask_top_songs(client: &Client, library: &Library, ext: &Externals<'_>, artist_id: &str, artist_name: &str, by_id: bool, local_day: i64) -> Result<Vec<String>> {
    let sources = top_sources(library, ext);
    let best = sources[0];
    let name = match artist_name.trim() {
        "" => library.artist(artist_id)?.map(|a| a.name).unwrap_or_default(),
        name => name.to_string(),
    };
    // each source's songs in its order, topped up from the next until the list is full, each title once: a live take
    // or a version with a guest is the same song on an artist's page.
    let (mut ids, mut versions) = (Vec::new(), HashSet::new());
    for source in &sources {
        let asked = match source {
            TopSource::Spotify => from_spotify(library, ext.spotify.as_deref(), &name).await,
            TopSource::Deezer => from_deezer(library, ext.deezer, &name).await,
            // the server is the fallback only: with the outside sources on, it's asked when they found nothing.
            TopSource::Server if !ids.is_empty() => break,
            TopSource::Server => match from_server(client, library, artist_id, &name, by_id).await {
                Ok(found) => Some(found),
                Err(e) if ids.is_empty() => return Err(e),
                Err(_) => None,
            },
        };
        for id in asked.into_iter().flatten() {
            let version = library.song(&id)?.map_or_else(|| id.clone(), |s| crate::lanyard::matching::title_key(&s.title));
            if versions.insert(version) {
                ids.push(id);
            }
        }
        if ids.len() >= FULL {
            break;
        }
    }
    library.store_top_songs(artist_id, best, local_day, &ids)?;
    Ok(ids)
}

/// artists' top songs asked ahead, for artists about to be opened (hovered, on Home, playing), and kept in the
/// database for the day. one artist at a time, the newest first, behind the pages' own lookups.
#[derive(Default)]
pub struct TopPrefetch {
    queue: Mutex<VecDeque<Wanted>>,
    running: AtomicBool,
}

struct Wanted {
    client: Client,
    library: Library,
    artist_id: String,
    by_id: bool,
}

impl TopPrefetch {
    pub fn shared() -> &'static TopPrefetch {
        static SHARED: OnceLock<TopPrefetch> = OnceLock::new();
        SHARED.get_or_init(TopPrefetch::default)
    }

    /// queues the artist and, unless a prefetch is already running, works through the queue until it's empty. asks
    /// nothing while offline or once today's answer from the best source is kept, even an empty one (the page asks
    /// that again), and only the sources the settings allow.
    pub async fn want(&self, client: Client, library: Library, artist_id: String, by_id: bool) {
        if client.is_offline() || library.kept_top_songs(&artist_id, today()).ok().flatten().is_some() {
            return;
        }
        {
            let mut queue = self.queue.lock().unwrap();
            queue.retain(|w| w.artist_id != artist_id || w.library.path() != library.path());
            queue.push_back(Wanted { client, library, artist_id, by_id });
            while queue.len() > PREFETCH_QUEUE {
                queue.pop_front();
            }
        }
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        loop {
            let next = self.queue.lock().unwrap().pop_back();
            let Some(w) = next else {
                self.running.store(false, Ordering::SeqCst);
                // one queued after the last pop and before the store above would otherwise wait for the next want.
                if self.queue.lock().unwrap().is_empty() || self.running.swap(true, Ordering::SeqCst) {
                    return;
                }
                continue;
            };
            while FOREGROUND.load(Ordering::SeqCst) > 0 {
                tokio::time::sleep(PREFETCH_YIELD).await;
            }
            if w.client.is_offline() {
                continue;
            }
            if let Err(e) = top_songs_with(&w.client, &w.library, &Externals::shared(), &w.artist_id, "", w.by_id, today()).await {
                tracing::debug!("top songs prefetch for {}: {e}", w.artist_id);
            }
        }
    }
}

fn today() -> i64 {
    super::taste::local_day(super::taste::now_unix())
}

/// the artist page's popular tracks, as library songs. `None` when it failed. the page's similar artists are kept for
/// Autoplay.
pub(crate) async fn from_spotify(library: &Library, reader: Option<&SpotifyLibrary>, name: &str) -> Option<Vec<String>> {
    let reader = reader.filter(|_| !name.is_empty())?;
    let ask = async {
        let Some(artist) = spotify_src::artist_id(library, reader, name).await? else { return Some(Vec::new()) };
        let page = reader.artist_overview(&artist).await.ok()?;
        spotify_src::keep_similar(library, &artist, &page.similar);
        spotify_src::library_ids(library, page.top_tracks).await
    };
    let found = tokio::time::timeout(spotify_src::TIMEOUT, ask).await.ok()??;
    Some(found.into_iter().flatten().collect())
}

/// Deezer's top tracks for the artist (kept a week), as library songs.
async fn from_deezer(library: &Library, deezer: &Deezer, name: &str) -> Option<Vec<String>> {
    let deadline = Instant::now() + DEEZER_TIME;
    let artist = deezer_src::artist(library, deezer, name, deadline).await?;
    let tracks = deezer_src::top(library, deezer, artist, deadline).await.iter().map(deezer_track).collect();
    Some(spotify_src::library_ids(library, tracks).await?.into_iter().flatten().collect())
}

fn deezer_track(t: &DeezerTrack) -> SourceTrack {
    SourceTrack {
        id: t.id.to_string(),
        title: t.title.clone(),
        artists: vec![t.artist.name.clone()],
        album: t.album.title.clone(),
        duration_s: t.duration.map(|d| d as u32),
        ..Default::default()
    }
}

/// the server's top songs, each demo, take or live cut swapped for the library's regular version
/// when it has one.
async fn from_server(client: &Client, library: &Library, artist_id: &str, name: &str, by_id: bool) -> Result<Vec<String>> {
    let songs = client.artist_top_songs(artist_id, name, by_id, TOP_COUNT).await?;
    let regular = regular_versions(library, &songs).await;
    Ok(songs.into_iter().zip(regular).map(|(s, regular)| regular.unwrap_or(s.id)).collect())
}

async fn regular_versions(library: &Library, songs: &[Song]) -> Vec<Option<String>> {
    let mut out = vec![None; songs.len()];
    let other: Vec<usize> = (0..songs.len()).filter(|i| !Version::parse(&songs[*i].title).with_album(songs[*i].album.as_deref().unwrap_or_default()).tags.is_empty()).collect();
    if other.is_empty() {
        return out;
    }
    // the plain title with no album or length, which would carry the other version's marks.
    let tracks = other.iter().map(|i| SourceTrack { title: bare_title(&songs[*i].title).to_string(), artists: vec![main_artist(&songs[*i]).to_string()], ..Default::default() }).collect();
    for (i, id) in other.into_iter().zip(spotify_src::library_ids(library, tracks).await.unwrap_or_default()) {
        out[i] = id;
    }
    out
}

/// Essentials for today, asking about artists not asked yet today, [`ASK_AT_ONCE`] at a time,
/// until [`ESSENTIALS`] tiles are found or [`LOOK_AT`] artists were looked at. the tiles are the
/// same as asking one artist at a time.
pub async fn refresh_essentials(client: &Client, library: &Library, by_id: bool, local_day: i64) -> Result<Vec<Essential>> {
    let ext = Externals::shared();
    let taste = library.home_taste()?;
    let mut artists = Vec::new();
    let no = library.not_recommended_filter();
    for a in taste.artists_now().into_iter().filter(|a| !no.blocks_artist(&a.id)).take(LOOK_AT) {
        if let Some(artist) = library.artist(&a.id)? {
            artists.push((a.id.clone(), artist.name));
        }
    }
    // answers come back in order, so an artist starting after the tiles are full is never needed.
    let (found, asks) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let futures: Vec<_> = artists.iter().map(|(id, name)| try_artist(client, library, &ext, id, name, by_id, local_day, &found, &asks)).collect();
    let mut answers = futures_util::stream::iter(futures).buffered(ASK_AT_ONCE);
    let mut out = Vec::new();
    while let Some(answer) = answers.next().await {
        if let Some(e) = answer
            && out.len() < ESSENTIALS
        {
            out.push(e);
            found.fetch_add(1, Ordering::SeqCst);
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn try_artist(client: &Client, library: &Library, ext: &Externals<'_>, id: &str, name: &str, by_id: bool, local_day: i64, found: &AtomicUsize, asks: &AtomicUsize) -> Option<Essential> {
    if found.load(Ordering::SeqCst) >= ESSENTIALS {
        return None;
    }
    let kept = library.stored_top_songs(id, local_day).ok().flatten().is_some_and(|(source, ids)| source == TopSource::Spotify.key() && !ids.is_empty());
    let spared;
    let ext = if ext.spotify.is_some() && !kept && asks.fetch_add(1, Ordering::SeqCst) >= SPOTIFY_ASKS {
        spared = Externals { deezer: ext.deezer, spotify: None };
        &spared
    } else {
        ext
    };
    match top_songs_with(client, library, ext, id, name, by_id, local_day).await {
        Ok(ids) => library.essential(id, &ids).ok().flatten(),
        Err(e) => {
            tracing::debug!("top songs for {id}: {e}");
            None
        }
    }
}
