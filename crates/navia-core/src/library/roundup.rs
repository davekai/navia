
use std::collections::HashMap;

use rusqlite::params;

use super::Library;
use super::for_you::civil;
use super::taste::{now_unix, utc_offset};
use crate::error::Result;

pub const MIN_PLAYS: u32 = 50;
pub const BANNER_FROM_DECEMBER: u32 = 1;
pub const BANNER_UNTIL_JANUARY: u32 = 15;
pub const TOP: usize = 5;
pub const LIST_MIN: usize = 3;
pub const LEAD_MIN_PLAYS: u32 = 3;
pub const MONTH_MIN_PLAYS: u32 = 5;
pub const MONTHS_MIN: usize = 3;
pub const DAY_MIN_PLAYS: u32 = 5;
pub const GENRE_TAGGED_SHARE: f64 = 0.5;
pub const GENRES_MIN: usize = 2;
pub const NEW_ARTISTS_MIN: usize = 3;
pub const STREAK_MIN: u32 = 3;
pub const ISS_ORBIT_MINUTES: f64 = 92.7;
const DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoundupCard {
    Intro,
    Minutes,
    TopArtist,
    TopArtists,
    TopSong,
    TopSongs,
    TopAlbum,
    TopAlbums,
    Months,
    BiggestDay,
    Genres,
    NewArtists,
    Bookends,
    Streak,
    Laps,
    Summary,
}

