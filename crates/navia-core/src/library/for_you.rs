//! Discover's For You page. Every row comes from server data, hides when empty, and nothing is
//! created on the server. Mixes come from the Autoplay engine and are made once per local day.
//! No album shows in two rows or in a row Home already shows.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::Library;
use super::taste::{self, Taste};
use crate::autoplay::{main_artist, song_version};
use crate::client::{Album, Client, Song};
use crate::error::Result;

/// A mix's length, and the fewest songs that still make one.
pub const MIX_SIZE: usize = 30;
pub const MIX_MIN: usize = 10;
pub const ARTIST_MIXES: usize = 4;
pub const GENRE_MIXES: usize = 2;
/// At most this many songs by one artist in a mix, not counting an artist mix's own artist.
pub const PER_ARTIST: usize = MIX_SIZE / 5;
/// Seeds of a genre mix: the listener's top songs in the genre lately.
pub const GENRE_SEEDS: usize = 5;
/// Most anchors an artist mix has: the listener's top songs by the artist.
pub const ARTIST_ANCHORS: usize = 3;
/// Songs taken from the engine's plan for a mix, and genre songs asked for to fill one.
const PLAN_LEN: usize = 120;
const GENRE_FILL: u32 = 60;
/// How many top artists the album rows look at.
pub const TOP_ARTISTS: usize = 10;
/// Album rows show at most this many.
pub const ROW_LIMIT: usize = 20;
pub const FORGOTTEN_DAYS: i64 = 183;
pub const FORGOTTEN_LIMIT: usize = 8;
pub const STALE_DAYS: i64 = 90;
pub const STALE_MIN_PLAYS: u32 = 3;
/// How many Home's Recently Added and Most Played show. For You leaves those albums out.
const HOME_SHELF: u32 = 16;
const DAY: i64 = 86_400;
const META_MIXES: &str = "for_you_mixes";
/// mixes made at once. each asks the server for similar songs for all its anchors at once (up to
/// [`GENRE_SEEDS`]), and those answers can take seconds on the server's side, so this stays low on
/// a shared server.
pub const MIXES_AT_ONCE: usize = 3;
pub const MIX_COVERS: usize = 4;
pub const MIX_REFRESH_SECS: i64 = 6 * 3600;
const PICKED_TOP_TIME: std::time::Duration = std::time::Duration::from_secs(6);
const DUE_CHECK: std::time::Duration = std::time::Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MixKind {
    Artist,
    Genre,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mix {
    /// `artist:<artist id>` or `genre:<genre name>`, the mix page's address.
    pub id: String,
    pub kind: MixKind,
    /// The artist's or genre's name. The title is "<name> Mix".
    pub name: String,
    pub songs: Vec<String>,
}

impl Mix {
    pub fn seed(&self) -> Option<&str> {
        if self.kind == MixKind::Artist { self.id.strip_prefix("artist:") } else { None }
    }
}

/// A mix with its library rows, as the apps show it.
#[derive(Clone, Debug, PartialEq)]
pub struct MixRows {
    pub id: String,
    pub kind: MixKind,
    pub name: String,
    pub songs: Vec<u32>,
    /// Main artists in order of first appearance, for the "A, B, C and more" line.
    pub artists: Vec<String>,
    pub seed: Option<String>,
    pub covers: Vec<String>,
}

pub fn cover_albums<'a>(albums: impl IntoIterator<Item = Option<&'a str>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(MIX_COVERS);
    for al in albums.into_iter().flatten() {
        if out.len() == MIX_COVERS {
            break;
        }
        if !out.iter().any(|a| a == al) {
            out.push(al.to_string());
        }
    }
    out
}

#[derive(Serialize, Deserialize)]
struct StoredMixes {
    #[serde(default)]
    made_at: i64,
    mixes: Vec<Mix>,
    #[serde(default = "complete_before")]
    complete: bool,
    /// while not complete: each mix made so far with its score, so a build that was cut short
    /// picks up where it stopped.
    #[serde(default)]
    built: Vec<Built>,
    #[serde(default)]
    filling: bool,
}

fn complete_before() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
struct Built {
    mix: Mix,
    score: f64,
}

/// The page's rows: album rows for album rows, song rows for songs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForYou {
    pub mixes: Vec<MixRows>,
    pub new_to_you: Vec<u32>,
    pub unplayed: Vec<u32>,
    pub forgotten: Vec<u32>,
    pub on_this_day: Vec<u32>,
    pub not_played_recently: Vec<u32>,
    pub needs_refresh: bool,
    pub building: bool,
}

/// A string hash: `h * 31 + code unit`, then murmur3's finalizer so a new day reorders the whole
/// list rather than shifting it.
fn hash(s: &str) -> u32 {
    let mut h = s.encode_utf16().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c)));
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

pub fn turn_order<T: Clone>(turn: i64, key: &str, list: &[T], id: impl Fn(&T) -> &str) -> Vec<T> {
    let mut keyed: Vec<(u32, T)> = list.iter().map(|t| (hash(&format!("{turn}|{key}|{}", id(t))), t.clone())).collect();
    keyed.sort_by_key(|(h, _)| *h);
    keyed.into_iter().map(|(_, t)| t).collect()
}

/// Drops repeats and other versions of a song already in the list.
pub fn distinct(list: Vec<Song>) -> Vec<Song> {
    let mut seen = HashSet::new();
    list.into_iter().filter(|s| seen.insert(song_version(s))).collect()
}

