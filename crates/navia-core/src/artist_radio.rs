//! Artist Radio: Deezer's artist radio matched to the library, then Spotify's. The server's own radio when both
//! bring nothing, and always in the Server mode.
//! Deezer is only asked when [`crate::deezer::gate`] is open, and a failure falls back silently.
//! Tracks match library songs by name, then by ISRC for a bounded number of misses.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use tokio::time::Instant;

use crate::autoplay::song_version;
use crate::client::{Client, Song};
use crate::engine::{plan, sequence, spotify_src};
use crate::playlist_import::spotify_library::SpotifyLibrary;
use crate::playlist_import::version::Version;
pub use crate::deezer::{Deezer, DeezerError, DeezerTrack, Gate};
use crate::lanyard::matching::{find_named_or_bare, key, names, title_key};
use crate::library::Library;

/// Songs per radio at most, and how many the server's radio is asked for.
pub const RADIO_LEN: usize = 50;
/// the Navia mode fills a station shorter than this from the library. Autoplay carries on from there.
const FILLED: usize = crate::autoplay::SHOWN;
/// how many songs by one artist a filled station's spacing carries.
const PER_ARTIST: usize = FILLED.div_ceil(sequence::ARTIST_WINDOW) * sequence::ARTIST_MAX;
/// how long a start waits for similar artists that aren't kept.
const SIMILAR_WAIT: Duration = Duration::from_secs(2);
/// Radio calls per start at most. Deezer mixes differently on each call, so a second call can add matches.
const RADIO_CALLS: usize = 2;
/// ISRC lookups per radio at most (one request each).
const ISRC_LOOKUPS: usize = 10;

impl Deezer {
    /// Deezer's radio for an artist as library songs, in radio order without repeats or other versions.
    /// Errors only when Deezer gave nothing usable.
    pub async fn library_radio(&self, db: &Library, artist_name: &str) -> Result<DeezerRadio, DeezerError> {
        let deadline = Instant::now() + self.budget;
        let Some(artist) = self.artist_id(db, artist_name, deadline).await? else {
            return Ok(DeezerRadio { found_artist: false, ..Default::default() });
        };
        let owned = owned_artists(db);
        let (mut tracks, mut calls) = match self.cached_radio(artist) {
            Some(tracks) => (tracks, RADIO_CALLS),
            None => (self.radio_call(artist, deadline).await?, 1),
        };
        let mut matches = match_by_name(db, &tracks, &owned);
        while calls < RADIO_CALLS && matches.iter().flatten().count() < RADIO_LEN && deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(1) {
            calls += 1;
            match self.radio_call(artist, deadline).await {
                Ok(more) if more.len() > tracks.len() => {
                    tracks = more;
                    matches = match_by_name(db, &tracks, &owned);
                }
                _ => break,
            }
        }
        // Look up ISRCs only while names left the radio short, and only for artists the library has.
        let short = matches.iter().flatten().count() < RADIO_LEN;
        let wanted: Vec<u64> = tracks.iter().zip(&matches).filter(|(t, m)| short && m.is_none() && artist_owned(&owned, t)).map(|(t, _)| t.id).take(ISRC_LOOKUPS).collect();
        let mut isrcs: HashMap<u64, String> = HashMap::new();
        if !wanted.is_empty() {
            let found = futures_util::future::join_all(wanted.iter().map(|id| self.isrc(*id, deadline))).await;
            isrcs = wanted.into_iter().zip(found).filter_map(|(id, isrc)| Some((id, isrc?))).collect();
        }
        let mut by_isrc = 0;
        if !isrcs.is_empty() {
            let list: Vec<String> = isrcs.values().cloned().collect();
            let songs = db.songs_with_isrc(&list).unwrap_or_default();
            for (track, slot) in tracks.iter().zip(matches.iter_mut()) {
                if slot.is_some() {
                    continue;
                }
                let Some(isrc) = isrcs.get(&track.id) else { continue };
                // Prefer the same album, else the most played song with that recording.
                let album = key(&track.album.title);
                let hits: Vec<&(u32, Song, String)> = songs.iter().filter(|(_, _, i)| i == isrc).collect();
                let pick = hits.iter().find(|(_, s, _)| key(s.album.as_deref().unwrap_or_default()) == album).or(hits.first());
                if let Some((_, song, _)) = pick {
                    *slot = Some(song.clone());
                    by_isrc += 1;
                }
            }
        }
        let mut songs = Vec::new();
        let mut track_ids = Vec::new();
        let mut taken = Taken::default();
        for (track, song) in tracks.iter().zip(matches) {
            if let Some(song) = song.filter(|s| taken.take(s)) {
                songs.push(song);
                track_ids.push(track.id);
            }
        }
        Ok(DeezerRadio { found_artist: true, tracks: tracks.len(), by_isrc, songs, track_ids })
    }
}

