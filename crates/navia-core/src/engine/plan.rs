//! The Navia mode's plan for one context. Candidates come from collaborative sources around the
//! anchor songs, are scored by relatedness, then put in a soft play order.
//!
//! relatedness is a noisy-OR over the lists naming a song, `1 − Π(1 − w·e)`. when fewer than [`QUALIFY_MIN`]
//! qualify, the previous anchor's song radio fills in first, then the neighbor artists' songs, then tags, and tags
//! never qualify a song alone. genre and era are mild multipliers, and plays and stars only order songs within one
//! [`BAND`]. ties hash the anchor, the ask and the song.

use std::collections::{HashMap, HashSet};

use super::sequence::{Entry, Item, Step, soft_order};
use crate::autoplay::song_version;
use crate::client::Song;
use crate::library::Library;
use crate::recommend::{artist_key, genre_match};

/// Similar songs asked per anchor.
pub const SIMILAR_ASK: u32 = 60;
/// The rank at which a list's evidence halves.
pub const RANK_HALF: f32 = 20.0;
/// The anchor artist's songs taken, top first.
pub const ARTIST_SONGS: usize = 30;
pub const NEIGHBORS: usize = 35;
/// the previous anchor's song radio's list weight, under the lead's own.
pub const PREVIOUS_WEIGHT: f32 = 0.65;
pub const NEIGHBOR_SONGS: usize = 5;
/// ...and of each when that still leaves too few.
pub const NEIGHBOR_SONGS_SHORT: usize = 15;
/// below this many qualifying songs by other artists the previous radio and then neighbors fill in: enough for a list of
/// [`crate::autoplay::SHOWN`] that keeps the anchor's artist under [`super::sequence::ARTIST_CEILING`].
pub const QUALIFY_MIN: usize = crate::autoplay::SHOWN - super::sequence::ARTIST_CEILING;
/// a neighbor's songs from within this many years of the lead's come first, when both years are known.
pub const NEIGHBOR_YEARS: i32 = 10;
/// The tag tier: songs within this many years of the anchor.
pub const TAG_YEARS: i32 = 5;
pub const TAG_SONGS: usize = 60;
const TAG_SCAN: i64 = 2000;
pub const GENRE_FLOOR: f32 = 0.85;
pub const ERA_FLOOR: f32 = 0.8;
/// Years apart at which the era multiplier reaches its floor.
pub const ERA_SPAN: f32 = 25.0;
/// Scores within this ratio of each other are a band, ordered by plays and stars.
pub const BAND: f32 = 1.1;
/// How many songs on either side of the anchor judge a playlist's coherence.
const PLAYLIST_NEAR: usize = 20;
pub const CLOSE_YEARS: i32 = 15;

pub const SPREAD_MIN: f32 = 3.0;
pub const SPREAD_SHARE: f32 = 0.05;
pub const SPREAD_FLOOR: f32 = 0.25;
/// a radio keeps its Spotify evidence for at most this many songs that [`SPREAD_MIN`] or more kept radios name, top
/// first: the popular core Spotify adds to most radios.
pub const SPOTIFY_CORE_MAX: usize = 5;

/// Where a candidate comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    Similar,
    Artist,
    Together,
    Spotify,
    Picked,
    Neighbor,
    Playlist,
    Tags,
}

impl Source {
    pub fn weight(self) -> f32 {
        match self {
            Source::Similar => 0.9,
            Source::Artist => 0.85,
            Source::Together => 0.85,
            Source::Spotify => 0.9,
            Source::Picked => 0.6,
            Source::Neighbor => 0.6,
            Source::Playlist => 0.6,
            Source::Tags => 0.1,
        }
    }

    /// Fallback tiers come after everything else.
    fn fallback(self) -> bool {
        self == Source::Tags
    }
}

const TAG_RELATED: f32 = 0.02;

/// what the outside services said around the anchors.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Neighbors {
    /// per anchor artist id, the library artists Spotify names as similar, closest first.
    pub related: HashMap<String, Vec<String>>,
    /// library song id → its place among its artist's Deezer top tracks (0 = most popular).
    pub popular: HashMap<String, usize>,
}

/// One list of candidates with its source, weight and each song's evidence from 0 to 1.
#[derive(Clone, Debug)]
pub struct List {
    pub source: Source,
    pub weight: f32,
    pub songs: Vec<(Song, f32)>,
}

/// The evidence of the song at `rank`: 1, halving every [`RANK_HALF`] places.
pub fn rank_weight(rank: usize) -> f32 {
    1.0 / (1.0 + rank as f32 / RANK_HALF)
}

/// What a plan is built from.
pub struct Inputs<'a> {
    /// The anchor songs, newest first.
    pub anchors: &'a [Song],
    /// the server's similar songs for each anchor, when asked.
    pub similar: &'a [Vec<Song>],
    /// the outside services' answers, when the listener has them turned on.
    pub neighbors: Option<&'a Neighbors>,
    /// Spotify's song radio for the lead.
    pub spotify: &'a [Song],
    /// Spotify's song radio for the anchor before the lead, used only when too few songs qualify without it.
    pub previous: &'a [Song],
    /// the outside services were on, so neighbors are Spotify's and never the server's.
    pub outside: bool,
    /// breaks ties between songs worth the same, so another ask may order them another way.
    pub turn: u64,
    /// what Autoplay suggested before, by [`song_version`], 0 the longest ago. `None` for lists that don't look at it.
    pub earlier: Option<&'a HashMap<String, usize>>,
}

/// A song of the plan with why it's there.
#[derive(Clone, Debug)]
pub struct Pick {
    pub song: Song,
    pub related: f32,
    pub score: f32,
    pub tier: Source,
    pub step: Step,
    pub ago: Option<usize>,
}

/// An artist's library songs, most popular first by Deezer rank, then server plays.
/// songs on other artists' albums count only when it's the main artist.
pub(crate) fn artist_songs(db: &Library, artist_id: &str, popular: &HashMap<String, usize>) -> Vec<Song> {
    let on_own: HashSet<u32> = db.artist_album_rowids(artist_id).unwrap_or_default().into_iter().collect();
    let mut rows: Vec<u32> = on_own.iter().copied().collect();
    rows.extend(db.main_artist_song_rowids(artist_id).unwrap_or_default().into_iter().filter(|r| !on_own.contains(r)));
    let mut songs: Vec<Song> = db
        .songs_by_rowid(&rows)
        .unwrap_or_default()
        .into_iter()
        .filter(|(row, s)| artist_key(s) == artist_id || on_own.contains(row) && s.artists.iter().any(|a| a.id == artist_id))
        .map(|(_, s)| s)
        .collect();
    songs.sort_by(|a, b| {
        let place = |s: &Song| popular.get(&s.id).copied().unwrap_or(usize::MAX);
        place(a).cmp(&place(b)).then(b.play_count.unwrap_or(0).cmp(&a.play_count.unwrap_or(0))).then(a.id.cmp(&b.id))
    });
    let mut seen = HashSet::new();
    songs.retain(|s| seen.insert(song_version(s)));
    songs
}

