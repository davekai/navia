
use std::collections::HashMap;

use rusqlite::params;

use super::Library;
use super::roundup::{date_of, days_from_civil};
use super::taste::{now_unix, utc_offset};
use crate::error::Result;

pub const TOP_SONGS: usize = 10;
pub const TOP_CARDS: usize = 16;
pub const RANGE_MIN_SONGS: usize = 3;
const DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TopRange {
    Month,
    Year,
    AllTime,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TopList {
    pub songs: Vec<u32>,
    pub albums: Vec<u32>,
    pub artists: Vec<u32>,
}

#[derive(Clone, Copy, Default)]
struct Tally {
    plays: u32,
    latest: i64,
}

impl Library {
    pub fn your_top(&self) -> Result<Vec<(TopRange, TopList)>> {
        self.your_top_at(now_unix(), &utc_offset)
    }

    pub fn your_top_at(&self, now: i64, offset: &dyn Fn(i64) -> i64) -> Result<Vec<(TopRange, TopList)>> {
        let (year, month, _) = date_of(now, offset);
        let from = days_from_civil(year, 1, 1) * DAY - DAY;
        let (mut month_lists, mut year_lists) = (Counts::default(), Counts::default());
        self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT p.played_at, s.rowid, al.rowid, ar.rowid FROM recent_play p JOIN song s ON s.id = p.song_id
                 LEFT JOIN album al ON al.id = s.album_id LEFT JOIN artist ar ON ar.id = coalesce(s.artist_id, al.artist_id)
                 WHERE p.played_at BETWEEN ?1 AND ?2",
            )?;
            let mut rows = st.query(params![from, now])?;
            while let Some(r) = rows.next()? {
                let at: i64 = r.get(0)?;
                let (y, m, _) = date_of(at, offset);
                if y != year {
                    continue;
                }
                let play = (at, r.get::<_, u32>(1)?, r.get::<_, Option<u32>>(2)?, r.get::<_, Option<u32>>(3)?);
                year_lists.add(play);
                if m == month {
                    month_lists.add(play);
                }
            }
            Ok(())
        })?;
        let all_time = self.all_time_top()?;
        Ok([(TopRange::Month, month_lists.list()), (TopRange::Year, year_lists.list()), (TopRange::AllTime, all_time)]
            .into_iter()
            .filter(|(_, list)| list.songs.len() >= RANGE_MIN_SONGS)
            .collect())
    }

    fn all_time_top(&self) -> Result<TopList> {
        self.read(|c| {
            let ids = |sql: &str, limit: usize| -> Result<Vec<u32>> {
                let mut st = c.prepare_cached(sql)?;
                let rows = st.query_map([limit as i64], |r| r.get(0))?;
                Ok(rows.collect::<std::result::Result<_, _>>()?)
            };
            Ok(TopList {
                songs: ids("SELECT rowid FROM song WHERE play_count > 0 ORDER BY play_count DESC, played DESC, rowid LIMIT ?1", TOP_SONGS)?,
                albums: ids(
                    "SELECT al.rowid FROM song s JOIN album al ON al.id = s.album_id WHERE s.play_count > 0
                     GROUP BY al.rowid ORDER BY sum(s.play_count) DESC, max(s.played) DESC, al.rowid LIMIT ?1",
                    TOP_CARDS,
                )?,
                artists: ids(
                    "SELECT ar.rowid FROM song s LEFT JOIN album al ON al.id = s.album_id JOIN artist ar ON ar.id = coalesce(s.artist_id, al.artist_id)
                     WHERE s.play_count > 0 GROUP BY ar.rowid ORDER BY sum(s.play_count) DESC, max(s.played) DESC, ar.rowid LIMIT ?1",
                    TOP_CARDS,
                )?,
            })
        })
    }
}

#[derive(Default)]
struct Counts {
    songs: HashMap<u32, Tally>,
    albums: HashMap<u32, Tally>,
    artists: HashMap<u32, Tally>,
}

impl Counts {
    fn add(&mut self, (at, song, album, artist): (i64, u32, Option<u32>, Option<u32>)) {
        let bump = |map: &mut HashMap<u32, Tally>, key: u32| {
            let t = map.entry(key).or_default();
            t.plays += 1;
            t.latest = t.latest.max(at);
        };
        bump(&mut self.songs, song);
        if let Some(a) = album {
            bump(&mut self.albums, a);
        }
        if let Some(a) = artist {
            bump(&mut self.artists, a);
        }
    }

    fn list(&self) -> TopList {
        TopList { songs: rank(&self.songs, TOP_SONGS), albums: rank(&self.albums, TOP_CARDS), artists: rank(&self.artists, TOP_CARDS) }
    }
}