impl RoundupCard {
    pub fn key(self) -> &'static str {
        match self {
            Self::Intro => "intro",
            Self::Minutes => "minutes",
            Self::TopArtist => "top-artist",
            Self::TopArtists => "top-artists",
            Self::TopSong => "top-song",
            Self::TopSongs => "top-songs",
            Self::TopAlbum => "top-album",
            Self::TopAlbums => "top-albums",
            Self::Months => "months",
            Self::BiggestDay => "biggest-day",
            Self::Genres => "genres",
            Self::NewArtists => "new-artists",
            Self::Bookends => "bookends",
            Self::Streak => "streak",
            Self::Laps => "laps",
            Self::Summary => "summary",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranked {
    pub rowid: u32,
    pub plays: u32,
    pub minutes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthTop {
    pub month: u32,
    pub artist: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BiggestDay {
    pub day: i64,
    pub plays: u32,
    pub minutes: u32,
    pub song: u32,
    pub song_plays: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Streak {
    pub days: u32,
    pub from: i64,
    pub to: i64,
    pub plays: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatedPlay {
    pub song: u32,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenreShare {
    pub name: String,
    pub plays: u32,
    pub share: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Roundup {
    pub year: i32,
    pub complete: bool,
    pub plays: u32,
    pub minutes: u32,
    pub songs: u32,
    pub artists: u32,
    pub top_songs: Vec<Ranked>,
    pub top_artists: Vec<Ranked>,
    pub top_albums: Vec<Ranked>,
    pub months: Vec<MonthTop>,
    pub biggest_day: Option<BiggestDay>,
    pub first: DatedPlay,
    pub last: DatedPlay,
    pub genres: Vec<GenreShare>,
    pub new_artists: u32,
    pub top_new_artists: Vec<Ranked>,
    pub streak: Streak,
    pub active_days: u32,
    pub laps: u32,
    pub top_artist_song: Option<u32>,
    pub top_album_song: Option<u32>,
    pub top_genre_song: Option<u32>,
    pub top_new_artist_song: Option<u32>,
}

impl Roundup {
    pub fn cards(&self) -> Vec<RoundupCard> {
        use RoundupCard::*;
        let lead = |list: &[Ranked]| list.first().is_some_and(|r| r.plays >= LEAD_MIN_PLAYS);
        let list = |list: &[Ranked]| list.len() >= LIST_MIN;
        let mut out = vec![Intro];
        if self.minutes > 0 {
            out.push(Minutes);
        }
        if lead(&self.top_artists) {
            out.push(TopArtist);
        }
        if list(&self.top_artists) {
            out.push(TopArtists);
        }
        if lead(&self.top_songs) {
            out.push(TopSong);
        }
        if list(&self.top_songs) {
            out.push(TopSongs);
        }
        if lead(&self.top_albums) {
            out.push(TopAlbum);
        }
        if list(&self.top_albums) {
            out.push(TopAlbums);
        }
        if self.months.len() >= MONTHS_MIN {
            out.push(Months);
        }
        if self.biggest_day.as_ref().is_some_and(|d| d.plays >= DAY_MIN_PLAYS) {
            out.push(BiggestDay);
        }
        if self.genres.len() >= GENRES_MIN {
            out.push(Genres);
        }
        if self.top_new_artists.len() >= NEW_ARTISTS_MIN {
            out.push(NewArtists);
        }
        if self.first.song != self.last.song {
            out.push(Bookends);
        }
        if self.streak.days >= STREAK_MIN {
            out.push(Streak);
        }
        if self.laps >= 1 {
            out.push(Laps);
        }
        out.push(Summary);
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundupOffer {
    pub year: i32,
    pub banner: bool,
}

pub(super) fn date_of(at: i64, offset: &dyn Fn(i64) -> i64) -> (i32, u32, u32) {
    let (y, m, d) = civil((at + offset(at)).div_euclid(DAY));
    (y as i32, m, d)
}

pub fn parse_date(s: &str) -> Option<(i32, u32, u32)> {
    let mut parts = s.trim().split('-');
    let (y, m, d) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    (parts.next().is_none() && (1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}

impl Library {
    pub fn set_roundup_today(&self, date: Option<(i32, u32, u32)>) {
        *self.inner.roundup_today.lock().unwrap() = date;
    }

    fn roundup_now(&self, offset: &dyn Fn(i64) -> i64) -> i64 {
        match *self.inner.roundup_today.lock().unwrap() {
            Some((y, m, d)) => {
                let noon = days_from_civil(y, m, d) * DAY + 12 * 3600;
                noon - offset(noon)
            }
            None => now_unix(),
        }
    }

    pub fn roundup_offer(&self) -> Result<Option<RoundupOffer>> {
        self.roundup_offer_at(self.roundup_now(&utc_offset), &utc_offset)
    }

    pub fn roundup_offer_at(&self, now: i64, offset: &dyn Fn(i64) -> i64) -> Result<Option<RoundupOffer>> {
        let (y, m, d) = date_of(now, offset);
        let window = if m == 12 && d >= BANNER_FROM_DECEMBER {
            Some(y)
        } else if m == 1 && d <= BANNER_UNTIL_JANUARY {
            Some(y - 1)
        } else {
            None
        };
        if let Some(year) = window {
            return Ok((self.year_plays(year, offset)? >= MIN_PLAYS).then_some(RoundupOffer { year, banner: true }));
        }
        for year in [y, y - 1] {
            if self.year_plays(year, offset)? >= MIN_PLAYS {
                return Ok(Some(RoundupOffer { year, banner: false }));
            }
        }
        Ok(None)
    }

    pub fn roundup_years(&self) -> Result<Vec<i32>> {
        self.roundup_years_at(self.roundup_now(&utc_offset), &utc_offset)
    }

    pub fn roundup_years_at(&self, now: i64, offset: &dyn Fn(i64) -> i64) -> Result<Vec<i32>> {
        let (this, month, day) = date_of(now, offset);
        let open = month == 12 && day >= BANNER_FROM_DECEMBER;
        let counts = self.read(|c| {
            let mut st = c.prepare_cached("SELECT p.played_at FROM recent_play p JOIN song s ON s.id = p.song_id")?;
            let mut rows = st.query([])?;
            let mut n: HashMap<i32, u32> = HashMap::new();
            while let Some(r) = rows.next()? {
                let date = date_of(r.get(0)?, offset);
                if counted(date, date.0) {
                    *n.entry(date.0).or_default() += 1;
                }
            }
            Ok(n)
        })?;
        let mut years: Vec<i32> = counts.into_iter().filter(|(y, n)| *n >= MIN_PLAYS && (*y < this || (*y == this && open))).map(|(y, _)| y).collect();
        years.sort_unstable_by(|a, b| b.cmp(a));
        Ok(years)
    }

    pub fn roundup(&self, year: i32) -> Result<Option<Roundup>> {
        self.roundup_at(year, self.roundup_now(&utc_offset), &utc_offset)
    }

    fn year_plays(&self, year: i32, offset: &dyn Fn(i64) -> i64) -> Result<u32> {
        let (from, to) = rough_bounds(year);
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT p.played_at FROM recent_play p JOIN song s ON s.id = p.song_id WHERE p.played_at BETWEEN ?1 AND ?2")?;
            let mut rows = st.query(params![from, to])?;
            let mut n = 0u32;
            while let Some(r) = rows.next()? {
                if counted(date_of(r.get(0)?, offset), year) {
                    n += 1;
                }
            }
            Ok(n)
        })
    }

    pub fn roundup_at(&self, year: i32, now: i64, offset: &dyn Fn(i64) -> i64) -> Result<Option<Roundup>> {
        let (from, to) = rough_bounds(year);
        let facts = self.read(|c| {
            let mut plays = Vec::new();
            let mut st = c.prepare_cached(
                "SELECT p.played_at, s.rowid, coalesce(s.duration, 0), al.rowid, ar.rowid FROM recent_play p JOIN song s ON s.id = p.song_id
                 LEFT JOIN album al ON al.id = s.album_id LEFT JOIN artist ar ON ar.id = coalesce(s.artist_id, al.artist_id)
                 WHERE p.played_at BETWEEN ?1 AND ?2 ORDER BY p.played_at, p.id",
            )?;
            let mut rows = st.query(params![from, to])?;
            while let Some(r) = rows.next()? {
                let at: i64 = r.get(0)?;
                let date = date_of(at, offset);
                if counted(date, year) {
                    plays.push(Play { at, month: date.1, day: (at + offset(at)).div_euclid(DAY), song: r.get(1)?, seconds: r.get::<_, i64>(2)?.max(0), album: r.get(3)?, artist: r.get(4)? });
                }
            }
            if plays.len() < MIN_PLAYS as usize {
                return Ok(None);
            }
            let mut genres: HashMap<u32, Vec<String>> = HashMap::new();
            {
                let mut st = c.prepare_cached("SELECT json_extract(data, '$.genres'), json_extract(data, '$.genre') FROM song WHERE rowid = ?1")?;
                for p in &plays {
                    if genres.contains_key(&p.song) {
                        continue;
                    }
                    let (list, single): (Option<String>, Option<String>) = st.query_row([p.song], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    genres.insert(p.song, song_genres(list.as_deref(), single.as_deref()));
                }
            }
            let mut all_time: HashMap<u32, i64> = HashMap::new();
            {
                let mut st = c.prepare_cached(
                    "SELECT ar.rowid, sum(s.play_count) FROM song s LEFT JOIN album al ON al.id = s.album_id
                     JOIN artist ar ON ar.id = coalesce(s.artist_id, al.artist_id) WHERE s.play_count > 0 GROUP BY ar.rowid",
                )?;
                let mut rows = st.query([])?;
                while let Some(r) = rows.next()? {
                    all_time.insert(r.get(0)?, r.get(1)?);
                }
            }
            let mut since: HashMap<u32, i64> = HashMap::new();
            let mut before: HashMap<u32, i64> = HashMap::new();
            {
                let mut st = c.prepare_cached(
                    "SELECT p.played_at, ar.rowid FROM recent_play p JOIN song s ON s.id = p.song_id LEFT JOIN album al ON al.id = s.album_id
                     JOIN artist ar ON ar.id = coalesce(s.artist_id, al.artist_id)",
                )?;
                let mut rows = st.query([])?;
                while let Some(r) = rows.next()? {
                    let at: i64 = r.get(0)?;
                    let artist: u32 = r.get(1)?;
                    if date_of(at, offset).0 >= year {
                        *since.entry(artist).or_default() += 1;
                    } else {
                        *before.entry(artist).or_default() += 1;
                    }
                }
            }
            Ok(Some((plays, genres, all_time, since, before)))
        })?;
        let Some((plays, genres, all_time, since, before)) = facts else { return Ok(None) };
        let new = |artist: u32| !before.contains_key(&artist) && all_time.get(&artist).copied().unwrap_or(0) <= since.get(&artist).copied().unwrap_or(0);
        let (y, m, _) = date_of(now, offset);
        Ok(Some(build(year, y > year || (y == year && m > LAST_MONTH), &plays, &genres, new)))
    }
}

struct Play {
    at: i64,
    month: u32,
    day: i64,
    song: u32,
    seconds: i64,
    album: Option<u32>,
    artist: Option<u32>,
}

/// a roundup counts january 1 to the end of this month, local time, so it is final on december 1.
const LAST_MONTH: u32 = 11;

fn counted((y, m, _): (i32, u32, u32), year: i32) -> bool {
    y == year && m <= LAST_MONTH
}

/// a day of slack each side for any local offset.
fn rough_bounds(year: i32) -> (i64, i64) {
    (days_from_civil(year, 1, 1) * DAY - DAY, days_from_civil(year, LAST_MONTH + 1, 1) * DAY + DAY)
}

pub(super) fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn song_genres(list: Option<&str>, single: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = list
        .and_then(|l| serde_json::from_str::<Vec<serde_json::Value>>(l).ok())
        .unwrap_or_default()
        .iter()
        .filter_map(|g| g.get("name").and_then(|n| n.as_str()).map(|n| n.trim().to_string()))
        .filter(|n| !n.is_empty())
        .collect();
    if out.is_empty()
        && let Some(g) = single.map(str::trim).filter(|g| !g.is_empty())
    {
        out.push(g.to_string());
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|g| seen.insert(g.clone()));
    out
}

#[derive(Default)]
struct Tally {
    plays: u32,
    seconds: i64,
    first: i64,
}

fn rank(map: &HashMap<u32, Tally>, n: usize) -> Vec<Ranked> {
    let mut list: Vec<(&u32, &Tally)> = map.iter().collect();
    list.sort_by(|a, b| b.1.plays.cmp(&a.1.plays).then(a.1.first.cmp(&b.1.first)).then(a.0.cmp(b.0)));
    list.into_iter().take(n).map(|(r, t)| Ranked { rowid: *r, plays: t.plays, minutes: (t.seconds / 60) as u32 }).collect()
}

fn add(map: &mut HashMap<u32, Tally>, key: u32, p: &Play) {
    let t = map.entry(key).or_insert_with(|| Tally { first: p.at, ..Tally::default() });
    t.plays += 1;
    t.seconds += p.seconds;
}

fn top_song(plays: &[Play], keep: impl Fn(&Play) -> bool) -> Option<u32> {
    let mut by: HashMap<u32, Tally> = HashMap::new();
    for p in plays.iter().filter(|p| keep(p)) {
        add(&mut by, p.song, p);
    }
    rank(&by, 1).pop().map(|r| r.rowid)
}

fn build(year: i32, complete: bool, plays: &[Play], genres: &HashMap<u32, Vec<String>>, new: impl Fn(u32) -> bool) -> Roundup {
    let (mut songs, mut artists, mut albums) = (HashMap::new(), HashMap::new(), HashMap::new());
    let mut months: HashMap<u32, (u32, HashMap<u32, Tally>)> = HashMap::new();
    let mut days: HashMap<i64, (u32, i64, HashMap<u32, Tally>)> = HashMap::new();
    let mut tagged: HashMap<&str, (u32, i64)> = HashMap::new();
    let mut tagged_plays = 0u32;
    for p in plays {
        add(&mut songs, p.song, p);
        if let Some(a) = p.album {
            add(&mut albums, a, p);
        }
        let month = months.entry(p.month).or_default();
        month.0 += 1;
        if let Some(a) = p.artist {
            add(&mut artists, a, p);
            add(&mut month.1, a, p);
        }
        let day = days.entry(p.day).or_default();
        day.0 += 1;
        day.1 += p.seconds;
        add(&mut day.2, p.song, p);
        let names = genres.get(&p.song).map(Vec::as_slice).unwrap_or_default();
        if !names.is_empty() {
            tagged_plays += 1;
        }
        for g in names {
            let e = tagged.entry(g.as_str()).or_insert((0, p.at));
            e.0 += 1;
        }
    }
    let total = plays.len() as u32;
    let mut month_list: Vec<MonthTop> = months
        .iter()
        .filter(|(_, (n, _))| *n >= MONTH_MIN_PLAYS)
        .filter_map(|(m, (_, by))| rank(by, 1).pop().map(|top| MonthTop { month: *m, artist: top.rowid }))
        .collect();
    month_list.sort_by_key(|m| m.month);
    let biggest_day = days
        .iter()
        .max_by(|a, b| a.1.0.cmp(&b.1.0).then(b.0.cmp(a.0)))
        .and_then(|(day, (n, secs, by))| rank(by, 1).pop().map(|top| BiggestDay { day: *day, plays: *n, minutes: (*secs / 60) as u32, song: top.rowid, song_plays: top.plays }));
    let genre_list = if f64::from(tagged_plays) >= f64::from(total) * GENRE_TAGGED_SHARE {
        let mut list: Vec<(&str, (u32, i64))> = tagged.into_iter().collect();
        list.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.1.1.cmp(&b.1.1)).then(a.0.cmp(b.0)));
        list.into_iter().take(TOP).map(|(name, (n, _))| GenreShare { name: name.to_string(), plays: n, share: f64::from(n) / f64::from(total) }).collect()
    } else {
        Vec::new()
    };
    let new_map: HashMap<u32, Tally> = artists.iter().filter(|(a, _)| new(**a)).map(|(a, t)| (*a, Tally { plays: t.plays, seconds: t.seconds, first: t.first })).collect();
    let mut day_list: Vec<(i64, u32)> = days.iter().map(|(d, (n, _, _))| (*d, *n)).collect();
    day_list.sort_by_key(|d| d.0);
    let mut streak = Streak { days: 0, from: 0, to: 0, plays: 0 };
    let mut run = Streak { days: 0, from: 0, to: 0, plays: 0 };
    for (day, n) in &day_list {
        run = if run.days > 0 && *day == run.to + 1 { Streak { days: run.days + 1, to: *day, plays: run.plays + n, ..run } } else { Streak { days: 1, from: *day, to: *day, plays: *n } };
        if run.days > streak.days {
            streak = run.clone();
        }
    }
    let minutes = (plays.iter().map(|p| p.seconds).sum::<i64>() / 60) as u32;
    let top_artists = rank(&artists, TOP);
    let top_albums = rank(&albums, TOP);
    let top_new_artists = rank(&new_map, TOP);
    let by_artist = |lead: Option<&Ranked>| lead.and_then(|a| top_song(plays, |p| p.artist == Some(a.rowid)));
    let top_artist_song = by_artist(top_artists.first());
    let top_new_artist_song = by_artist(top_new_artists.first());
    let top_album_song = top_albums.first().and_then(|a| top_song(plays, |p| p.album == Some(a.rowid)));
    let top_genre_song = genre_list.first().and_then(|g| top_song(plays, |p| genres.get(&p.song).is_some_and(|list| list.contains(&g.name))));
    let first = plays.first().expect("a year has plays");
    let last = plays.last().expect("a year has plays");
    Roundup {
        year,
        complete,
        plays: total,
        minutes,
        songs: songs.len() as u32,
        artists: artists.len() as u32,
        top_songs: rank(&songs, TOP),
        top_artists,
        top_albums,
        months: month_list,
        biggest_day,
        first: DatedPlay { song: first.song, at: first.at },
        last: DatedPlay { song: last.song, at: last.at },
        genres: genre_list,
        new_artists: new_map.len() as u32,
        top_new_artists,
        streak,
        active_days: day_list.len() as u32,
        laps: (f64::from(minutes) / ISS_ORBIT_MINUTES).floor() as u32,
        top_artist_song,
        top_album_song,
        top_genre_song,
        top_new_artist_song,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::native::ScrobbleEntry;
    use crate::client::{Album, Artist, MusicFolder, NamedRef, Song};
    use crate::library::LibraryConfig;

    fn utc(_: i64) -> i64 {
        0
    }

    fn at(y: i32, m: u32, d: u32) -> i64 {
        days_from_civil(y, m, d) * DAY + 12 * 3600
    }

    fn song(id: &str, artist: &str, count: i64, genre: Option<&str>) -> Song {
        Song {
            id: id.into(),
            title: id.to_uppercase(),
            artist_id: Some(artist.into()),
            album_id: Some(format!("al-{artist}")),
            duration: Some(200),
            play_count: Some(count),
            genres: genre.map(|g| vec![NamedRef { name: g.into() }]).unwrap_or_default(),
            ..Default::default()
        }
    }

    fn library(dir: &tempfile::TempDir, songs: &[Song]) -> Library {
        let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cur = lib.begin_sync("1", None, false).unwrap();
        let mut names: Vec<&str> = songs.iter().filter_map(|s| s.artist_id.as_deref()).collect();
        names.sort();
        names.dedup();
        let artists: Vec<Artist> = names.iter().map(|a| Artist { id: (*a).into(), name: a.to_uppercase(), ..Default::default() }).collect();
        lib.apply_artists("1", &cur, artists.len() as u32, &artists).unwrap();
        let albums: Vec<Album> =
            names.iter().map(|a| Album { id: format!("al-{a}"), name: format!("al-{a}"), artist: Some((*a).into()), artist_id: Some((*a).into()), ..Default::default() }).collect();
        lib.apply_albums("1", &cur, albums.len() as u32, &albums).unwrap();
        lib.apply_songs("1", &cur, songs.len() as u32, songs).unwrap();
        lib
    }

    fn history(lib: &Library, plays: &[(&str, i64)]) {
        let entries: Vec<ScrobbleEntry> = plays.iter().enumerate().map(|(i, (s, t))| ScrobbleEntry { id: i as i64 + 1, song_id: (*s).into(), played_at: *t }).collect();
        lib.replace_recent_plays(&entries).unwrap();
    }

    fn rowid(lib: &Library, id: &str) -> u32 {
        lib.song_rowids(&[id.to_string()]).unwrap()[0]
    }

    fn artist_name(lib: &Library, rowid: u32) -> String {
        lib.artists_by_rowid(&[rowid]).unwrap()[0].1.id.clone()
    }

    fn busy_year(dir: &tempfile::TempDir) -> Library {
        let songs = [
            song("a1", "a", 60, Some("Rock")),
            song("a2", "a", 20, Some("Rock")),
            song("b1", "b", 30, Some("Pop")),
            song("c1", "c", 6, Some("Jazz")),
            song("d1", "d", 3, None),
            song("e1", "e", 2, Some("Pop")),
            song("old", "o", 5, Some("Rock")),
        ];
        let lib = library(dir, &songs);
        let mut plays = vec![("old", at(2025, 6, 1)), ("old", at(2025, 7, 1))];
        for m in 1..=11 {
            for d in 0..4 {
                plays.push(("a1", at(2026, m, 2 + d)));
            }
            plays.push(("b1", at(2026, m, 10)));
            plays.push(("b1", at(2026, m, 11)));
        }
        for i in 0..6 {
            plays.push(("c1", at(2026, 3, 20) + i * 60));
        }
        plays.extend([("d1", at(2026, 4, 1)), ("d1", at(2026, 4, 2)), ("d1", at(2026, 4, 3)), ("e1", at(2026, 5, 1)), ("e1", at(2026, 5, 2))]);
        plays.extend([("a2", at(2026, 9, 1)), ("a2", at(2026, 9, 2)), ("old", at(2026, 10, 1))]);
        plays.sort_by_key(|p| p.1);
        history(&lib, &plays);
        lib
    }

    #[test]
    fn civil_round_trip() {
        for days in [-1000, 0, 365, 20_000, 20_454, 30_000] {
            let (y, m, d) = civil(days);
            assert_eq!(days_from_civil(y as i32, m, d), days);
        }
    }

    #[test]
    fn a_busy_year_has_every_card() {
        let dir = tempfile::tempdir().unwrap();
        let lib = busy_year(&dir);
        let r = lib.roundup_at(2026, at(2026, 11, 25), &utc).unwrap().unwrap();
        assert_eq!(r.year, 2026);
        assert!(!r.complete);
        assert_eq!(r.plays, 44 + 22 + 6 + 3 + 2 + 3);
        assert_eq!(r.minutes, r.plays * 200 / 60);
        assert_eq!(r.top_songs[0].rowid, rowid(&lib, "a1"));
        assert_eq!(r.top_songs[0].plays, 44);
        assert_eq!(artist_name(&lib, r.top_artists[0].rowid), "a");
        assert_eq!(r.top_artists[0].plays, 46);
        assert_eq!(r.top_albums.len(), 5);
        assert_eq!(r.top_albums[0].plays, 46);
        assert_eq!(artist_name(&lib, r.months[2].artist), "c", "march belongs to the burst of six");
        assert_eq!(r.months.len(), 11);
        let day = r.biggest_day.clone().unwrap();
        assert_eq!((day.plays, day.song), (6, rowid(&lib, "c1")));
        assert_eq!(r.first.song, rowid(&lib, "a1"));
        assert_eq!(r.last.song, rowid(&lib, "b1"));
        assert_eq!(r.genres[0].name, "Rock");
        let new: Vec<String> = r.top_new_artists.iter().map(|a| artist_name(&lib, a.rowid)).collect();
        assert_eq!(new, ["c", "d", "e"]);
        assert_eq!(r.top_artist_song, Some(rowid(&lib, "a1")));
        assert_eq!(r.top_album_song, Some(rowid(&lib, "a1")));
        assert_eq!(r.top_genre_song, Some(rowid(&lib, "a1")));
        assert_eq!(r.top_new_artist_song, Some(rowid(&lib, "c1")));
        use RoundupCard::*;
        assert_eq!(r.cards(), [Intro, Minutes, TopArtist, TopArtists, TopSong, TopSongs, TopAlbum, TopAlbums, Months, BiggestDay, Genres, NewArtists, Bookends, Streak, Laps, Summary]);
        assert_eq!(r.streak, super::Streak { days: 5, from: days_from_civil(2026, 4, 1), to: days_from_civil(2026, 4, 5), plays: 7 });
        assert_eq!(r.laps, (f64::from(r.minutes) / ISS_ORBIT_MINUTES).floor() as u32);
    }

    #[test]
    fn a_thin_year_has_no_roundup() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("x", "x", 49, None)]);
        let plays: Vec<(&str, i64)> = (0..49).map(|i| ("x", at(2026, 2, 1) + i * 3600)).collect();
        history(&lib, &plays);
        assert_eq!(lib.roundup_at(2026, at(2026, 12, 5), &utc).unwrap(), None);
        assert_eq!(lib.roundup_offer_at(at(2026, 12, 5), &utc).unwrap(), None);
    }

    #[test]
    fn one_song_on_repeat_keeps_only_the_cards_it_backs() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("x", "x", 60, None)]);
        let plays: Vec<(&str, i64)> = (0..60).map(|i| ("x", at(2026, 2, 1) + i * 4 * DAY)).collect();
        history(&lib, &plays);
        let r = lib.roundup_at(2026, at(2026, 12, 5), &utc).unwrap().unwrap();
        use RoundupCard::*;
        assert_eq!(r.cards(), [Intro, Minutes, TopArtist, TopSong, TopAlbum, Months, Laps, Summary]);
        assert_eq!((r.streak.days, r.active_days, r.laps), (1, 60, 2));
        assert_eq!(r.new_artists, 1);
    }

    #[test]
    fn songs_without_lengths_leave_out_the_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[Song { duration: None, ..song("x", "x", 60, None) }]);
        let plays: Vec<(&str, i64)> = (0..60).map(|i| ("x", at(2026, 2, 1) + i * 4 * DAY)).collect();
        history(&lib, &plays);
        let r = lib.roundup_at(2026, at(2026, 12, 5), &utc).unwrap().unwrap();
        assert_eq!(r.minutes, 0);
        assert!(!r.cards().iter().any(|c| matches!(c, RoundupCard::Minutes | RoundupCard::Laps)), "{:?}", r.cards());
    }

    #[test]
    fn the_offer_follows_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let lib = busy_year(&dir);
        assert_eq!(lib.roundup_offer_at(at(2026, 12, 1), &utc).unwrap(), Some(RoundupOffer { year: 2026, banner: true }));
        assert_eq!(lib.roundup_offer_at(at(2027, 1, 15), &utc).unwrap(), Some(RoundupOffer { year: 2026, banner: true }));
        assert_eq!(lib.roundup_offer_at(at(2027, 1, 16), &utc).unwrap(), Some(RoundupOffer { year: 2026, banner: false }));
        assert_eq!(lib.roundup_offer_at(at(2026, 11, 30), &utc).unwrap(), Some(RoundupOffer { year: 2026, banner: false }));
        let done = lib.roundup_at(2026, at(2027, 1, 2), &utc).unwrap().unwrap();
        assert!(done.complete);
    }

    #[test]
    fn plays_count_on_their_local_day() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("x", "x", 60, None)]);
        let edge = days_from_civil(2026, 11, 30) * DAY + 23 * 3600;
        let mut plays: Vec<(&str, i64)> = (0..60).map(|i| ("x", edge - i * 60)).collect();
        plays.reverse();
        plays.push(("x", at(2026, 12, 1)));
        history(&lib, &plays);
        assert_eq!(lib.roundup_at(2026, at(2026, 12, 5), &utc).unwrap().map(|r| r.plays), Some(60), "december's play is left out");
        let east = |_: i64| 2 * 3600;
        assert!(lib.roundup_at(2026, at(2026, 12, 5), &east).unwrap().is_none(), "the last 59 minutes fall on december 1");
    }

    #[test]
    fn genres_need_enough_tagged_plays() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("t", "t", 20, Some("Rock")), song("u", "u", 40, None)]);
        let mut plays: Vec<(&str, i64)> = (0..20).map(|i| ("t", at(2026, 3, 1) + i * DAY)).collect();
        plays.extend((0..40).map(|i| ("u", at(2026, 5, 1) + i * DAY)));
        history(&lib, &plays);
        assert!(lib.roundup_at(2026, at(2026, 12, 5), &utc).unwrap().unwrap().genres.is_empty());
    }

    #[test]
    fn the_streak_is_the_longest_run_of_days() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("x", "x", 60, None)]);
        let mut plays: Vec<(&str, i64)> = (0..3).flat_map(|d| [("x", at(2026, 3, 1 + d)), ("x", at(2026, 3, 1 + d) + 60)]).collect();
        plays.extend((0..5).map(|d| ("x", at(2026, 3, 10 + d))));
        plays.extend((0..49).map(|i| ("x", at(2026, 6, 1) + i * 60)));
        history(&lib, &plays);
        let r = lib.roundup_at(2026, at(2026, 12, 5), &utc).unwrap().unwrap();
        assert_eq!(r.streak, super::Streak { days: 5, from: days_from_civil(2026, 3, 10), to: days_from_civil(2026, 3, 14), plays: 5 });
        assert_eq!(r.active_days, 3 + 5 + 1);
        assert_eq!(r.laps, 2);
        assert!(r.cards().contains(&RoundupCard::Streak));
    }

    #[test]
    fn the_years_are_the_full_ones_and_this_one_from_december() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("x", "x", 200, None)]);
        let mut plays: Vec<(&str, i64)> = (0..60).map(|i| ("x", at(2024, 3, 1) + i * 3600)).collect();
        plays.extend((0..10).map(|i| ("x", at(2025, 3, 1) + i * 3600)));
        plays.extend((0..60).map(|i| ("x", at(2026, 3, 1) + i * 3600)));
        history(&lib, &plays);
        assert_eq!(lib.roundup_years_at(at(2026, 11, 30), &utc).unwrap(), [2024], "this year waits for December; 2025 is too thin");
        assert_eq!(lib.roundup_years_at(at(2026, 12, 1), &utc).unwrap(), [2026, 2024]);
        assert_eq!(lib.roundup_years_at(at(2027, 2, 1), &utc).unwrap(), [2026, 2024]);
    }

    #[test]
    fn the_stand_in_date_moves_the_offer_and_the_years() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("x", "x", 60, None)]);
        let plays: Vec<(&str, i64)> = (0..60).map(|i| ("x", at(2026, 6, 1) + i * 3600)).collect();
        history(&lib, &plays);
        assert_eq!(parse_date("2026-12-05"), Some((2026, 12, 5)));
        assert_eq!(parse_date("2026-13-05"), None);
        lib.set_roundup_today(parse_date("2026-11-30"));
        assert!(lib.roundup_years_at(lib.roundup_now(&utc), &utc).unwrap().is_empty());
        lib.set_roundup_today(parse_date("2026-12-05"));
        let now = lib.roundup_now(&utc);
        assert_eq!(lib.roundup_years_at(now, &utc).unwrap(), [2026]);
        assert_eq!(lib.roundup_offer_at(now, &utc).unwrap(), Some(RoundupOffer { year: 2026, banner: true }));
        lib.set_roundup_today(None);
        assert!((lib.roundup_now(&utc) - now_unix()).abs() < 5, "back on the real clock");
    }

    #[test]
    fn genres_read_both_tag_forms() {
        assert_eq!(song_genres(Some(r#"[{"name":"Rock"},{"name":" Pop "}]"#), Some("Rock")), ["Rock", "Pop"]);
        assert_eq!(song_genres(Some("[]"), Some("Jazz")), ["Jazz"]);
        assert!(song_genres(None, Some("  ")).is_empty());
    }
}