/// The anchors' artists, each once, in anchor order.
fn anchor_artists(anchors: &[Song]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in anchors {
        let k = artist_key(a);
        if !k.is_empty() && !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// the anchors' neighbor artists, best first: Spotify's similar artists when the outside services are on, else the
/// server's similar artists. only artists with songs in the library count toward [`NEIGHBORS`].
pub fn neighbors(db: Option<&Library>, anchors: &[Song], found: Option<&Neighbors>, outside: bool) -> Vec<(String, f32)> {
    let own = anchor_artists(anchors);
    let named: Vec<String> = if outside {
        found.map(|f| own.iter().flat_map(|a| f.related.get(a).cloned().unwrap_or_default()).collect()).unwrap_or_default()
    } else {
        db.map(|db| db.similar_stored(&own).unwrap_or_default()).map(|m| own.iter().flat_map(|a| m.get(a).cloned().unwrap_or_default()).collect()).unwrap_or_default()
    };
    let mut out: Vec<(String, f32)> = Vec::new();
    for a in named {
        if out.len() >= NEIGHBORS || own.contains(&a) || out.iter().any(|(o, _)| *o == a) {
            continue;
        }
        if db.is_some_and(|db| artist_songs(db, &a, &HashMap::new()).is_empty()) {
            continue;
        }
        out.push((a, Source::Neighbor.weight()));
    }
    out
}

/// the year a song first came out: its album's original release year, else its own year.
fn release_year(db: &Library, song: &Song) -> Option<i32> {
    let original = song.album_id.as_deref().and_then(|album| {
        db.read(|c| Ok(c.query_row("SELECT json_extract(data, '$.originalReleaseDate.year') FROM album WHERE id = ?1", [album], |r| r.get::<_, Option<i32>>(0)).ok().flatten())).ok().flatten()
    });
    original.or(song.year).filter(|y| *y > 0)
}

/// a neighbor's songs, popular first, those from within [`NEIGHBOR_YEARS`] of `year` first when there are any.
fn of_the_era(db: &Library, songs: Vec<Song>, year: Option<i32>) -> Vec<Song> {
    let Some(year) = year else { return songs };
    let (near, far): (Vec<Song>, Vec<Song>) = songs.into_iter().partition(|s| release_year(db, s).is_some_and(|y| (y - year).abs() <= NEIGHBOR_YEARS));
    if near.is_empty() { far } else { near.into_iter().chain(far).collect() }
}

/// Lists from the listener's playlists that hold an anchor, nearest songs first. Each counts by
/// how many of its songs near the anchor are by `hood` artists, so a mood playlist counts fully
/// and a catch-all barely. Only `hood` artists' songs are taken.
fn playlist_lists(db: &Library, anchors: &[Song], hood: &HashSet<String>) -> Vec<List> {
    let own: HashSet<String> = db.playlist_targets().unwrap_or_default().into_iter().map(|p| p.id).collect();
    let mut out = Vec::new();
    let mut done: HashSet<String> = HashSet::new();
    for anchor in anchors {
        let held: Vec<(String, i64)> = db
            .read(|c| {
                let mut st = c.prepare_cached("SELECT playlist_id, position FROM playlist_song WHERE song_id = ?1")?;
                let rows = st.query_map([&anchor.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .unwrap_or_default();
        for (id, pos) in held {
            if !own.contains(&id) || !done.insert(id.clone()) {
                continue;
            }
            let Some(p) = db.playlist(&id).ok().flatten() else { continue };
            let mut songs: Vec<(Song, f32)> = p.entry.into_iter().enumerate().map(|(i, s)| (s, 1.0 / (1.0 + (i as i64 - pos).unsigned_abs() as f32 / 10.0))).collect();
            songs.sort_by(|a, b| b.1.total_cmp(&a.1));
            let near: Vec<&Song> = songs.iter().filter(|(s, _)| s.id != anchor.id).take(PLAYLIST_NEAR).map(|(s, _)| s).collect();
            let coherent = if near.is_empty() { 0.0 } else { near.iter().filter(|s| hood.contains(&artist_key(s))).count() as f32 / near.len() as f32 };
            // A playlist confirms within the neighborhood. It doesn't bring in favorites from elsewhere.
            songs.retain(|(s, _)| hood.contains(&artist_key(s)));
            out.push(List { source: Source::Playlist, weight: Source::Playlist.weight() * coherent, songs });
        }
    }
    out
}

/// every list for the inputs, without the neighbors' songs.
pub fn lists(db: Option<&Library>, inp: &Inputs) -> Vec<List> {
    around(db, inp).lists
}

/// what the sources around the anchors name.
#[derive(Default)]
struct Around {
    lists: Vec<List>,
    /// the artists the radios' songs are judged by.
    hood: HashSet<String>,
    /// the popular songs a list names past [`SPOTIFY_CORE_MAX`].
    overplayed: Option<List>,
}

fn around(db: Option<&Library>, inp: &Inputs) -> Around {
    let mut out: Vec<List> = inp.similar.iter().map(|answer| List { source: Source::Similar, weight: Source::Similar.weight(), songs: answer.iter().enumerate().map(|(i, s)| (s.clone(), rank_weight(i))).collect() }).collect();
    let empty = HashMap::new();
    let popular = inp.neighbors.map(|n| &n.popular).unwrap_or(&empty);
    let Some(db) = db else { return Around { lists: out, ..Default::default() } };
    for artist in anchor_artists(inp.anchors) {
        let songs = artist_songs(db, &artist, popular).into_iter().take(ARTIST_SONGS).enumerate().map(|(i, s)| (s, rank_weight(i))).collect();
        out.push(List { source: Source::Artist, weight: Source::Artist.weight(), songs });
    }
    let near = neighbors(Some(db), inp.anchors, inp.neighbors, inp.outside);
    let mut hood: HashSet<String> = anchor_artists(inp.anchors).into_iter().collect();
    hood.extend(near.iter().map(|(a, _)| a.clone()));
    hood.extend(out.iter().filter(|l| l.source == Source::Similar).flat_map(|l| l.songs.iter().map(|(s, _)| artist_key(s))));
    let mut overplayed = None;
    if let Some((list, rest)) = spotify_list(db, inp, inp.spotify, &hood, Source::Spotify.weight()) {
        hood.extend(list.songs.iter().map(|(s, _)| artist_key(s)));
        out.push(list);
        overplayed = Some(rest).filter(|l| !l.songs.is_empty());
    }
    out.extend(playlist_lists(db, inp.anchors, &hood));
    // played together reorders within the neighborhood: alone it brings favorites of any genre
    for anchor in inp.anchors {
        let songs: Vec<Song> = super::together::around(db, anchor).into_iter().filter(|s| hood.contains(&artist_key(s))).collect();
        if !songs.is_empty() {
            out.push(List { source: Source::Together, weight: Source::Together.weight(), songs: songs.into_iter().enumerate().map(|(i, s)| (s, rank_weight(i))).collect() });
        }
    }
    if let Some(lead) = inp.anchors.first() {
        let own = anchor_artists(inp.anchors);
        let mut songs: Vec<(Song, f32)> = Vec::new();
        for artist in db.seed_artists().unwrap_or_default().iter().filter(|a| !own.contains(a)) {
            let near = artist_songs(db, artist, popular).into_iter().filter(|s| hood.contains(&artist_key(s)) || coherent(lead, s));
            songs.extend(near.take(NEIGHBOR_SONGS).enumerate().map(|(i, s)| (s, rank_weight(i))));
        }
        if !songs.is_empty() {
            out.push(List { source: Source::Picked, weight: Source::Picked.weight(), songs });
        }
    }
    Around { lists: out, hood, overplayed }
}

/// what Spotify names after a song as a list: songs close to the lead, at most [`SPOTIFY_CORE_MAX`] of the popular core,
/// and a hit pushed into many unrelated radios counting less even in the lead's genre and era. second, the rest of the
/// core. songs suggested before don't count toward it.
fn spotify_list(db: &Library, inp: &Inputs, radio: &[Song], hood: &HashSet<String>, weight: f32) -> Option<(List, List)> {
    let lead = inp.anchors.first()?;
    let songs: Vec<Song> = radio.iter().filter(|s| close(lead, s, hood)).cloned().collect();
    if songs.is_empty() {
        return None;
    }
    let spread = super::spotify_src::Spread::of(db);
    let fit = |s: &Song| fits(lead, s, hood);
    let own: HashSet<String> = inp.anchors.iter().map(song_version).collect();
    let everywhere = Everywhere::new(&spread, &own, &fit);
    let before = |s: &Song| inp.earlier.is_some_and(|e| e.contains_key(&song_version(s)));
    let mut core = 0;
    let (mut named, mut rest) = (Vec::new(), Vec::new());
    for (i, s) in songs.into_iter().enumerate() {
        let kept = if hood.contains(&artist_key(&s)) { 1.0 } else { everywhere.factor(&s) };
        let evidence = rank_weight(i) * kept;
        if spread.named_by(&s.id).len() as f32 >= SPREAD_MIN && !before(&s) {
            core += 1;
            if core > SPOTIFY_CORE_MAX {
                rest.push((s, evidence));
                continue;
            }
        }
        named.push((s, evidence));
    }
    let list = |songs| List { source: Source::Spotify, weight, songs };
    Some((list(named), list(rest)))
}

/// `per_neighbor` songs of each neighbor artist that `skip` doesn't leave out, popular first, of the lead's era when it
/// has songs from then.
fn neighbor_lists(db: &Library, inp: &Inputs, per_neighbor: usize, skip: &dyn Fn(&Song, &str) -> bool) -> Vec<List> {
    let empty = HashMap::new();
    let popular = inp.neighbors.map(|n| &n.popular).unwrap_or(&empty);
    let year = inp.anchors.first().and_then(|lead| release_year(db, lead));
    neighbors(Some(db), inp.anchors, inp.neighbors, inp.outside)
        .into_iter()
        .map(|(artist, w)| {
            let free: Vec<Song> = artist_songs(db, &artist, popular).into_iter().filter(|s| !skip(s, &song_version(s))).collect();
            let songs = of_the_era(db, free, year).into_iter().take(per_neighbor).enumerate().map(|(i, s)| (s, 1.0 / (1.0 + i as f32 / 2.0))).collect();
            List { source: Source::Neighbor, weight: w, songs }
        })
        .collect()
}

fn close(anchor: &Song, song: &Song, hood: &HashSet<String>) -> bool {
    let years = matches!((anchor.year, song.year), (Some(a), Some(b)) if a > 0 && b > 0 && (a - b).abs() <= CLOSE_YEARS);
    hood.contains(&artist_key(song)) || genre_match(super::genre_of(anchor), super::genre_of(song)) > 0.0 || years
}

pub(crate) fn close_to_artist(db: &Library, artist_id: &str, hood: &HashSet<String>, named: &[Song]) -> impl Fn(&Song) -> bool {
    near_artist(db, artist_id, hood, named, close)
}

fn fits(anchor: &Song, song: &Song, hood: &HashSet<String>) -> bool {
    let (a, b) = (super::genre_of(anchor), super::genre_of(song));
    let years = matches!((anchor.year, song.year), (Some(x), Some(y)) if x > 0 && y > 0 && (x - y).abs() <= TAG_YEARS);
    hood.contains(&artist_key(song)) || (!a.is_empty() && !b.is_empty() && genre_match(a, b) >= 1.0) || years
}

pub(crate) fn fits_artist(db: &Library, artist_id: &str, hood: &HashSet<String>, named: &[Song]) -> impl Fn(&Song) -> bool {
    near_artist(db, artist_id, hood, named, fits)
}

fn near_artist(db: &Library, artist_id: &str, hood: &HashSet<String>, named: &[Song], test: fn(&Song, &Song, &HashSet<String>) -> bool) -> impl Fn(&Song) -> bool {
    let mut own: Vec<Song> = artist_songs(db, artist_id, &HashMap::new()).into_iter().take(ARTIST_SONGS).collect();
    if own.is_empty() {
        own = named.iter().filter(|s| artist_key(s) == artist_id).take(ARTIST_SONGS).cloned().collect();
    }
    let hood = hood.clone();
    move |song| hood.contains(&artist_key(song)) || own.iter().any(|a| test(a, song, &hood))
}

pub(crate) struct Everywhere<'a> {
    spread: &'a super::spotify_src::Spread,
    unrelated: HashMap<&'a str, &'a str>,
    total: usize,
}

impl<'a> Everywhere<'a> {
    pub(crate) fn new(spread: &'a super::spotify_src::Spread, own: &HashSet<String>, fits: &dyn Fn(&Song) -> bool) -> Self {
        let unrelated: HashMap<&str, &str> = spread.seeds().filter(|(_, s, v)| !own.contains(*v) && !fits(s)).map(|(id, _, v)| (id, v)).collect();
        let total = unrelated.values().collect::<HashSet<_>>().len();
        Self { spread, unrelated, total }
    }

    pub(crate) fn factor(&self, song: &Song) -> f32 {
        let seeds: HashSet<&str> = self.spread.named_by(&song.id).iter().filter_map(|id| self.unrelated.get(id.as_str()).copied()).collect();
        if seeds.is_empty() || self.total == 0 {
            return 1.0;
        }
        let n = seeds.len() as f32;
        let past = (n / SPREAD_MIN).min(n / (self.total as f32 * SPREAD_SHARE));
        if past <= 1.0 { 1.0 } else { (1.0 / past).max(SPREAD_FLOOR) }
    }
}

pub fn coherent(anchor: &Song, song: &Song) -> bool {
    let (a, b) = (super::genre_of(anchor), super::genre_of(song));
    if !a.is_empty() && !b.is_empty() {
        return genre_match(a, b) >= 1.0;
    }
    matches!((anchor.year, song.year), (Some(x), Some(y)) if x > 0 && y > 0 && (x - y).abs() <= TAG_YEARS)
}

/// The tag tier: songs from the anchor's era by plays, same genre first. Era leads because genre
/// tags are unreliable.
fn tag_list(db: &Library, anchor: &Song) -> Option<List> {
    let year = anchor.year.filter(|y| *y > 0)?;
    let genre = super::genre_of(anchor);
    if genre.is_empty() {
        return None;
    }
    let rows: Vec<(String, String)> = db
        .read(|c| {
            let mut st = c.prepare_cached("SELECT id, coalesce(json_extract(data, '$.genre'), json_extract(data, '$.genres[0].name'), '') FROM song WHERE year BETWEEN ?1 AND ?2 ORDER BY play_count DESC, id LIMIT ?3")?;
            let rows = st.query_map(rusqlite::params![year - TAG_YEARS, year + TAG_YEARS, TAG_SCAN], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .unwrap_or_default();
    let songs: Vec<Song> = rows.into_iter().filter(|(_, g)| genre_match(genre, g) >= 1.0).take(TAG_SONGS).filter_map(|(id, _)| db.song(&id).ok().flatten()).collect();
    (!songs.is_empty()).then(|| List { source: Source::Tags, weight: 1.0, songs: songs.into_iter().map(|s| (s, TAG_RELATED)).collect() })
}

/// The genre multiplier against the anchor, only when both have a genre.
pub fn genre_factor(anchor: &Song, song: &Song) -> f32 {
    let (a, b) = (super::genre_of(anchor), super::genre_of(song));
    if a.is_empty() || b.is_empty() { 1.0 } else { GENRE_FLOOR + (1.0 - GENRE_FLOOR) * genre_match(a, b) }
}

/// The era multiplier against the anchor, only when both have a year. Bottoms out at
/// [`ERA_FLOOR`] once [`ERA_SPAN`] years apart.
pub fn era_factor(anchor: &Song, song: &Song) -> f32 {
    match (anchor.year.filter(|y| *y > 0), song.year.filter(|y| *y > 0)) {
        (Some(a), Some(b)) => 1.0 - (1.0 - ERA_FLOOR) * ((a - b).abs() as f32 / ERA_SPAN).min(1.0),
        _ => 1.0,
    }
}

/// Plays and a star, only used to order songs within a band.
fn appeal(song: &Song) -> f32 {
    ((1.0 + song.play_count.unwrap_or(0).max(0) as f32).ln()).min(1.5) + if song.starred.is_some() { 1.0 } else { 0.0 }
}

/// A stable hash for ties.
fn tie(anchor: &str, turn: u64, id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in anchor.bytes().chain(turn.to_le_bytes()).chain(id.bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Merges the lists into scored candidates, best first. `skip(song, version)` leaves songs out.
pub fn score(lists: &[List], inp: &Inputs, skip: &dyn Fn(&Song, &str) -> bool) -> Vec<Pick> {
    struct Cand {
        song: Song,
        /// Per list naming it: (source, w·e).
        parts: Vec<(usize, Source, f32)>,
    }
    let anchor_ids: HashSet<&str> = inp.anchors.iter().map(|a| a.id.as_str()).collect();
    let anchor_versions: HashSet<String> = inp.anchors.iter().map(song_version).collect();
    let mut cands: Vec<Cand> = Vec::new();
    let mut by_version: HashMap<String, usize> = HashMap::new();
    for (li, list) in lists.iter().enumerate() {
        for (song, e) in &list.songs {
            let version = song_version(song);
            if anchor_ids.contains(song.id.as_str()) || anchor_versions.contains(&version) || skip(song, &version) {
                continue;
            }
            let part = (li, list.source, (list.weight * e).clamp(0.0, 1.0));
            match by_version.get(&version) {
                Some(&i) => {
                    if !cands[i].parts.iter().any(|p| p.0 == li) {
                        cands[i].parts.push(part);
                    }
                }
                None => {
                    by_version.insert(version, cands.len());
                    cands.push(Cand { song: song.clone(), parts: vec![part] });
                }
            }
        }
    }
    let anchor = inp.anchors.first();
    let lead = anchor.map(|a| a.id.as_str()).unwrap_or("");
    let mut out: Vec<(Pick, i32, f32, u64)> = cands
        .into_iter()
        .map(|c| {
            let related = 1.0 - c.parts.iter().map(|p| 1.0 - p.2).product::<f32>();
            let tier = c.parts.iter().max_by(|a, b| a.2.total_cmp(&b.2)).map(|p| p.1).unwrap_or(Source::Tags);
            let mut score = related;
            if let Some(a) = anchor {
                score *= genre_factor(a, &c.song) * era_factor(a, &c.song);
            }
            let band = (score.max(1e-6).ln() / BAND.ln()).floor() as i32;
            let (a, t) = (appeal(&c.song), tie(lead, inp.turn, &c.song.id));
            (Pick { song: c.song, related, score, tier, step: if tier.fallback() { Step::Tags } else { Step::Fits }, ago: None }, band, a, t)
        })
        .collect();
    out.sort_by(|x, y| y.1.cmp(&x.1).then(y.2.total_cmp(&x.2)).then(x.3.cmp(&y.3)));
    out.into_iter().map(|x| x.0).collect()
}

/// all candidates, best first. while there are [`too_few`]: the previous anchor's songs, then the neighbor artists', more
/// of each, then the tag tier. a short list stays short rather than reach further. with `Inputs::earlier`, first what
/// fits and wasn't suggested yet, then the popular songs held back, then what fits and was suggested before, and only
/// then anything that fits less.
pub fn candidates(db: Option<&Library>, inp: &Inputs, skip: &dyn Fn(&Song, &str) -> bool) -> Vec<Pick> {
    let Around { lists: mut all, hood, overplayed } = around(db, inp);
    let versions = |lists: &[List]| -> HashSet<String> { lists.iter().flat_map(|l| &l.songs).map(|(s, _)| song_version(s)).collect() };
    let fits = versions(&all);
    let mut held = HashSet::new();
    let before = |v: &str| inp.earlier.and_then(|e| e.get(v)).copied();
    let taken = |all: &[List], fits: &HashSet<String>, held: &HashSet<String>, upto: Step| -> Vec<Pick> {
        let mut picks = score(all, inp, skip);
        if inp.earlier.is_none() {
            return picks;
        }
        for p in &mut picks {
            let version = song_version(&p.song);
            p.ago = before(&version);
            p.step = match (p.step, p.ago.is_some()) {
                (Step::Tags, _) => Step::Tags,
                (_, true) if fits.contains(&version) || held.contains(&version) => Step::Earlier,
                (_, false) if fits.contains(&version) => Step::Fits,
                (_, false) if held.contains(&version) => Step::Overplayed,
                (_, true) => Step::ReachEarlier,
                (_, false) => Step::Reach,
            };
        }
        picks.retain(|p| p.step <= upto);
        picks
    };
    let mut picks = taken(&all, &fits, &held, Step::Fits);
    let Some(db) = db else { return if inp.earlier.is_some() && too_few(inp, &picks) { taken(&all, &fits, &held, Step::Earlier) } else { picks } };
    if inp.earlier.is_some() && too_few(inp, &picks) {
        if let Some(list) = overplayed {
            held = versions(std::slice::from_ref(&list)).difference(&fits).cloned().collect();
            all.push(list);
            picks = taken(&all, &fits, &held, Step::Overplayed);
        }
        if too_few(inp, &picks) {
            picks = taken(&all, &fits, &held, Step::Earlier);
        }
    }
    if too_few(inp, &picks)
        && let Some((list, _)) = spotify_list(db, inp, inp.previous, &hood, PREVIOUS_WEIGHT)
    {
        all.push(list);
        picks = taken(&all, &fits, &held, Step::ReachEarlier);
    }
    // a neighbor's next songs before the ones suggested already.
    let new_only = |s: &Song, v: &str| skip(s, v) || before(v).is_some();
    for (per_neighbor, skip) in [(NEIGHBOR_SONGS, &new_only as &dyn Fn(&Song, &str) -> bool), (NEIGHBOR_SONGS_SHORT, &new_only), (NEIGHBOR_SONGS_SHORT, skip)] {
        if !too_few(inp, &picks) {
            return picks;
        }
        all.retain(|l| l.source != Source::Neighbor);
        all.extend(neighbor_lists(db, inp, per_neighbor, skip));
        picks = taken(&all, &fits, &held, Step::ReachEarlier);
    }
    if too_few(inp, &picks)
        && let Some(tags) = inp.anchors.first().and_then(|a| tag_list(db, a))
    {
        all.push(tags);
        picks = taken(&all, &fits, &held, Step::Tags);
    }
    picks
}

/// whether the picks can't fill a list: fewer than [`QUALIFY_MIN`] by other artists than the anchors', or for Autoplay
/// fewer than it shows.
fn too_few(inp: &Inputs, picks: &[Pick]) -> bool {
    others(inp, picks) < QUALIFY_MIN || inp.earlier.is_some() && picks.len() < crate::autoplay::SHOWN
}

/// the picks by other artists than the anchors': the seed artist's own songs can fill only a few of the first places.
fn others(inp: &Inputs, picks: &[Pick]) -> usize {
    let own = anchor_artists(inp.anchors);
    picks.iter().filter(|p| !own.contains(&artist_key(&p.song))).count()
}

/// whether what fits the anchors, as far as `skip` lets it through, is too little for a list, so more is worth asking for.
pub fn short_of_fitting(db: &Library, inp: &Inputs, skip: &dyn Fn(&Song, &str) -> bool) -> bool {
    too_few(inp, &score(&lists(Some(db), inp), inp, skip))
}

/// Own-playlist songs and played artists, for the play order.
#[derive(Default)]
pub struct Familiar {
    listed: HashSet<String>,
    played_artists: HashSet<String>,
}

impl Familiar {
    pub fn of(db: Option<&Library>) -> Self {
        let Some(db) = db else { return Self::default() };
        let own: Vec<String> = db.playlist_targets().unwrap_or_default().into_iter().map(|p| p.id).collect();
        db.read(|c| {
            let mut listed = HashSet::new();
            let mut st = c.prepare_cached("SELECT song_id FROM playlist_song WHERE playlist_id = ?1")?;
            for id in &own {
                for row in st.query_map([id], |r| r.get::<_, String>(0))? {
                    listed.insert(row?);
                }
            }
            let mut st = c.prepare_cached("SELECT DISTINCT coalesce(nullif(json_extract(data, '$.artists[0].id'), ''), artist_id, '') FROM song WHERE play_count > 0")?;
            let played_artists = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?;
            Ok(Self { listed, played_artists })
        })
        .unwrap_or_default()
    }

    pub(crate) fn knows(&self, song: &Song) -> bool {
        song.play_count.unwrap_or(0) > 0 || song.starred.is_some() || self.listed.contains(&song.id)
    }
}

pub fn sequence(picks: &[Pick], history: &[Item], familiar: &Familiar) -> Vec<usize> {
    let entries: Vec<Entry> = picks
        .iter()
        .map(|p| {
            let known = familiar.knows(&p.song);
            let artist = artist_key(&p.song);
            Entry { item: Item::of(&p.song), score: p.score, related: p.related, known, new_artist: !known && !artist.is_empty() && !familiar.played_artists.contains(&artist), step: p.step, ago: p.ago }
        })
        .collect();
    soft_order(&entries, history)
}

/// The plan: the candidates in play order.
/// songs on the listener's "don't recommend" list never take part.
pub fn build(db: Option<&Library>, inp: &Inputs, skip: &dyn Fn(&Song, &str) -> bool, history: &[Item]) -> Vec<Pick> {
    let no = db.map(|db| db.not_recommended_filter()).unwrap_or_default();
    let picks = candidates(db, inp, &|s, v| no.blocks(s) || skip(s, v));
    sequence(&picks, history, &Familiar::of(db)).into_iter().map(|i| picks[i].clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ArtistRef;
    use crate::engine::sequence::{ARTIST_CEILING, SPREAD_WINDOW};

    fn song(id: &str, artist: &str, genre: &str, year: i32) -> Song {
        Song {
            id: id.into(),
            title: id.into(),
            artist: Some(artist.into()),
            artists: vec![ArtistRef { id: format!("ar-{artist}"), name: artist.into() }],
            album_id: Some(format!("al-{id}")),
            genre: (!genre.is_empty()).then(|| genre.into()),
            year: (year > 0).then_some(year),
            ..Default::default()
        }
    }

    fn inputs<'a>(anchors: &'a [Song], similar: &'a [Vec<Song>], found: Option<&'a Neighbors>) -> Inputs<'a> {
        Inputs { anchors, similar, neighbors: found, spotify: &[], previous: &[], outside: found.is_some(), turn: 1, earlier: None }
    }

    #[test]
    fn noisy_or_rewards_agreement_and_tags_never_qualify() {
        let anchor = [song("a", "A", "Soul", 2020)];
        let similar = [vec![song("x", "X", "Soul", 2020), song("both", "B", "Soul", 2020)], vec![song("both", "B", "Soul", 2020)]];
        let picks = candidates(None, &inputs(&anchor, &similar, None), &|_, _| false);
        let ids: Vec<&str> = picks.iter().map(|p| p.song.id.as_str()).collect();
        assert_eq!(ids, ["both", "x"], "named by two sources beats one");
        assert!(picks[0].related > 0.9 && picks[1].related < 0.91);
        // Only the anchor and no library: no candidates.
        assert!(candidates(None, &inputs(&anchor, &[vec![]], None), &|_, _| false).is_empty());
    }

    #[test]
    fn genre_is_mild_and_only_counts_when_both_have_one() {
        let a = song("a", "A", "Soul", 2000);
        assert_eq!(genre_factor(&a, &song("b", "B", "", 2000)), 1.0);
        assert_eq!(genre_factor(&a, &song("b", "B", "Metal", 2000)), GENRE_FLOOR);
        assert_eq!(genre_factor(&song("a", "A", "", 2000), &song("b", "B", "Metal", 2000)), 1.0);
        assert!(era_factor(&a, &song("b", "B", "", 1960)) >= ERA_FLOOR);
        // Strong evidence with a mismatched genre still beats weak evidence with a match.
        let similar = [vec![song("strong", "S", "Metal", 2000)], (0..40).map(|i| song(&format!("f{i}"), "F", "", 0)).chain([song("weak", "W", "Soul", 2000)]).collect()];
        let anchors = [a.clone(), song("a2", "A", "Soul", 2000)];
        let picks = candidates(None, &inputs(&anchors, &similar, None), &|_, _| false);
        let pos = |id: &str| picks.iter().position(|p| p.song.id == id).unwrap();
        assert!(pos("strong") < pos("weak"));
    }

    #[test]
    fn the_plan_is_deterministic_and_bands_order_by_plays() {
        let anchor = [song("a", "A", "", 0)];
        let mut answer: Vec<Song> = (0..30).map(|i| song(&format!("s{i}"), &format!("Art{i}"), "", 0)).collect();
        answer[1].play_count = Some(50);
        let similar = [answer];
        let one = build(None, &inputs(&anchor, &similar, None), &|_, _| false, &[]);
        let two = build(None, &inputs(&anchor, &similar, None), &|_, _| false, &[]);
        let ids = |p: &[Pick]| p.iter().map(|p| p.song.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&one), ids(&two));
        assert_eq!(one[0].song.id, "s1", "a played song within the top band goes first");
        // songs worth the same: another ask orders them another way
        let alike: Vec<Vec<Song>> = (0..20).map(|i| vec![song(&format!("e{i}"), &format!("Act{i}"), "", 0)]).collect();
        let turn = |turn: u64| ids(&build(None, &Inputs { turn, ..inputs(&anchor, &alike, None) }, &|_, _| false, &[]));
        assert_eq!(turn(1), turn(1));
        assert_ne!(turn(1), turn(2));
    }

    fn spread_pick(id: String, artist: &str, tier: Source, score: f32) -> Pick {
        Pick { song: song(&id, artist, "", 0), related: score, score, tier, step: Step::Fits, ago: None }
    }

    fn artists_in_order<'a>(picks: &'a [Pick], order: &[usize]) -> Vec<&'a str> {
        order.iter().map(|&i| picks[i].song.artist.as_deref().unwrap_or("")).collect()
    }

    #[test]
    fn the_artist_just_played_keeps_to_the_same_ceiling_even_with_few_other_candidates() {
        let mut picks: Vec<Pick> = (0..30).map(|i| spread_pick(format!("own{i}"), "Seed", Source::Artist, 0.8)).collect();
        picks.extend((0..SPREAD_WINDOW - ARTIST_CEILING).map(|i| spread_pick(format!("n{i}"), &format!("N{i}"), Source::Neighbor, 0.2)));
        let order = sequence(&picks, &[], &Familiar::default());
        assert_eq!(order.len(), picks.len());
        let shown = artists_in_order(&picks, &order[..SPREAD_WINDOW]);
        assert_eq!(shown[0], "Seed", "its best song leads");
        assert!(shown.iter().filter(|a| **a == "Seed").count() <= ARTIST_CEILING, "{shown:?}");
        assert!(shown.windows(2).all(|w| w[0] != w[1]), "{shown:?}");
        // with no other song left, the ceiling gives way rather than end the list
        assert!(artists_in_order(&picks, &order[SPREAD_WINDOW..]).iter().all(|a| *a == "Seed"));
    }

    #[test]
    fn a_small_pool_never_shortens_the_list() {
        // three artists only: any number of songs each, still never back to back
        let picks: Vec<Pick> = (0..3).flat_map(|i| (0..10).map(move |k| spread_pick(format!("b{i}-{k}"), &format!("B{i}"), Source::Similar, 0.9)).collect::<Vec<_>>()).collect();
        let order = sequence(&picks, &[], &Familiar::default());
        assert_eq!(order.len(), picks.len());
        let shown = artists_in_order(&picks, &order[..SPREAD_WINDOW]);
        assert!(shown.windows(2).all(|w| w[0] != w[1]), "{shown:?}");
        // one artist and a few others: back to back only once nothing else is left
        let mut picks: Vec<Pick> = (0..20).map(|k| spread_pick(format!("c{k}"), "C", Source::Similar, 0.9)).collect();
        picks.extend((0..3).map(|i| spread_pick(format!("d{i}"), &format!("D{i}"), Source::Similar, 0.5)));
        let order = sequence(&picks, &[], &Familiar::default());
        assert_eq!(order.len(), picks.len());
        let artists = artists_in_order(&picks, &order);
        let last_other = artists.iter().rposition(|a| *a != "C").unwrap();
        let first_pair = artists.windows(2).position(|w| w[0] == w[1]).unwrap();
        assert!(first_pair > last_other, "{artists:?}");
    }

    fn library_with(songs: &[Song]) -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&crate::library::LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[crate::client::MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cursor = lib.begin_sync("1", None, false).unwrap();
        lib.apply_songs("1", &cursor, songs.len() as u32, songs).unwrap();
        (dir, lib)
    }

    /// a library whose songs each have their artist and an album by it, as artist pages need.
    fn library_with_albums(songs: &[Song]) -> (tempfile::TempDir, Library) {
        let (dir, db) = library_with(songs);
        let cursor = db.begin_sync("1", None, false).unwrap();
        let mut artists: Vec<crate::client::Artist> = Vec::new();
        for a in songs.iter().flat_map(|s| &s.artists) {
            if !artists.iter().any(|x| x.id == a.id) {
                artists.push(crate::client::Artist { id: a.id.clone(), name: a.name.clone(), ..Default::default() });
            }
        }
        db.apply_artists("1", &cursor, artists.len() as u32, &artists).unwrap();
        let albums: Vec<crate::client::Album> = songs.iter().map(|s| crate::client::Album { id: format!("al-{}", s.id), name: s.id.clone(), artist_id: s.artist_id.clone(), ..Default::default() }).collect();
        db.apply_albums("1", &cursor, albums.len() as u32, &albums).unwrap();
        db.apply_songs("1", &cursor, songs.len() as u32, songs).unwrap();
        (dir, db)
    }

    fn played(mut s: Song, plays: i64) -> Song {
        s.play_count = Some(plays);
        s.artist_id = s.artists.first().map(|a| a.id.clone());
        s
    }

    #[test]
    fn a_thin_list_is_padded_only_with_the_anchors_genre_and_era() {
        let anchor = played(song("a", "Anchor", "J-Pop", 2023), 0);
        let mut songs = vec![anchor.clone()];
        songs.extend((0..5).map(|i| played(song(&format!("same{i}"), &format!("S{i}"), "J-Pop", 2022), 10)));
        songs.extend((0..20).map(|i| played(song(&format!("pop{i}"), &format!("P{i}"), "Pop", 2023), 500)));
        songs.extend((0..5).map(|i| played(song(&format!("old{i}"), &format!("O{i}"), "J-Pop", 1990), 500)));
        songs.extend((0..5).map(|i| played(song(&format!("bare{i}"), &format!("B{i}"), "", 2023), 500)));
        let (_d, db) = library_with(&songs);
        let anchors = [anchor.clone()];
        let picks = candidates(Some(&db), &inputs(&anchors, &[vec![]], None), &|_, _| false);
        let ids: Vec<&str> = picks.iter().map(|p| p.song.id.as_str()).collect();
        assert_eq!(ids.len(), 5, "only the anchor's genre and era: {ids:?}");
        assert!(ids.iter().all(|id| id.starts_with("same")), "{ids:?}");
        // an anchor without a genre gets no tag tier at all: a shorter list beats filler
        let bare = [played(song("x", "X", "", 2023), 0)];
        assert!(candidates(Some(&db), &inputs(&bare, &[vec![]], None), &|_, _| false).is_empty());
        assert!(coherent(&anchor, &song("y", "Y", "j-pop", 1950)) && !coherent(&anchor, &song("y", "Y", "Pop", 2023)));
        assert!(coherent(&anchor, &song("y", "Y", "", 2020)) && !coherent(&anchor, &song("y", "Y", "", 2010)));
    }

    #[test]
    fn played_together_counts_only_for_artists_near_the_anchor() {
        use crate::client::native::ScrobbleEntry;
        let anchor = played(song("a", "Anchor", "Soul", 2020), 3);
        let near = played(song("near1", "Near", "Soul", 2020), 1);
        let near_too = played(song("near2", "Near", "Soul", 2020), 1);
        let fav = played(song("fav", "Elsewhere", "Metal", 1990), 1);
        let (_d, db) = library_with(&[anchor.clone(), near.clone(), near_too.clone(), fav.clone()]);
        let now = crate::library::taste::now_unix();
        let plays: Vec<ScrobbleEntry> = ["fav", "a", "near2"].iter().enumerate().map(|(i, id)| ScrobbleEntry { id: i as i64 + 1, song_id: id.to_string(), played_at: now - 3600 + i as i64 * 200 }).collect();
        db.replace_recent_plays(&plays).unwrap();
        let anchors = [anchor.clone()];
        let similar = [vec![near.clone()]];
        let picks = candidates(Some(&db), &inputs(&anchors, &similar, None), &|_, _| false);
        let tier = |id: &str| picks.iter().find(|p| p.song.id == id).map(|p| p.tier);
        assert_eq!(tier("near2"), Some(Source::Together), "an artist the server named");
        assert_eq!(tier("fav"), None, "played next to it, but from nowhere near: {:?}", picks.iter().map(|p| &p.song.id).collect::<Vec<_>>());
    }

    #[test]
    fn the_artists_picked_on_home_join_only_near_the_anchor_while_the_history_is_thin() {
        let anchor = played(song("a", "Anchor", "Soul", 2020), 0);
        let near = played(song("p1", "Picked", "Soul", 2020), 0);
        let far = played(song("f1", "Far", "Metal", 1990), 0);
        let (_d, db) = library_with_albums(&[anchor.clone(), near.clone(), far.clone()]);
        let anchors = [anchor.clone()];
        let picked = |db: &Library| -> Vec<String> { lists(Some(db), &inputs(&anchors, &[vec![]], None)).into_iter().filter(|l| l.source == Source::Picked).flat_map(|l| l.songs.into_iter().map(|(s, _)| s.id)).collect() };
        assert!(picked(&db).is_empty(), "nothing picked");
        db.save_artist_picks(&["ar-Far".into(), "ar-Picked".into(), "ar-Anchor".into()]).unwrap();
        assert_eq!(picked(&db), ["p1"], "the same genre; never another genre and era, nor the anchor's own artist");
    }

    #[test]
    fn spotify_only_songs_stay_only_when_close_to_the_anchor() {
        let anchor = played(song("a", "Anchor", "Indie Rock", 2015), 0);
        let near = played(song("n", "Near", "Indie Rock", 2015), 0);
        let word = played(song("w", "Word", "Rock", 1970), 0);
        let years = played(song("y", "Years", "Ambient", 2005), 0);
        let far = played(song("f", "Far", "Schlager", 1975), 0);
        let (_d, db) = library_with(&[anchor.clone(), near.clone(), word.clone(), years.clone(), far.clone()]);
        let anchors = [anchor.clone()];
        let similar = [vec![near.clone()]];
        let spotify = [near.clone(), word.clone(), years.clone(), far.clone()];
        let inp = Inputs { spotify: &spotify, ..inputs(&anchors, &similar, None) };
        let named: Vec<String> = lists(Some(&db), &inp).into_iter().filter(|l| l.source == Source::Spotify).flat_map(|l| l.songs.into_iter().map(|(s, _)| s.id)).collect();
        assert_eq!(named, ["n", "w", "y"], "a nearby artist, a genre word, 15 years; never the rest");
    }

    #[test]
    fn a_spotify_song_pushed_into_unrelated_seeds_radios_counts_less_unless_its_artist_is_near() {
        let anchor = played(song("a", "Anchor", "Indie Rock", 2015), 0);
        let hit = played(song("h", "Hit", "Pop", 2002), 0);
        let fit = played(song("f", "Fit", "Indie Rock", 2014), 0);
        let near = played(song("n", "Near", "Pop", 1990), 0);
        let named = played(song("n2", "Near", "Pop", 1990), 0);
        let seeds: Vec<Song> = (0..5).map(|i| played(song(&format!("u{i}"), &format!("U{i}"), "Metal", 1985), 0)).collect();
        let mut all = vec![anchor.clone(), hit.clone(), fit.clone(), near.clone(), named.clone()];
        all.extend(seeds.iter().cloned());
        let (_d, db) = library_with(&all);
        let anchors = [anchor.clone()];
        let spotify = [hit.clone(), fit.clone(), near.clone()];
        let similar = [vec![named.clone()]];
        let inp = Inputs { spotify: &spotify, ..inputs(&anchors, &similar, None) };
        let evidence = |db: &Library| -> Vec<(String, f32)> { lists(Some(db), &inp).into_iter().filter(|l| l.source == Source::Spotify).flat_map(|l| l.songs.into_iter().map(|(s, e)| (s.id, e))).collect() };
        assert_eq!(evidence(&db), [("h".to_string(), rank_weight(0)), ("f".to_string(), rank_weight(1)), ("n".to_string(), rank_weight(2))], "nothing kept yet");
        let now = super::super::playlog::now_ms();
        for s in &seeds {
            crate::deezer::store(&db, &format!("spotify_radio:{}", s.id), r#"["h","f","n"]"#, now);
        }
        let after = evidence(&db);
        assert!(after[0].0 == "h" && after[0].1 < rank_weight(0) && after[0].1 > 0.0, "scored down, still there: {after:?}");
        assert!(after[1].0 == "f" && after[1].1 < rank_weight(1), "the anchor's genre and era don't spare it: {after:?}");
        assert_eq!(after[2], ("n".to_string(), rank_weight(2)), "an artist the other sources name near the anchor");
    }

    #[test]
    fn a_spotify_radio_keeps_only_its_first_few_songs_most_radios_name() {
        let anchor = played(song("a", "Anchor", "Indie Rock", 2015), 0);
        let hits: Vec<Song> = (0..SPOTIFY_CORE_MAX + 2).map(|i| played(song(&format!("h{i}"), &format!("H{i}"), "Indie Rock", 2015), 0)).collect();
        let plain: Vec<Song> = (0..2).map(|i| played(song(&format!("p{i}"), &format!("P{i}"), "Indie Rock", 2015), 0)).collect();
        let seeds: Vec<Song> = (0..SPREAD_MIN as usize).map(|i| played(song(&format!("u{i}"), &format!("U{i}"), "Metal", 1985), 0)).collect();
        let mut all = vec![anchor.clone()];
        all.extend(hits.iter().chain(&plain).chain(&seeds).cloned());
        let (_d, db) = library_with(&all);
        let now = super::super::playlog::now_ms();
        let named = serde_json::to_string(&hits.iter().map(|s| s.id.clone()).collect::<Vec<_>>()).unwrap();
        for s in &seeds {
            crate::deezer::store(&db, &format!("spotify_radio:{}", s.id), &named, now);
        }
        let anchors = [anchor.clone()];
        let mut spotify = vec![plain[0].clone()];
        spotify.extend(hits.iter().cloned());
        spotify.push(plain[1].clone());
        let similar = [vec![]];
        let inp = Inputs { spotify: &spotify, ..inputs(&anchors, &similar, None) };
        let kept: Vec<String> = lists(Some(&db), &inp).into_iter().filter(|l| l.source == Source::Spotify).flat_map(|l| l.songs.into_iter().map(|(s, _)| s.id)).collect();
        let mut want = vec!["p0".to_string()];
        want.extend((0..SPOTIFY_CORE_MAX).map(|i| format!("h{i}")));
        want.push("p1".to_string());
        assert_eq!(kept, want, "the radio's best-placed hits, and every song few radios name");
    }

    /// an anchor, its neighbor "Near" with one song, and radios for the lead and the previous anchor of these lengths:
    /// whether it's short without the previous radio, and the plan without and with it.
    fn short_or_not(radio_len: usize, previous_len: usize) -> (bool, Vec<Pick>, Vec<Pick>) {
        let anchor = played(song("a", "Anchor", "Soul", 2020), 0);
        let radio: Vec<Song> = (0..radio_len).map(|i| played(song(&format!("s{i}"), &format!("S{i}"), "Soul", 2020), 0)).collect();
        let near = played(song("n1", "Near", "Soul", 2020), 0);
        let previous: Vec<Song> = (0..previous_len).map(|i| played(song(&format!("p{i}"), &format!("P{i}"), "Soul", 2020), 0)).collect();
        let mut all = vec![anchor.clone(), near.clone()];
        all.extend(radio.iter().chain(&previous).cloned());
        let (_d, db) = library_with_albums(&all);
        let found = Neighbors { related: HashMap::from([("ar-Anchor".to_string(), vec!["ar-Near".to_string()])]), ..Default::default() };
        let anchors = [anchor];
        let similar = [vec![]];
        let without = Inputs { spotify: &radio, ..inputs(&anchors, &similar, Some(&found)) };
        let with = Inputs { previous: &previous, ..without };
        (short_of_fitting(&db, &without, &|_, _| false), candidates(Some(&db), &without, &|_, _| false), candidates(Some(&db), &with, &|_, _| false))
    }

    #[test]
    fn neighbors_and_the_previous_radio_stay_out_when_the_radio_names_enough_songs() {
        let (short, _, picks) = short_or_not(QUALIFY_MIN + 4, 1);
        assert!(!short, "so the previous radio isn't asked for");
        assert!(picks.iter().all(|p| p.song.id != "n1" && p.song.id != "p0"), "{:?}", picks.iter().map(|p| &p.song.id).collect::<Vec<_>>());
    }

    #[test]
    fn a_short_radio_takes_the_previous_radio_first_then_neighbors() {
        let tier = |picks: &[Pick], id: &str| picks.iter().find(|p| p.song.id == id).map(|p| p.tier);
        let (short, without, with) = short_or_not(3, 1);
        assert!(short);
        assert_eq!(tier(&without, "n1"), Some(Source::Neighbor), "short: neighbors fill in");
        assert_eq!(tier(&with, "p0"), Some(Source::Spotify), "the previous radio joins as Spotify's");
        assert_eq!(tier(&with, "n1"), Some(Source::Neighbor), "and neighbors after it while still short");
        let (_, _, enough) = short_or_not(3, QUALIFY_MIN);
        assert_eq!((tier(&enough, "p0"), tier(&enough, "n1")), (Some(Source::Spotify), None), "the previous radio fills it, so no neighbors");
    }

    #[test]
    fn a_neighbor_gives_its_next_songs_once_its_hits_are_left_out() {
        let anchor = played(song("a", "Anchor", "Soul", 2020), 0);
        let theirs: Vec<Song> = (0..20).map(|i| played(song(&format!("t{i}"), "Near", "Soul", 2020), 100 - i)).collect();
        let mut all = vec![anchor.clone()];
        all.extend(theirs.iter().cloned());
        let (_d, db) = library_with_albums(&all);
        let found = Neighbors { related: HashMap::from([("ar-Anchor".to_string(), vec!["ar-Near".to_string()])]), ..Default::default() };
        let (anchors, similar) = ([anchor], [vec![]]);
        let inp = inputs(&anchors, &similar, Some(&found));
        let first = |skip: &dyn Fn(&Song, &str) -> bool| neighbor_lists(&db, &inp, NEIGHBOR_SONGS, skip).remove(0).songs.into_iter().map(|(s, _)| s.id).collect::<Vec<_>>();
        assert_eq!(first(&|_, _| false), ["t0", "t1", "t2", "t3", "t4"]);
        assert_eq!(first(&|s, _| ["t0", "t2"].contains(&s.id.as_str())), ["t1", "t3", "t4", "t5", "t6"]);
    }
}