/// At most [`PER_ARTIST`] songs per main artist, except for `except`.
pub fn capped(list: Vec<Song>, except: Option<&str>) -> Vec<Song> {
    let mut n: HashMap<String, usize> = HashMap::new();
    list.into_iter()
        .filter(|s| {
            let a = main_artist(s).to_string();
            if Some(a.as_str()) == except {
                return true;
            }
            let c = n.entry(a).or_default();
            *c += 1;
            *c <= PER_ARTIST
        })
        .collect()
}

fn credits(song: &Song, artist_id: &str) -> bool {
    song.artist_id.as_deref() == Some(artist_id) || song.artists.iter().any(|a| a.id == artist_id)
}

pub fn artist_mix(turn: i64, artist_id: &str, name: &str, anchors: &[Song], plan: &[Song]) -> Option<Mix> {
    let id = format!("artist:{artist_id}");
    let others: Vec<Song> = plan.iter().filter(|s| !credits(s, artist_id)).cloned().collect();
    if others.is_empty() {
        return None;
    }
    let lead = (!anchors.is_empty()).then(|| turn.rem_euclid(anchors.len() as i64) as usize);
    let own: Vec<Song> = lead
        .map(|l| anchors[l].clone())
        .into_iter()
        .chain(plan.iter().filter(|s| credits(s, artist_id)).cloned())
        .chain(anchors.iter().enumerate().filter(|(i, _)| Some(*i) != lead).map(|(_, s)| s.clone()))
        .take(MIX_SIZE.div_ceil(3))
        .collect();
    let (mut o, mut s) = (own.into_iter(), others.into_iter());
    let mut mixed = Vec::new();
    for i in 0.. {
        let next = if i % 3 == 0 { o.next().or_else(|| s.next()) } else { s.next().or_else(|| o.next()) };
        match next {
            Some(t) => mixed.push(t),
            None => break,
        }
    }
    let songs: Vec<String> = capped(distinct(mixed), Some(name)).into_iter().take(MIX_SIZE).map(|t| t.id).collect();
    (songs.len() >= MIX_MIN).then(|| Mix { id, kind: MixKind::Artist, name: name.to_string(), songs })
}

/// Whether a song carries the genre, as the server tags it.
pub fn in_genre(song: &Song, genre: &str) -> bool {
    if song.genres.is_empty() { song.genre.as_deref() == Some(genre) } else { song.genres.iter().any(|g| g.name == genre) }
}

pub fn genre_mix(turn: i64, genre: &str, seeds: &[Song], plan: &[Song], fill: &[Song]) -> Option<Mix> {
    if seeds.is_empty() {
        return None;
    }
    let id = format!("genre:{genre}");
    let seed_ids: HashSet<&str> = seeds.iter().map(|s| s.id.as_str()).collect();
    let rest = plan.iter().cloned().chain(turn_order(turn, &id, fill, |s| &s.id)).filter(|s| in_genre(s, genre) && !seed_ids.contains(s.id.as_str()));
    let first = seeds[turn.rem_euclid(seeds.len() as i64) as usize].clone();
    let list: Vec<Song> = std::iter::once(first).chain(turn_order(turn, &id, seeds, |s| &s.id).into_iter().take(4)).chain(rest).collect();
    let songs: Vec<String> = capped(distinct(list), None).into_iter().take(MIX_SIZE).map(|t| t.id).collect();
    (songs.len() >= MIX_MIN).then(|| Mix { id, kind: MixKind::Genre, name: genre.to_string(), songs })
}

/// Orders artist and genre mixes by score, each against the best of its kind, since a genre sums
/// many artists. Ties keep artists first.
pub fn rank_mixes(artists: Vec<(Mix, f64)>, genres: Vec<(Mix, f64)>) -> Vec<Mix> {
    let scaled = |list: Vec<(Mix, f64)>| {
        let best = list.first().map(|(_, s)| *s).filter(|s| *s > 0.0).unwrap_or(1.0);
        list.into_iter().map(move |(m, s)| (m, s / best))
    };
    let mut all: Vec<(Mix, f64)> = scaled(artists).chain(scaled(genres)).collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    all.into_iter().map(|(m, _)| m).collect()
}

/// Brings forward songs from albums no earlier tile's cover used, so mixes that share artists
/// don't share covers. A cover is the first four albums in the list.
pub fn fresh_covers(mixes: Vec<Mix>, album_of: impl Fn(&str) -> Option<String>) -> Vec<Mix> {
    let mut used: HashSet<String> = HashSet::new();
    mixes
        .into_iter()
        .map(|mut mix| {
            let mut front = Vec::new();
            let mut albums = HashSet::new();
            for id in &mix.songs {
                if front.len() == MIX_COVERS {
                    break;
                }
                if let Some(al) = album_of(id)
                    && !used.contains(&al)
                    && albums.insert(al)
                {
                    front.push(id.clone());
                }
            }
            used.extend(albums);
            let rest: Vec<String> = mix.songs.iter().filter(|s| !front.contains(s)).cloned().collect();
            mix.songs = front.into_iter().chain(rest).collect();
            mix
        })
        .collect()
}

/// Takes from each list in turn, so one artist with many albums doesn't fill a row.
pub fn round_robin(lists: &[Vec<u32>], skip: &mut HashSet<u32>, limit: usize) -> Vec<u32> {
    let mut out = Vec::new();
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    for i in 0..longest {
        for l in lists {
            if out.len() == limit {
                return out;
            }
            if let Some(a) = l.get(i)
                && skip.insert(*a)
            {
                out.push(*a);
            }
        }
    }
    out
}