/// What Deezer's radio gave for one start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeezerRadio {
    /// Deezer has an artist by this name.
    pub found_artist: bool,
    /// Tracks in the radio.
    pub tracks: usize,
    /// Of `songs`, how many were found by ISRC.
    pub by_isrc: usize,
    /// The library's songs for them, in the radio's order.
    pub songs: Vec<Song>,
    /// The Deezer track each of `songs` stands for.
    pub track_ids: Vec<u64>,
}

/// Where a radio's songs came from, for tests and logs.
#[derive(Clone, Debug, PartialEq)]
pub enum DeezerUse {
    /// The gate was closed, so Deezer wasn't asked.
    NotAllowed(Gate),
    Failed(DeezerError),
    Used(DeezerRadio),
}

/// An Artist Radio of library songs, Deezer's first.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtistRadio {
    pub songs: Vec<Song>,
    /// How many songs at the start of `songs` came from Deezer.
    pub from_deezer: usize,
    pub from_spotify: usize,
    pub deezer: DeezerUse,
}

/// Songs already in the radio, by id and by [`song_version`].
#[derive(Default)]
struct Taken {
    ids: HashSet<String>,
    versions: HashSet<String>,
}

impl Taken {
    fn take(&mut self, song: &Song) -> bool {
        let version = song_version(song);
        if self.ids.contains(&song.id) || (!version.is_empty() && self.versions.contains(&version)) {
            return false;
        }
        self.ids.insert(song.id.clone());
        self.versions.insert(version);
        true
    }
}

/// The library's artist names, as [`key`]s (every name of a joined credit).
pub fn owned_artists(db: &Library) -> HashSet<String> {
    let mut out = HashSet::new();
    for artist in db.list_artists(0, u32::MAX).unwrap_or_default() {
        out.insert(key(&artist.name));
        out.extend(names(&artist.name));
    }
    out
}

/// Whether the library has the track's artist, without which it can't have the song.
fn artist_owned(owned: &HashSet<String>, track: &DeezerTrack) -> bool {
    owned.contains(&key(&track.artist.name)) || names(&track.artist.name).iter().any(|n| owned.contains(n))
}

/// each track's library song by name (the names as given, then bare: `find_named_or_bare`), or
/// `None`.
pub(crate) fn match_by_name(db: &Library, tracks: &[DeezerTrack], owned: &HashSet<String>) -> Vec<Option<Song>> {
    tracks
        .iter()
        .map(|t| {
            if !artist_owned(owned, t) {
                return None;
            }
            find_named_or_bare(db, &t.title, &[t.artist.name.as_str()], &t.album.title, t.duration.map(|d| d * 1000)).map(|(_, s)| s)
        })
        .collect()
}

/// the library's artists that Spotify calls similar, closest first: kept, else read from the artist's page, once.
async fn similar_owned(db: &Library, reader: Option<std::sync::Arc<SpotifyLibrary>>, artist_id: &str, name: &str) -> Vec<String> {
    if let Some(reader) = reader.filter(|_| spotify_src::kept_similar_to(db, name).is_none()) {
        let (db, id, name) = (db.clone(), artist_id.to_string(), name.to_string());
        // spawned, so a read that started finishes and is kept for the next start.
        let read = tokio::spawn(async move {
            let popular = crate::library::essentials::from_spotify(&db, Some(&reader), &name).await;
            db.note_top_songs(&id, &popular.unwrap_or_default());
        });
        let _ = tokio::time::timeout(SIMILAR_WAIT, read).await;
    }
    spotify_src::kept_near(db, name).into_iter().filter(|a| a != artist_id).collect()
}