fn rank(map: &HashMap<u32, Tally>, limit: usize) -> Vec<u32> {
    let mut list: Vec<(u32, Tally)> = map.iter().map(|(k, t)| (*k, *t)).collect();
    list.sort_by(|a, b| b.1.plays.cmp(&a.1.plays).then(b.1.latest.cmp(&a.1.latest)).then(a.0.cmp(&b.0)));
    list.into_iter().take(limit).map(|(k, _)| k).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::native::ScrobbleEntry;
    use crate::client::{Album, Artist, MusicFolder, Song};
    use crate::library::LibraryConfig;

    fn utc(_: i64) -> i64 {
        0
    }

    fn at(y: i32, m: u32, d: u32) -> i64 {
        days_from_civil(y, m, d) * DAY + 12 * 3600
    }

    fn song(id: &str, artist: &str, count: i64) -> Song {
        Song { id: id.into(), title: id.to_uppercase(), artist_id: Some(artist.into()), album_id: Some(format!("al-{artist}")), play_count: Some(count), ..Default::default() }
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

    fn ids(lib: &Library, rows: &[u32]) -> Vec<String> {
        lib.songs_by_rowid(rows).unwrap().into_iter().map(|(_, s)| s.id).collect()
    }

    fn artist_ids(lib: &Library, rows: &[u32]) -> Vec<String> {
        lib.artists_by_rowid(rows).unwrap().into_iter().map(|(_, a)| a.id).collect()
    }

    #[test]
    fn month_year_and_all_time_count_their_own_plays() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("a1", "a", 90), song("a2", "a", 5), song("b1", "b", 40), song("c1", "c", 8), song("old", "o", 200)]);
        let mut plays = vec![("old", at(2025, 12, 31)), ("old", at(2025, 12, 30))];
        for d in 1..=5 {
            plays.push(("a1", at(2026, 3, d)));
        }
        plays.extend([("b1", at(2026, 11, 2)), ("b1", at(2026, 11, 3)), ("a2", at(2026, 11, 4)), ("c1", at(2026, 11, 5)), ("c1", at(2026, 11, 6)), ("c1", at(2026, 11, 7))]);
        history(&lib, &plays);
        let top = lib.your_top_at(at(2026, 11, 20), &utc).unwrap();
        assert_eq!(top.iter().map(|(r, _)| *r).collect::<Vec<_>>(), [TopRange::Month, TopRange::Year, TopRange::AllTime]);
        let (month, year, all) = (&top[0].1, &top[1].1, &top[2].1);
        assert_eq!(ids(&lib, &month.songs), ["c1", "b1", "a2"]);
        assert_eq!(ids(&lib, &year.songs), ["a1", "c1", "b1", "a2"], "last year's plays stay out");
        assert_eq!(ids(&lib, &all.songs), ["old", "a1", "b1", "c1", "a2"]);
        assert_eq!(artist_ids(&lib, &year.artists), ["a", "c", "b"], "an artist adds up its songs");
        assert_eq!(artist_ids(&lib, &month.artists), ["c", "b", "a"]);
        assert_eq!(year.albums.len(), 3);
    }

    #[test]
    fn thin_ranges_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("a1", "a", 4), song("b1", "b", 2), song("c1", "c", 1)]);
        history(&lib, &[("a1", at(2026, 2, 1)), ("b1", at(2026, 2, 2)), ("c1", at(2026, 3, 3)), ("a1", at(2026, 11, 1))]);
        let top = lib.your_top_at(at(2026, 11, 20), &utc).unwrap();
        assert_eq!(top.iter().map(|(r, _)| *r).collect::<Vec<_>>(), [TopRange::Year, TopRange::AllTime], "one song this month");
    }

    #[test]
    fn no_dated_history_leaves_all_time() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("a1", "a", 4), song("b1", "b", 2), song("c1", "c", 1), song("n", "n", 0)]);
        let top = lib.your_top_at(at(2026, 11, 20), &utc).unwrap();
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].0, TopRange::AllTime);
        assert_eq!(ids(&lib, &top[0].1.songs), ["a1", "b1", "c1"], "never-played songs stay out");
    }

    #[test]
    fn nothing_played_offers_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("a1", "a", 0)]);
        assert!(lib.your_top_at(at(2026, 11, 20), &utc).unwrap().is_empty());
    }

    #[test]
    fn local_days_decide_the_month() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir, &[song("a1", "a", 3), song("b1", "b", 3), song("c1", "c", 3)]);
        let late = days_from_civil(2026, 11, 1) * DAY - 1800;
        history(&lib, &[("a1", late), ("b1", late + 60), ("c1", late + 120)]);
        let east = |_: i64| 3600;
        assert_eq!(lib.your_top_at(at(2026, 11, 20), &east).unwrap()[0].0, TopRange::Month);
        assert_eq!(lib.your_top_at(at(2026, 11, 20), &utc).unwrap()[0].0, TopRange::Year);
    }
}