/// The civil date of a day count since 1970-01-01 (proleptic Gregorian).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// An album's full first-release date: `originalReleaseDate`, else `releaseDate`.
pub fn first_release(album: &Album) -> Option<(i32, i32, i32)> {
    [&album.original_release_date, &album.release_date].into_iter().flatten().find_map(|d| Some((d.year?, d.month?, d.day?)).filter(|(y, m, d)| *y > 0 && *m > 0 && *d > 0))
}

impl Library {
    /// The page from what's stored. Fast enough to call per visit. Mixes and similar artists come
    /// from the day's [`refresh_for_you`].
    pub fn for_you(&self, local_day: i64) -> Result<ForYou> {
        self.for_you_at(local_day, taste::now_unix())
    }

    pub fn for_you_at(&self, local_day: i64, now: i64) -> Result<ForYou> {
        let taste = self.taste()?;
        let mut out = ForYou { mixes: self.mixes()?, ..Default::default() };
        let top: Vec<&taste::Scored> = taste.artists.iter().take(TOP_ARTISTS).collect();
        let liked = liked_artists(&taste, &self.seed_artists_at(now)?);
        let mixes_fresh = !mixes_due(self.stored_mixes()?.as_ref(), now);
        let mut similar_known = !liked.is_empty();
        let mut used = self.home_album_rowids()?;
        let no = self.not_recommended_filter();

        // New to You.
        let top_ids: HashSet<&str> = liked.iter().map(String::as_str).collect();
        let mut similar: Vec<String> = Vec::new();
        for id in &liked {
            match crate::similar_artists::stored_for_day(self, id, local_day) {
                Some(ids) => similar.extend(ids.into_iter().filter(|i| !top_ids.contains(i.as_str()))),
                None => similar_known = false,
            }
        }
        let mut seen = HashSet::new();
        similar.retain(|i| !no.blocks_artist(i) && seen.insert(i.clone()));
        let lists: Vec<Vec<u32>> = similar.iter().map(|id| self.unplayed_albums(id)).collect::<Result<_>>()?;
        out.new_to_you = round_robin(&lists, &mut used, ROW_LIMIT);

        // Unplayed from Your Top Artists.
        let lists: Vec<Vec<u32>> = top.iter().filter(|a| !no.blocks_artist(&a.id)).map(|a| self.unplayed_albums(&a.id)).collect::<Result<_>>()?;
        out.unplayed = round_robin(&lists, &mut used, ROW_LIMIT);

        out.forgotten = self.forgotten_favorites(now, &no)?;

        // On This Day.
        let (year, month, day) = civil(local_day);
        let days: Vec<u32> = self.suggestable_albums(self.released_on(year as i32, month as i32, day as i32)?, &no)?;
        out.on_this_day = round_robin(&[days], &mut used, ROW_LIMIT);

        // Not Played Recently.
        let stale = self.suggestable_albums(self.stale_albums(now)?, &no)?;
        out.not_played_recently = round_robin(&[stale], &mut used, ROW_LIMIT);

        out.needs_refresh = !liked.is_empty() && (!mixes_fresh || !similar_known);
        out.building = self.for_you_building();
        Ok(out)
    }

    pub fn mixes(&self) -> Result<Vec<MixRows>> {
        let Some(stored) = self.stored_mixes()? else { return Ok(Vec::new()) };
        let no = self.not_recommended_filter();
        let mut out = Vec::new();
        for mix in stored.mixes {
            if mix.seed().is_some_and(|a| no.blocks_artist(a)) {
                continue;
            }
            let songs: Vec<(u32, Song)> = self.songs_by_rowid(&self.song_rowids_in_order(&mix.songs)?)?.into_iter().filter(|(_, s)| !no.blocks(s)).collect();
            if songs.len() < MIX_MIN {
                continue;
            }
            let rows: Vec<u32> = songs.iter().map(|(r, _)| *r).collect();
            let mut artists: Vec<String> = Vec::new();
            for (_, s) in &songs {
                let a = main_artist(s).to_string();
                if !a.is_empty() && !artists.contains(&a) {
                    artists.push(a);
                }
            }
            let covers = cover_albums(songs.iter().map(|(_, s)| s.album_id.as_deref()));
            let seed = mix.seed().map(str::to_string);
            out.push(MixRows { id: mix.id, kind: mix.kind, name: mix.name, songs: rows, artists, seed, covers });
        }
        Ok(out)
    }

    pub fn mix(&self, id: &str) -> Result<Option<MixRows>> {
        Ok(self.mixes()?.into_iter().find(|m| m.id == id))
    }

    pub fn mixes_due(&self, now: i64) -> Result<bool> {
        Ok(mixes_due(self.stored_mixes()?.as_ref(), now))
    }

    pub fn remake_mixes(&self) -> Result<()> {
        if let Some(mut stored) = self.stored_mixes()? {
            stored.made_at = 0;
            stored.complete = true;
            stored.built.clear();
            self.put_mixes(&stored)?;
        }
        self.mixes_wake().notify_one();
        Ok(())
    }

    fn stored_mixes(&self) -> Result<Option<StoredMixes>> {
        Ok(self.meta(META_MIXES)?.and_then(|v| serde_json::from_str(&v).ok()))
    }