type Shelf = (String, VecDeque<Song>);

/// an artist's songs, the popular and known ones apart from the rest, each in an order of its own every time.
fn shelves(db: &Library, familiar: &plan::Familiar, artist_id: &str) -> (Shelf, Shelf) {
    let top = db.last_top_songs(artist_id);
    let titles: HashSet<String> = match top.is_empty() {
        true => db.artist(artist_id).ok().flatten().map(|a| crate::engine::deezer_src::kept_top(db, &a.name)).unwrap_or_default().iter().take(plan::NEIGHBOR_SONGS_SHORT).map(|t| title_key(&t.title)).collect(),
        false => HashSet::new(),
    };
    let top: HashSet<&String> = top.iter().take(plan::NEIGHBOR_SONGS_SHORT).collect();
    let songs = plan::artist_songs(db, artist_id, &HashMap::new());
    let order = crate::queue_order::shuffled_order(songs.len(), None, crate::queue_order::random_seed());
    let (first, rest) = crate::queue_order::apply_order(&songs, &order).into_iter().partition(|s| familiar.knows(s) || top.contains(&s.id) || titles.contains(&title_key(&s.title)));
    ((artist_id.to_string(), first), (artist_id.to_string(), rest))
}

/// whether two songs by one artist are versions of the same, also a rework or a title written in two scripts.
fn same_song(a: &Song, b: &Song) -> bool {
    let bare = |s: &Song| Version::parse(&s.title).bare;
    let has = |s: &Song, title: &str| s.title.split(" - ").any(|part| key(part) == title);
    let (x, y) = (bare(a), bare(b));
    x == y || has(a, &y) || has(b, &x)
}

/// one song from each shelf in turn, while the station isn't filled and the artist has fewer than `most` in it.
fn draw(songs: &mut Vec<Song>, shelves: &mut [Shelf], most: usize, take: &mut impl FnMut(&Song) -> bool) {
    let by = |s: &Song, artist: &str| crate::recommend::artist_key(s) == artist || s.artists.iter().any(|a| a.id == artist);
    loop {
        let before = songs.len();
        for (artist, shelf) in shelves.iter_mut() {
            if songs.len() >= FILLED {
                return;
            }
            if songs.iter().filter(|s| by(s, artist)).count() < most
                && let Some(song) = std::iter::from_fn(|| shelf.pop_front()).find(|s| !songs.iter().any(|x| by(x, artist) && same_song(x, s)) && take(s))
            {
                songs.push(song);
            }
        }
        if songs.len() == before {
            return;
        }
    }
}

/// fills a short station from the library: the artist's own songs and those of the similar artists, `near`, as far as
/// the spacing carries each, then the artist's other songs, and only then more by the same similar artists.
fn fill(db: &Library, artist_id: &str, near: &[String], songs: &mut Vec<Song>, take: &mut impl FnMut(&Song) -> bool) {
    let familiar = plan::Familiar::of(Some(db));
    let (own, own_rest) = shelves(db, &familiar, artist_id);
    let (mut own, mut own_rest) = ([own], [own_rest]);
    let (mut others, mut others_rest): (Vec<Shelf>, Vec<Shelf>) = near.iter().take(FILLED).map(|a| shelves(db, &familiar, a)).unzip();
    for most in [PER_ARTIST, FILLED] {
        for shelves in [&mut own[..], &mut own_rest, &mut others, &mut others_rest] {
            draw(songs, shelves, most, take);
        }
    }
}