    fn put_mixes(&self, stored: &StoredMixes) -> Result<()> {
        let json = serde_json::to_string(stored).unwrap_or_default();
        self.write_quiet(|tx| {
            tx.execute("INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![META_MIXES, json])?;
            Ok(())
        })
    }

    fn song_rowids_in_order(&self, ids: &[String]) -> Result<Vec<u32>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.extend(self.song_rowids(std::slice::from_ref(id))?);
        }
        Ok(out)
    }

    fn home_album_rowids(&self) -> Result<HashSet<u32>> {
        let taste = self.home_taste()?;
        let mut out: HashSet<u32> = taste.albums.iter().take(HOME_SHELF as usize).map(|a| a.rowid).collect();
        let world = taste.world_of(self.home_turn()?).map(|w| w.id.clone());
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT rowid FROM album ORDER BY created DESC, sort_name LIMIT ?1")?;
            for r in st.query_map([HOME_SHELF], |r| r.get::<_, i64>(0))? {
                out.insert(r? as u32);
            }
            if let Some(w) = &world {
                let mut st = c.prepare_cached("SELECT rowid FROM album WHERE artist_id = ?1")?;
                for r in st.query_map([w], |r| r.get::<_, i64>(0))? {
                    out.insert(r? as u32);
                }
            }
            Ok(out)
        })
    }

    /// An artist's own albums nobody here has played, newest first.
    fn unplayed_albums(&self, artist_id: &str) -> Result<Vec<u32>> {
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT rowid FROM album WHERE artist_id = ?1 AND play_count = 0 AND played IS NULL ORDER BY year DESC, sort_name")?;
            let rows = st.query_map([artist_id], |r| r.get::<_, i64>(0))?;
            Ok(rows.map(|r| r.map(|v| v as u32)).collect::<std::result::Result<_, _>>()?)
        })
    }

    fn suggestable_albums(&self, rows: Vec<u32>, no: &super::not_recommended::NotRecommended) -> Result<Vec<u32>> {
        if no.is_empty() {
            return Ok(rows);
        }
        Ok(self.albums_by_rowid(&rows)?.into_iter().filter(|(_, a)| !no.blocks_album(a)).map(|(r, _)| r).collect())
    }

    fn forgotten_favorites(&self, now: i64, no: &super::not_recommended::NotRecommended) -> Result<Vec<u32>> {
        if self.favorites_off() {
            return Ok(Vec::new());
        }
        let rows: Vec<(u32, String)> = self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT rowid, data FROM song WHERE starred IS NOT NULL AND played IS NOT NULL AND unixepoch(played) < ?1
                 ORDER BY play_count DESC, sort_name LIMIT 400",
            )?;
            let rows = st.query_map([now - FORGOTTEN_DAYS * DAY], |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?)))?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })?;
        let mut seen = HashSet::new();
        Ok(rows
            .into_iter()
            .filter_map(|(r, data)| serde_json::from_str::<Song>(&data).ok().map(|s| (r, s)))
            .filter(|(_, s)| !no.blocks(s) && seen.insert(song_version(s)))
            .take(FORGOTTEN_LIMIT)
            .map(|(r, _)| r)
            .collect())
    }

    /// Albums first released on this month and day before this year, the most played first.
    fn released_on(&self, year: i32, month: i32, day: i32) -> Result<Vec<u32>> {
        let rows: Vec<(u32, i64, String)> = self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT rowid, play_count, data FROM album WHERE
                 coalesce(json_extract(data, '$.originalReleaseDate.month'), json_extract(data, '$.releaseDate.month')) IS NOT NULL",
            )?;
            let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)))?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })?;
        let mut hits: Vec<(u32, i64, (i32, i32, i32))> = rows
            .into_iter()
            .filter_map(|(r, plays, data)| {
                let album: Album = serde_json::from_str(&data).ok()?;
                let d = first_release(&album)?;
                (d.1 == month && d.2 == day && d.0 < year).then_some((r, plays, d))
            })
            .collect();
        hits.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)).then(a.0.cmp(&b.0)));
        Ok(hits.into_iter().map(|(r, _, _)| r).collect())
    }

    /// Albums played [`STALE_MIN_PLAYS`]+ times but not in the last [`STALE_DAYS`], longest ago first.
    fn stale_albums(&self, now: i64) -> Result<Vec<u32>> {
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT rowid FROM album WHERE play_count >= ?1 AND played IS NOT NULL AND unixepoch(played) < ?2 ORDER BY unixepoch(played) LIMIT 200")?;
            let rows = st.query_map(params![STALE_MIN_PLAYS, now - STALE_DAYS * DAY], |r| r.get::<_, i64>(0))?;
            Ok(rows.map(|r| r.map(|v| v as u32)).collect::<std::result::Result<_, _>>()?)
        })
    }

    /// An artist mix's anchors: the listener's top songs by the artist lately, at most
    /// [`ARTIST_ANCHORS`], else the artist's most played song.
    fn artist_anchors(&self, taste: &Taste, artist_id: &str) -> Result<Vec<Song>> {
        let rows: Vec<u32> = taste.songs.iter().take(600).map(|s| s.rowid).collect();
        let mine: Vec<Song> = distinct(self.songs_by_rowid(&rows)?.into_iter().map(|(_, s)| s).filter(|s| credits(s, artist_id)).collect());
        if !mine.is_empty() {
            return Ok(mine.into_iter().take(ARTIST_ANCHORS).collect());
        }
        let mut own: Vec<Song> = self.songs_by_rowid(&self.artist_album_rowids(artist_id)?)?.into_iter().map(|(_, s)| s).filter(|s| credits(s, artist_id)).collect();
        own.sort_by(|a, b| b.play_count.unwrap_or(0).cmp(&a.play_count.unwrap_or(0)).then(a.id.cmp(&b.id)));
        Ok(own.into_iter().take(1).collect())
    }

    fn genre_seeds(&self, taste: &Taste, genre: &str) -> Result<Vec<Song>> {
        let rows: Vec<u32> = taste.songs.iter().take(600).map(|s| s.rowid).collect();
        let songs = self.songs_by_rowid(&rows)?;
        Ok(distinct(songs.into_iter().map(|(_, s)| s).filter(|s| in_genre(s, genre)).collect()).into_iter().take(GENRE_SEEDS).collect())
    }
}

/// Asks the server, read-only, for what today's page still needs: the top artists' similar
/// artists and today's mixes. A failed ask counts as nothing found, so it waits until tomorrow.
pub async fn refresh_for_you(client: &Client, library: &Library, local_day: i64) -> Result<()> {
    refresh_for_you_with(client, library, local_day, &|| {}).await
}

pub async fn refresh_for_you_with(client: &Client, library: &Library, local_day: i64, changed: &(dyn Fn() + Send + Sync)) -> Result<()> {
    refresh_for_you_at(client, library, local_day, taste::now_unix(), changed).await
}

pub async fn refresh_for_you_at(client: &Client, library: &Library, local_day: i64, now: i64, changed: &(dyn Fn() + Send + Sync)) -> Result<()> {
    let _gate = library.for_you_gate().await;
    let taste = library.taste()?;
    let seeds = library.seed_artists_at(now)?;
    let liked = liked_artists(&taste, &seeds);
    let mut asked = false;
    for id in &liked {
        if library.similar_for_day(id, local_day)?.is_some() {
            continue;
        }
        let ids: Vec<String> = match client.artist_info2(id, Some(30)).await {
            Ok(info) => info.similar_artist.into_iter().map(|x| x.id).filter(|id| !id.is_empty()).collect(),
            Err(e) => {
                tracing::warn!("similar artists for {id}: {e}");
                Vec::new()
            }
        };
        library.store_similar(id, local_day, &ids)?;
        asked = true;
    }
    for id in &liked {
        if let Some(artist) = library.artist(id)? {
            crate::similar_artists::deezer_similar(library, crate::deezer::Deezer::shared(), &artist.name).await;
        }
    }
    if asked {
        changed();
    }
    let stored = library.stored_mixes()?;
    if !mixes_due(stored.as_ref(), now) {
        return Ok(());
    }
    let build = match stored {
        Some(s) if !s.complete && (0..MIX_REFRESH_SECS).contains(&(now - s.made_at)) => {
            let filling = s.filling || s.mixes.is_empty();
            Build { made_at: s.made_at, earlier: s.built.into_iter().map(|b| (b.mix.id.clone(), b)).collect(), shown: s.mixes, filling }
        }
        Some(s) => Build { made_at: now, earlier: HashMap::new(), filling: s.mixes.is_empty() || !s.complete && s.filling, shown: s.mixes },
        None => Build { made_at: now, earlier: HashMap::new(), shown: Vec::new(), filling: true },
    };
    let picked = picked_anchors(library, &seeds).await?;
    make_mixes(client, library, &taste, &picked, build, changed).await
}