/// Artist Radio for a library artist, from Deezer's and Spotify's radios. the server's `getSimilarSongs2` fills it up in
/// the Server mode, and in the Navia mode comes in only when both gave nothing: a short station is filled from the
/// library there.
/// Needs a Tokio runtime.
pub async fn artist_radio(client: &Client, db: &Library, deezer: &Deezer, artist_id: &str, artist_name: &str) -> ArtistRadio {
    artist_radio_with(client, db, deezer, spotify_src::anonymous(), artist_id, artist_name).await
}

pub async fn artist_radio_with(client: &Client, db: &Library, deezer: &Deezer, spotify: Option<std::sync::Arc<SpotifyLibrary>>, artist_id: &str, artist_name: &str) -> ArtistRadio {
    let gate = crate::deezer::gate(db);
    let name = if artist_name.trim().is_empty() { db.artist(artist_id).ok().flatten().map(|a| a.name).unwrap_or_default() } else { artist_name.to_string() };
    // counted from the start for both sources, so a slow Deezer doesn't push the server's radio back further.
    let deadline = Instant::now() + spotify_src::TIMEOUT;
    // the Server mode wants the server's songs too, so they're asked for alongside.
    let navia = crate::engine::mode(db) == crate::engine::AutoplayMode::Navia;
    let server = (!navia).then(|| {
        let (client, id) = (client.clone(), artist_id.to_string());
        tokio::spawn(async move { client.similar_songs2(&id, RADIO_LEN as u32).await.unwrap_or_default() })
    });
    let outside = spotify_src::on(db, client.is_offline());
    let reader = spotify.filter(|_| outside && !name.trim().is_empty());
    let spotify = reader.clone().map(|reader| {
        let (db, id, name) = (db.clone(), artist_id.to_string(), name.clone());
        tokio::spawn(async move { spotify_src::artist_radio(&db, &reader, &id, &name).await })
    });
    let deezer_answer = if gate.is_open() && !name.trim().is_empty() { Some(deezer.library_radio(db, &name).await) } else { None };
    let (first, used) = match deezer_answer {
        None => (Vec::new(), DeezerUse::NotAllowed(gate)),
        Some(Err(e)) => {
            tracing::info!(error = %e, "Artist Radio: Deezer gave nothing");
            (Vec::new(), DeezerUse::Failed(e))
        }
        Some(Ok(radio)) => (radio.songs.clone(), DeezerUse::Used(radio)),
    };
    // Like Autoplay, skip short tracks and instrumental versions.
    let junk = crate::engine::junk::Filter::default();
    let no = db.not_recommended_filter();
    let mut taken = Taken::default();
    let mut take = |song: &Song| !junk.leaves_out(song) && !no.blocks(song) && taken.take(song);
    let mut songs = Vec::with_capacity(RADIO_LEN);
    let mut add = |songs: &mut Vec<Song>, list: Vec<Song>, keep: &dyn Fn(&Song) -> bool| {
        for song in list {
            if songs.len() < RADIO_LEN && keep(&song) && take(&song) {
                songs.push(song);
            }
        }
    };
    let deezer_songs = first.clone();
    add(&mut songs, first, &|_| true);
    let from_deezer = songs.len();
    let mut late = false;
    let spotify = match spotify {
        Some(task) if songs.len() < RADIO_LEN => match tokio::time::timeout_at(deadline, task).await {
            Ok(found) => found.unwrap_or_default(),
            Err(_) => {
                late = true;
                Vec::new()
            }
        },
        Some(task) => {
            task.abort();
            Vec::new()
        }
        None => Vec::new(),
    };
    if !spotify.is_empty() {
        let mut hood: HashSet<String> = HashSet::from([artist_id.to_string()]);
        hood.extend(db.similar_stored(&[artist_id.to_string()]).unwrap_or_default().into_values().flatten());
        hood.extend(deezer_songs.iter().map(crate::recommend::artist_key));
        let named: Vec<Song> = deezer_songs.into_iter().chain(spotify.iter().cloned()).collect();
        let fits = plan::fits_artist(db, artist_id, &hood, &named);
        // a library without genres and years can't tell who is close, but an artist named twice belongs there.
        let mut once = HashSet::new();
        let twice = spotify.iter().map(crate::recommend::artist_key).filter(|artist| !once.insert(artist.clone()));
        let near: HashSet<String> = hood.iter().cloned().chain(twice).collect();
        let close = plan::close_to_artist(db, artist_id, &near, &named);
        let spread = spotify_src::Spread::of(db);
        let everywhere = plan::Everywhere::new(&spread, &HashSet::new(), &fits);
        let mut ranked: Vec<(f32, Song)> = spotify.into_iter().enumerate().map(|(i, s)| (plan::rank_weight(i) * if fits(&s) { 1.0 } else { everywhere.factor(&s) }, s)).collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        add(&mut songs, ranked.into_iter().map(|(_, s)| s).collect(), &close);
    }
    let from_spotify = songs.len() - from_deezer;
    match server {
        Some(task) if songs.len() < RADIO_LEN => add(&mut songs, task.await.unwrap_or_default(), &|_| true),
        Some(task) => task.abort(),
        None if songs.is_empty() => add(&mut songs, client.similar_songs2(artist_id, RADIO_LEN as u32).await.unwrap_or_default(), &|_| true),
        None => {}
    }
    if navia {
        if outside && songs.len() < FILLED {
            let found = songs.len();
            // a Spotify that didn't answer in time isn't waited for again.
            let near = similar_owned(db, reader.filter(|_| !late), artist_id, &name).await;
            fill(db, artist_id, &near, &mut songs, &mut take);
            tracing::info!(found, total = songs.len(), similar = near.len(), "Artist Radio filled from the library");
        }
        let items: Vec<sequence::Item> = songs.iter().map(|s| sequence::Item::of(s)).collect();
        songs = sequence::respace(&items, &[], items.len()).into_iter().map(|i| songs[i].clone()).collect();
    }
    if let DeezerUse::Used(radio) = &used {
        tracing::info!(tracks = radio.tracks, matched = radio.songs.len(), by_isrc = radio.by_isrc, from_deezer, total = songs.len(), "Artist Radio from Deezer");
    }
    if from_spotify > 0 {
        tracing::info!(from_spotify, total = songs.len(), "Artist Radio from Spotify");
    }
    ArtistRadio { songs, from_deezer, from_spotify, deezer: used }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taken_drops_repeats_and_other_versions() {
        let song = |id: &str, title: &str| Song { id: id.into(), title: title.into(), artist: Some("A".into()), ..Default::default() };
        let mut taken = Taken::default();
        assert!(taken.take(&song("1", "Song")));
        assert!(!taken.take(&song("1", "Song")));
        assert!(!taken.take(&song("2", "Song - Remastered 2011")));
        assert!(taken.take(&song("3", "Other")));
    }

    #[test]
    fn reworks_and_titles_in_two_scripts_are_the_same_song_and_movements_of_two_works_arent() {
        let same = |a: &str, b: &str| {
            let song = |title: &str| Song { title: title.into(), ..Default::default() };
            same_song(&song(a), &song(b))
        };
        for (a, b) in [("Hide - Slow", "Hide - CS01 Version"), ("Hide", "Hide (Bibio Rework)"), ("Otonoke", "オトノケ - Otonoke")] {
            assert!(same(a, b) && same(b, a), "{a}, {b}");
        }
        for (a, b) in [("The Space", "Space II"), ("Suite I - Allemande", "Suite II - Allemande")] {
            assert!(!same(a, b) && !same(b, a), "{a}, {b}");
        }
    }

    #[test]
    fn tracks_read_leniently() {
        let t: DeezerTrack = serde_json::from_value(serde_json::json!({"id": 5, "title": "T", "duration": 200, "artist": {"id": 1, "name": "A", "picture": "x"}, "album": {"title": "Al", "cover": "y"}})).unwrap();
        assert_eq!((t.id, t.duration, t.artist.name.as_str(), t.album.title.as_str()), (5, Some(200), "A", "Al"));
        let bare: DeezerTrack = serde_json::from_value(serde_json::json!({"id": 6})).unwrap();
        assert!(bare.title.is_empty() && bare.duration.is_none());
    }
}