fn liked_artists(taste: &Taste, seeds: &[String]) -> Vec<String> {
    let mut out: Vec<String> = taste.artists.iter().take(TOP_ARTISTS).map(|a| a.id.clone()).collect();
    for id in seeds {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

async fn picked_anchors(library: &Library, seeds: &[String]) -> Result<Vec<(String, String, Vec<Song>)>> {
    let mut named = Vec::new();
    for id in seeds {
        if let Some(a) = library.artist(id)? {
            named.push((id.clone(), a.name));
        }
    }
    let popular = if crate::deezer::gate(library).is_open() && !named.is_empty() {
        let names: Vec<String> = named.iter().map(|(_, n)| n.clone()).collect();
        let deadline = tokio::time::Instant::now() + PICKED_TOP_TIME;
        crate::engine::deezer_src::top_places(library, crate::deezer::Deezer::shared(), &names, deadline).await
    } else {
        HashMap::new()
    };
    let mut out = Vec::new();
    for (id, name) in named {
        let anchors = super::artist_picks::pick_anchors(library, &id, &popular, ARTIST_ANCHORS)?;
        if !anchors.is_empty() {
            out.push((id, name, anchors));
        }
    }
    Ok(out)
}

fn mixes_due(stored: Option<&StoredMixes>, now: i64) -> bool {
    stored.is_none_or(|s| !s.complete || !(0..MIX_REFRESH_SECS).contains(&(now - s.made_at)))
}

pub fn mix_turn(made_at: i64) -> i64 {
    made_at.div_euclid(MIX_REFRESH_SECS)
}

pub async fn keep_mixes_fresh(client: Client, library: Library, changed: std::sync::Arc<dyn Fn() + Send + Sync>) {
    let mut asked_day: Option<i64> = None;
    loop {
        super::artist_picks::warm_artist_offer(&library, crate::deezer::Deezer::shared()).await;
        let now = taste::now_unix();
        let day = taste::local_day(now);
        if asked_day != Some(day) || library.mixes_due(now).unwrap_or(true) {
            match refresh_for_you_at(&client, &library, day, now, &*changed).await {
                Ok(()) => asked_day = Some(day),
                Err(e) => tracing::warn!("For You: {e}"),
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(DUE_CHECK) => {}
            _ = library.mixes_wake().notified() => {}
        }
    }
}

struct Build {
    made_at: i64,
    earlier: HashMap<String, Built>,
    shown: Vec<Mix>,
    filling: bool,
}

async fn engine_plan(client: &Client, library: &Library, anchors: &[Song]) -> Vec<Song> {
    let ids: Vec<String> = anchors.iter().map(|s| s.id.clone()).collect();
    let answers = crate::autoplay::fetch_answers_with(client, library, crate::autoplay::Externals::shared(), &ids, crate::engine::AutoplayMode::Navia).await;
    crate::engine::list_from(Some(library), anchors, answers, PLAN_LEN)
}

enum Candidate {
    Artist { id: String, name: String, anchors: Vec<Song>, score: f64 },
    Genre { name: String, seeds: Vec<Song>, score: f64 },
}

impl Candidate {
    fn id(&self) -> String {
        match self {
            Candidate::Artist { id, .. } => format!("artist:{id}"),
            Candidate::Genre { name, .. } => format!("genre:{name}"),
        }
    }

    fn kind(&self) -> MixKind {
        match self {
            Candidate::Artist { .. } => MixKind::Artist,
            Candidate::Genre { .. } => MixKind::Genre,
        }
    }

    async fn make(&self, client: &Client, library: &Library, turn: i64) -> Option<Built> {
        let (mix, score) = match self {
            Candidate::Artist { id, name, anchors, score } => {
                let plan = engine_plan(client, library, anchors).await;
                (artist_mix(turn, id, name, anchors, &plan)?, *score)
            }
            Candidate::Genre { name, seeds, score } => {
                let (plan, fill) = tokio::join!(engine_plan(client, library, seeds), client.random_songs(GENRE_FILL, Some(name)));
                (genre_mix(turn, name, seeds, &plan, &fill.unwrap_or_default())?, *score)
            }
        };
        library_only(library, mix).ok().flatten().map(|mix| Built { mix, score })
    }
}

/// the mix with only songs the library has, so the stored list is what the page shows; `None`
/// when that leaves it too short.
fn library_only(library: &Library, mut mix: Mix) -> Result<Option<Mix>> {
    let rows = library.song_rowids_in_order(&mix.songs)?;
    let have: HashSet<String> = library.songs_by_rowid(&rows)?.into_iter().map(|(_, s)| s.id).collect();
    mix.songs.retain(|id| have.contains(id));
    Ok((mix.songs.len() >= MIX_MIN).then_some(mix))
}

fn candidates(library: &Library, taste: &Taste, picked: &[(String, String, Vec<Song>)]) -> Result<Vec<Candidate>> {
    let mut out = Vec::new();
    let no = library.not_recommended_filter();
    for a in taste.artists.iter().filter(|a| !no.blocks_artist(&a.id)).take(ARTIST_MIXES * 3) {
        let Some(artist) = library.artist(&a.id)? else { continue };
        let anchors = library.artist_anchors(taste, &a.id)?;
        if !anchors.is_empty() {
            out.push(Candidate::Artist { id: a.id.clone(), name: artist.name, anchors, score: a.score.max(a.fallback) });
        }
    }
    for (id, name, anchors) in picked.iter().filter(|(id, _, _)| !no.blocks_artist(id)) {
        if !out.iter().any(|c| matches!(c, Candidate::Artist { id: have, .. } if have == id)) {
            out.push(Candidate::Artist { id: id.clone(), name: name.clone(), anchors: anchors.clone(), score: 0.0 });
        }
    }
    for g in library.genre_overview()?.iter().filter(|g| g.played).take(GENRE_MIXES * 3) {
        let seeds: Vec<Song> = library.genre_seeds(taste, &g.name)?.into_iter().filter(|s| !no.blocks(s)).collect();
        if !seeds.is_empty() {
            out.push(Candidate::Genre { name: g.name.clone(), seeds, score: if g.taste > 0.0 { g.taste } else { g.taste_fallback } });
        }
    }
    for (_, _, anchors) in picked {
        let Some(genre) = anchors.iter().map(crate::engine::genre_of).find(|g| !g.is_empty()) else { continue };
        if out.iter().any(|c| matches!(c, Candidate::Genre { name, .. } if name.eq_ignore_ascii_case(genre))) {
            continue;
        }
        let seeds: Vec<Song> = picked.iter().flat_map(|(_, _, a)| a.iter()).filter(|s| in_genre(s, genre)).take(GENRE_SEEDS).cloned().collect();
        out.push(Candidate::Genre { name: genre.to_string(), seeds, score: 0.0 });
    }
    Ok(out)
}

/// the page's order for the mixes made so far: ranked, with fresh covers.
fn ranked(library: &Library, artists: &[Built], genres: &[Built]) -> Result<Vec<Mix>> {
    let pairs = |list: &[Built]| list.iter().map(|b| (b.mix.clone(), b.score)).collect::<Vec<_>>();
    let ranked = rank_mixes(pairs(artists), pairs(genres));
    let album_of: HashMap<String, String> = {
        let ids: Vec<String> = ranked.iter().flat_map(|m| m.songs.clone()).collect();
        let rows = library.song_rowids(&ids)?;
        library.songs_by_rowid(&rows)?.into_iter().filter_map(|(_, s)| Some((s.id.clone(), s.album_id.clone()?))).collect()
    };
    Ok(fresh_covers(ranked, |id| album_of.get(id).cloned()))
}

fn wanted(kind: MixKind) -> usize {
    if kind == MixKind::Artist { ARTIST_MIXES } else { GENRE_MIXES }
}

fn kept_of(kept: &[AtomicUsize; 2], kind: MixKind) -> &AtomicUsize {
    &kept[usize::from(kind == MixKind::Genre)]
}

async fn try_candidate(c: &Candidate, kept: &[AtomicUsize; 2], earlier: &HashMap<String, Built>, client: &Client, library: &Library, turn: i64) -> Option<Built> {
    if kept_of(kept, c.kind()).load(Ordering::SeqCst) >= wanted(c.kind()) {
        return None;
    }
    match earlier.get(&c.id()) {
        Some(b) => Some(b.clone()),
        None => c.make(client, library, turn).await,
    }
}

/// makes the mixes, [`MIXES_AT_ONCE`] at a time, keeping the first [`ARTIST_MIXES`] and
/// [`GENRE_MIXES`] that work out in the candidates' order (the same ones as one at a time). each is
/// stored as it lands, mixes in `build.earlier` (from a build cut short) aren't asked again. the
/// page keeps `build.shown` until the set is complete, unless `build.filling`. a build that makes
/// nothing keeps the earlier set.
async fn make_mixes(client: &Client, library: &Library, taste: &Taste, picked: &[(String, String, Vec<Song>)], build: Build, changed: &(dyn Fn() + Send + Sync)) -> Result<()> {
    use futures_util::StreamExt;

    let list = candidates(library, taste, picked)?;
    // kept so far by kind. answers come back in the candidates' order, so a candidate whose kind is
    // already full when it starts would never be kept, and isn't asked for.
    let kept = [AtomicUsize::new(0), AtomicUsize::new(0)];
    let turn = mix_turn(build.made_at);
    let futures: Vec<_> = list.iter().map(|c| try_candidate(c, &kept, &build.earlier, client, library, turn)).collect();
    let mut answers = futures_util::stream::iter(futures).buffered(MIXES_AT_ONCE);
    let (mut artists, mut genres): (Vec<Built>, Vec<Built>) = (Vec::new(), Vec::new());
    let mut next = list.iter();
    while let Some(made) = answers.next().await {
        let Some(kind) = next.next().map(Candidate::kind) else { break };
        let Some(b) = made else { continue };
        if kept_of(&kept, kind).load(Ordering::SeqCst) >= wanted(kind) {
            continue;
        }
        kept_of(&kept, kind).fetch_add(1, Ordering::SeqCst);
        if kind == MixKind::Artist { artists.push(b) } else { genres.push(b) }
        let built: Vec<Built> = artists.iter().chain(&genres).cloned().collect();
        let mixes = if build.filling { ranked(library, &artists, &genres)? } else { build.shown.clone() };
        library.put_mixes(&StoredMixes { made_at: build.made_at, mixes, complete: false, built, filling: build.filling })?;
        if build.filling {
            changed();
        }
    }
    drop(answers);
    let made = ranked(library, &artists, &genres)?;
    let mixes = if made.is_empty() { build.shown } else { made };
    library.put_mixes(&StoredMixes { made_at: build.made_at, mixes, complete: true, built: Vec::new(), filling: false })?;
    changed();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{ArtistRef, ItemDate, NamedRef};

    fn song(id: &str, artist: &str, genre: &str) -> Song {
        Song {
            id: id.into(),
            title: format!("Song {id}"),
            artist: Some(artist.into()),
            artist_id: Some(artist.to_lowercase()),
            artists: vec![ArtistRef { id: artist.to_lowercase(), name: artist.into() }],
            album_id: Some(format!("al-{id}")),
            genres: vec![NamedRef { name: genre.into() }],
            ..Default::default()
        }
    }

    fn many(prefix: &str, artists: &[&str], n: usize, genre: &str) -> Vec<Song> {
        (0..n).map(|i| song(&format!("{prefix}{i}"), artists[i % artists.len()], genre)).collect()
    }

    #[test]
    fn hash_matches_the_reference_values() {
        // Pinned values, so a day's order stays the same across builds.
        assert_eq!(hash("ab"), 1_868_774_452);
        assert_eq!(hash(""), 0);
    }

    #[test]
    fn turn_order_is_stable_for_a_turn_and_changes_the_next() {
        let list = many("s", &["A"], 20, "Pop");
        let a = turn_order(100, "k", &list, |s| &s.id);
        assert_eq!(a, turn_order(100, "k", &list, |s| &s.id));
        assert_ne!(a, turn_order(101, "k", &list, |s| &s.id));
    }

    #[test]
    fn mixes_are_due_every_six_hours_and_after_a_cut_short_build() {
        const NOW: i64 = 1_800_000_000;
        let stored = |made_at, complete| StoredMixes { made_at, mixes: Vec::new(), complete, built: Vec::new(), filling: false };
        assert!(mixes_due(None, NOW), "none yet");
        assert!(!mixes_due(Some(&stored(NOW, true)), NOW));
        assert!(!mixes_due(Some(&stored(NOW, true)), NOW + MIX_REFRESH_SECS - 1));
        assert!(mixes_due(Some(&stored(NOW, true)), NOW + MIX_REFRESH_SECS));
        assert!(mixes_due(Some(&stored(NOW, false)), NOW + 60), "a build cut short");
        assert!(mixes_due(Some(&stored(NOW, true)), NOW - 60), "the clock went back");
        let old: StoredMixes = serde_json::from_str(r#"{"day": 20000, "mixes": [], "complete": true}"#).unwrap();
        assert!(mixes_due(Some(&old), NOW));
        assert_eq!(MIX_REFRESH_SECS, 6 * 3600);
        assert_ne!(mix_turn(NOW), mix_turn(NOW + MIX_REFRESH_SECS));
    }

    #[test]
    fn artist_mix_is_a_third_own_starts_with_an_anchor_keeps_the_plan_order_and_caps_others() {
        let anchors = many("a", &["Seed"], 3, "Pop");
        let others = many("x", &["B", "C", "D", "E", "F"], 60, "Pop");
        let mut plan = others.clone();
        plan.extend(many("p", &["Seed"], 20, "Pop"));
        let mix = artist_mix(7, "seed", "Seed", &anchors, &plan).unwrap();
        assert_eq!(mix.id, "artist:seed");
        assert_eq!(mix.songs.len(), MIX_SIZE);
        assert_eq!(mix.songs[0], anchors[7 % 3].id, "this turn's anchor leads");
        assert_eq!(mix.songs.iter().filter(|s| s.starts_with('a') || s.starts_with('p')).count(), 10);
        let picked: Vec<&String> = mix.songs.iter().filter(|s| s.starts_with('x')).collect();
        let order: Vec<&String> = others.iter().map(|s| &s.id).filter(|id| picked.contains(id)).collect();
        assert_eq!(picked, order, "other artists keep the engine's order");
        for a in ["B", "C", "D", "E", "F"] {
            let n = mix.songs.iter().filter(|id| others.iter().any(|s| &s.id == *id && s.artist.as_deref() == Some(a))).count();
            assert!(n <= PER_ARTIST, "{a}: {n}");
        }
    }

    #[test]
    fn artist_mix_needs_other_artists_and_ten_songs() {
        let anchors = many("a", &["Seed"], 3, "Pop");
        // A plan of the artist's own songs only: no similar data anywhere.
        assert!(artist_mix(1, "seed", "Seed", &anchors, &many("p", &["Seed"], 20, "Pop")).is_none());
        // Too few in all.
        assert!(artist_mix(1, "seed", "Seed", &anchors[..1], &many("x", &["B"], 3, "Pop")).is_none());
    }

    #[test]
    fn genre_mix_keeps_the_genre_and_the_plan_order_and_fills_from_it() {
        let seeds = many("s", &["A"], 3, "Jazz");
        let mut plan = many("x", &["B", "C"], 6, "Jazz");
        plan.extend(many("r", &["D"], 6, "Rock"));
        let fill = many("f", &["E", "F", "G", "H"], 30, "Jazz");
        let mix = genre_mix(3, "Jazz", &seeds, &plan, &fill).unwrap();
        assert_eq!(mix.songs.len(), MIX_SIZE);
        assert!(mix.songs[0].starts_with('s'));
        assert!(!mix.songs.iter().any(|s| s.starts_with('r')));
        let from_plan: Vec<&String> = mix.songs.iter().filter(|s| s.starts_with('x')).collect();
        let order: Vec<&String> = plan.iter().map(|s| &s.id).filter(|id| from_plan.contains(id)).collect();
        assert_eq!(from_plan, order);
        assert!(genre_mix(3, "Jazz", &[], &plan, &fill).is_none());
    }

    #[test]
    fn mixes_rank_against_their_own_kind() {
        let m = |id: &str| Mix { id: id.into(), kind: MixKind::Artist, name: id.into(), songs: vec![] };
        let ranked = rank_mixes(vec![(m("a1"), 10.0), (m("a2"), 4.0)], vec![(m("g1"), 300.0), (m("g2"), 240.0)]);
        let ids: Vec<&str> = ranked.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["a1", "g1", "g2", "a2"]);
    }

    #[test]
    fn covers_prefer_albums_earlier_tiles_did_not_use() {
        let m = |id: &str, songs: &[&str]| Mix { id: id.into(), kind: MixKind::Artist, name: id.into(), songs: songs.iter().map(|s| s.to_string()).collect() };
        let album = |s: &str| Some(s[..1].to_string());
        let out = fresh_covers(vec![m("1", &["a1", "b1", "c1", "d1", "e1"]), m("2", &["a2", "b2", "e2", "f2", "g2", "h2"])], album);
        assert_eq!(out[0].songs[..4], ["a1", "b1", "c1", "d1"]);
        assert_eq!(out[1].songs[..4], ["e2", "f2", "g2", "h2"]);
        assert_eq!(out[1].songs.len(), 6);
    }

    #[test]
    fn tile_covers_are_the_first_different_albums() {
        let albums = [Some("a"), None, Some("a"), Some("b"), Some("c"), Some("b"), Some("d"), Some("e")];
        assert_eq!(cover_albums(albums), ["a", "b", "c", "d"]);
        assert_eq!(cover_albums([Some("a"), Some("a")]), ["a"]);
        assert!(cover_albums([None]).is_empty());
    }

    #[test]
    fn round_robin_alternates_and_skips_used() {
        let mut used: HashSet<u32> = [2].into();
        assert_eq!(round_robin(&[vec![1, 2, 3], vec![4, 5]], &mut used, 4), [1, 4, 5, 3]);
        assert!(used.contains(&4));
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_403), (2025, 11, 11));
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }

    #[test]
    fn first_release_prefers_the_original_and_needs_a_day() {
        let d = |y, m, dd| Some(ItemDate { year: Some(y), month: Some(m), day: dd });
        let a = Album { original_release_date: d(1978, 11, Some(10)), release_date: d(2014, 11, Some(4)), ..Default::default() };
        assert_eq!(first_release(&a), Some((1978, 11, 10)));
        let b = Album { original_release_date: d(1978, 11, None), release_date: d(2014, 11, Some(4)), ..Default::default() };
        assert_eq!(first_release(&b), Some((2014, 11, 4)));
        assert_eq!(first_release(&Album::default()), None);
    }
}
