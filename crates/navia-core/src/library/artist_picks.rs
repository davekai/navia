
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::taste::now_unix;
use super::{Library, PERFORMER_SQL};
use crate::client::Artist;
use crate::deezer::Deezer;
use crate::error::Result;

pub const THIN_DAYS: i64 = 183;
pub const THIN_SONGS: i64 = 25;
pub const THIN_ARTISTS: i64 = 5;
pub const LATER_SECS: i64 = 7 * DAY;
pub const OFFER_GENRES: usize = 8;
pub const RANKED_PER_GENRE: usize = 8;
const WARM_TIME: std::time::Duration = std::time::Duration::from_secs(60);
pub const FORCE_ENV: &str = "NAVIA_FORCE_ARTIST_PICKS";
const DAY: i64 = 86_400;
const META_PICKS: &str = "artist_picks";
const META_LATER: &str = "artist_picks_later";
/// the server's stand-in for a missing artist.
const UNKNOWN_ARTIST: &str = "[unknown artist]";

#[derive(Default, Deserialize, Serialize)]
struct Stored {
    ids: Vec<String>,
    at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Offered {
    pub rowid: u32,
    pub name: String,
    pub size: u64,
    pub genre: String,
}

impl Library {
    pub fn thin_history_at(&self, now: i64) -> Result<bool> {
        let (songs, artists): (i64, i64) = self.read(|c| {
            Ok(c.query_row(
                "SELECT count(*), count(DISTINCT coalesce(s.artist_id, al.artist_id)) FROM song s LEFT JOIN album al ON al.id = s.album_id
                 WHERE s.played IS NOT NULL AND unixepoch(s.played) >= ?1",
                [now - THIN_DAYS * DAY],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        Ok(songs < THIN_SONGS || artists < THIN_ARTISTS)
    }

    pub fn artist_picks(&self) -> Result<Vec<String>> {
        Ok(self.meta(META_PICKS)?.and_then(|v| serde_json::from_str::<Stored>(&v).ok()).map(|s| s.ids).unwrap_or_default())
    }

    pub fn save_artist_picks(&self, ids: &[String]) -> Result<()> {
        self.save_artist_picks_at(ids, now_unix())
    }

    pub fn save_artist_picks_at(&self, ids: &[String], now: i64) -> Result<()> {
        let mut seen = HashSet::new();
        let ids: Vec<String> = ids.iter().filter(|i| !i.is_empty() && seen.insert(i.as_str())).cloned().collect();
        if ids.is_empty() {
            return Ok(());
        }
        let json = serde_json::to_string(&Stored { ids, at: now }).unwrap_or_default();
        self.set_meta(META_PICKS, Some(&json))?;
        self.remake_mixes()
    }

    pub fn artist_picks_later(&self) -> Result<()> {
        self.artist_picks_later_at(now_unix())
    }

    pub fn artist_picks_later_at(&self, now: i64) -> Result<()> {
        self.set_meta(META_LATER, Some(&(now + LATER_SECS).to_string()))
    }

    pub fn artist_picks_offered(&self) -> Result<bool> {
        self.artist_picks_offered_at(now_unix())
    }

    pub fn artist_picks_offered_at(&self, now: i64) -> Result<bool> {
        if forced() {
            return self.read(|c| Ok(c.query_row(&format!("SELECT EXISTS (SELECT 1 FROM artist a WHERE {PERFORMER_SQL})"), [], |r| r.get(0))?));
        }
        if !self.artist_picks()?.is_empty() {
            return Ok(false);
        }
        let later: i64 = self.meta(META_LATER)?.and_then(|v| v.parse().ok()).unwrap_or(i64::MIN);
        if now < later {
            return Ok(false);
        }
        let any: bool = self.read(|c| Ok(c.query_row(&format!("SELECT EXISTS (SELECT 1 FROM artist a WHERE {PERFORMER_SQL})"), [], |r| r.get(0))?))?;
        Ok(any && self.thin_history_at(now)?)
    }

    pub fn seed_artists(&self) -> Result<Vec<String>> {
        self.seed_artists_at(now_unix())
    }

    pub fn seed_artists_at(&self, now: i64) -> Result<Vec<String>> {
        let picks = self.artist_picks()?;
        if picks.is_empty() || !self.thin_history_at(now)? {
            return Ok(Vec::new());
        }
        let known: HashSet<String> = self.read(|c| {
            let mut st = c.prepare_cached("SELECT 1 FROM artist WHERE id = ?1")?;
            let mut out = HashSet::new();
            for id in &picks {
                if st.exists([id])? {
                    out.insert(id.clone());
                }
            }
            Ok(out)
        })?;
        Ok(picks.into_iter().filter(|id| known.contains(id)).collect())
    }

    pub fn offered_artists(&self) -> Result<Vec<Offered>> {
        self.read(|c| {
            let mut albums: HashMap<String, u64> = HashMap::new();
            let mut st = c.prepare_cached("SELECT artist_id, count(*) FROM album WHERE artist_id IS NOT NULL GROUP BY artist_id")?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                albums.insert(r.get(0)?, r.get::<_, i64>(1)?.max(0) as u64);
            }
            let mut songs: HashMap<String, (u64, String, u64)> = HashMap::new();
            let mut st = c.prepare_cached(
                "SELECT artist_id, coalesce(json_extract(data, '$.genre'), json_extract(data, '$.genres[0].name'), '') AS g, count(*)
                 FROM song WHERE artist_id IS NOT NULL GROUP BY artist_id, g",
            )?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                let (id, genre, n): (String, String, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
                let n = n.max(0) as u64;
                let e = songs.entry(id).or_insert((0, String::new(), 0));
                e.0 += n;
                let genre = genre.trim().to_string();
                if !genre.is_empty() && (n > e.2 || n == e.2 && genre < e.1) {
                    (e.1, e.2) = (genre, n);
                }
            }
            let mut st = c.prepare_cached(&format!("SELECT a.rowid, a.id, a.name FROM artist a WHERE {PERFORMER_SQL}"))?;
            let mut rows = st.query([])?;
            let mut out = Vec::new();
            while let Some(r) = rows.next()? {
                let (rowid, id, name): (i64, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
                if crate::library::discography::is_various_artists(&name) || name.trim().eq_ignore_ascii_case(UNKNOWN_ARTIST) {
                    continue;
                }
                let (n, genre, _) = songs.remove(&id).unwrap_or_default();
                let size = n + albums.get(&id).copied().unwrap_or(0);
                if size > 0 {
                    out.push(Offered { rowid: rowid as u32, name, size, genre });
                }
            }
            Ok(out)
        })
    }

    pub fn artist_offer(&self, popularity: bool) -> Result<std::sync::Arc<Vec<u32>>> {
        let version = self.version();
        if let Some((_, _, kept)) = self.inner.artist_offer.lock().expect("artist offer").as_ref().filter(|(v, p, _)| *v == version && *p == popularity) {
            return Ok(kept.clone());
        }
        let artists = self.offered_artists()?;
        let order = std::sync::Arc::new(if popularity { offer_order(artists, &|a| crate::engine::deezer_src::kept_fans(self, &a.name)) } else { offer_order(artists, &|_| None) });
        *self.inner.artist_offer.lock().expect("artist offer") = Some((version, popularity, order.clone()));
        Ok(order)
    }

    pub fn artist_offer_page(&self, popularity: bool, offset: usize, limit: usize) -> Result<Vec<(u32, Artist)>> {
        let rows: Vec<u32> = self.artist_offer(popularity)?.iter().skip(offset).take(limit).copied().collect();
        self.artists_by_rowid(&rows)
    }
}

fn forced() -> bool {
    crate::connect::developer_override() && std::env::var(FORCE_ENV).is_ok_and(|v| v.trim() == "1")
}

fn genre_key(genre: &str) -> String {
    genre.trim().to_lowercase()
}

pub fn offer_order(artists: Vec<Offered>, fans: &dyn Fn(&Offered) -> Option<u64>) -> Vec<u32> {
    let mut totals: HashMap<String, u64> = HashMap::new();
    for a in artists.iter().filter(|a| !a.genre.is_empty()) {
        *totals.entry(genre_key(&a.genre)).or_default() += a.size;
    }
    let mut genres: Vec<(String, u64)> = totals.into_iter().collect();
    genres.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    genres.truncate(OFFER_GENRES);
    let place: HashMap<String, usize> = genres.iter().enumerate().map(|(i, (g, _))| (g.clone(), i)).collect();
    let mut buckets: Vec<Vec<Offered>> = vec![Vec::new(); genres.len() + 1];
    for a in artists {
        let i = place.get(&genre_key(&a.genre)).copied().unwrap_or(genres.len());
        buckets[i].push(a);
    }
    for bucket in &mut buckets {
        bucket.sort_by(|a, b| b.size.cmp(&a.size).then(crate::library::text::sort_key(&a.name).cmp(&crate::library::text::sort_key(&b.name))).then(a.rowid.cmp(&b.rowid)));
        let head = bucket.len().min(RANKED_PER_GENRE);
        let known: Option<Vec<u64>> = bucket[..head].iter().map(fans).collect();
        if let Some(known) = known {
            let mut ranked: Vec<(u64, Offered)> = known.into_iter().zip(bucket.drain(..head)).collect();
            ranked.sort_by(|a, b| b.0.cmp(&a.0));
            bucket.splice(0..0, ranked.into_iter().map(|(_, a)| a));
        }
    }
    let mut out = Vec::new();
    let longest = buckets.iter().map(Vec::len).max().unwrap_or(0);
    for i in 0..longest {
        out.extend(buckets.iter().filter_map(|b| b.get(i)).map(|a| a.rowid));
    }
    out
}

pub async fn warm_artist_offer(library: &Library, deezer: &Deezer) -> bool {
    if !crate::deezer::gate(library).is_open() || !library.artist_picks_offered().unwrap_or(false) {
        return false;
    }
    let Ok(artists) = library.offered_artists() else { return false };
    let mut by_genre: HashMap<String, Vec<Offered>> = HashMap::new();
    let mut totals: HashMap<String, u64> = HashMap::new();
    for a in artists {
        let g = genre_key(&a.genre);
        *totals.entry(g.clone()).or_default() += a.size;
        by_genre.entry(g).or_default().push(a);
    }
    let mut top: Vec<(String, u64)> = totals.into_iter().filter(|(g, _)| !g.is_empty()).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top.truncate(OFFER_GENRES);
    let tops: HashSet<&str> = top.iter().map(|(g, _)| g.as_str()).collect();
    let mut others: Vec<Offered> = Vec::new();
    let mut pool: Vec<Offered> = Vec::new();
    for (g, list) in by_genre {
        if tops.contains(g.as_str()) {
            pool.extend(biggest(list));
        } else {
            others.extend(list);
        }
    }
    pool.extend(biggest(others));
    let deadline = Instant::now() + WARM_TIME;
    let mut learned = false;
    for a in pool {
        if Instant::now() >= deadline {
            break;
        }
        if crate::engine::deezer_src::kept_fans(library, &a.name).is_some() {
            continue;
        }
        learned |= crate::engine::deezer_src::fans(library, deezer, &a.name, deadline).await.is_some();
    }
    learned
}

fn biggest(mut list: Vec<Offered>) -> Vec<Offered> {
    list.sort_by(|a, b| b.size.cmp(&a.size).then(crate::library::text::sort_key(&a.name).cmp(&crate::library::text::sort_key(&b.name))).then(a.rowid.cmp(&b.rowid)));
    list.truncate(RANKED_PER_GENRE);
    list
}

pub(crate) fn pick_anchors(library: &Library, artist_id: &str, popular: &HashMap<String, usize>, limit: usize) -> Result<Vec<crate::client::Song>> {
    let rows = library.artist_album_rowids(artist_id)?;
    let mut songs: Vec<crate::client::Song> = library
        .songs_by_rowid(&rows)?
        .into_iter()
        .map(|(_, s)| s)
        .filter(|s| s.artist_id.as_deref() == Some(artist_id) || s.artists.iter().any(|a| a.id == artist_id))
        .collect();
    songs.sort_by(|a, b| {
        let place = |s: &crate::client::Song| popular.get(&s.id).copied().unwrap_or(usize::MAX);
        place(a).cmp(&place(b)).then(b.play_count.unwrap_or(0).cmp(&a.play_count.unwrap_or(0)))
    });
    let mut seen = HashSet::new();
    songs.retain(|s| seen.insert(crate::autoplay::song_version(s)));
    songs.truncate(limit);
    Ok(songs)
}

#[cfg(test)]
fn played(library: &Library, ids: &[&str], days_ago: i64, now: i64) {
    let at = now - days_ago * DAY;
    library
        .write(|tx| {
            for id in ids {
                tx.execute("UPDATE song SET played = strftime('%Y-%m-%dT%H:%M:%SZ', ?2, 'unixepoch') WHERE id = ?1", rusqlite::params![id, at])?;
            }
            Ok(())
        })
        .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn off(rowid: u32, name: &str, size: u64, genre: &str) -> Offered {
        Offered { rowid, name: name.into(), size, genre: genre.into() }
    }

    #[test]
    fn the_offer_takes_one_of_each_top_genre_in_turn_biggest_first() {
        let list = vec![
            off(1, "Pop A", 100, "Pop"),
            off(2, "Pop B", 90, "pop"),
            off(3, "Pop C", 80, "Pop"),
            off(4, "Rock A", 70, "Rock"),
            off(5, "Rock B", 10, "Rock"),
            off(6, "Untagged", 300, ""),
            off(7, "Jazz A", 5, "Jazz"),
        ];
        assert_eq!(offer_order(list, &|_| None), [1, 4, 7, 6, 2, 5, 3]);
    }

    #[test]
    fn only_the_top_genres_get_a_turn_of_their_own() {
        let mut list: Vec<Offered> = (0..OFFER_GENRES as u32 + 2).map(|i| off(i + 1, &format!("A{i}"), 100 - u64::from(i), &format!("G{i}"))).collect();
        list.push(off(50, "Small", 1, "G0"));
        let order = offer_order(list, &|_| None);
        let first: Vec<u32> = (1..=OFFER_GENRES as u32 + 1).collect();
        assert_eq!(&order[..OFFER_GENRES + 1], first.as_slice());
        assert_eq!(order[OFFER_GENRES + 1], 50, "the top genre's next artist");
        assert_eq!(order.last(), Some(&(OFFER_GENRES as u32 + 2)));
    }

    #[test]
    fn fans_order_a_genre_only_when_all_its_biggest_are_known() {
        let list = || vec![off(1, "Big", 100, "Pop"), off(2, "Mid", 50, "Pop"), off(3, "Small", 10, "Pop")];
        let all = |a: &Offered| Some(match a.rowid { 1 => 5, 2 => 900, _ => 70 });
        assert_eq!(offer_order(list(), &all), [2, 3, 1]);
        let some = |a: &Offered| (a.rowid != 3).then_some(900);
        assert_eq!(offer_order(list(), &some), [1, 2, 3], "one unknown keeps the size order");
        assert_eq!(offer_order(list(), &|_| None), [1, 2, 3]);
    }

    mod library {
        use super::super::*;
        use crate::client::{Album, Artist, ArtistRef, MusicFolder, NamedRef, Song};
        use crate::library::LibraryConfig;

        const NOW: i64 = 1_800_000_000;

        fn open() -> (tempfile::TempDir, Library) {
            let dir = tempfile::tempdir().unwrap();
            let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
            (dir, lib)
        }

        fn artist(id: &str, roles: &[&str]) -> Artist {
            Artist { id: id.into(), name: format!("Name {id}"), roles: roles.iter().map(|r| r.to_string()).collect(), ..Default::default() }
        }

        fn song(id: &str, artist: &str, genre: &str) -> Song {
            Song {
                id: id.into(),
                title: format!("Song {id}"),
                artist: Some(format!("Name {artist}")),
                artist_id: Some(artist.into()),
                artists: vec![ArtistRef { id: artist.into(), name: format!("Name {artist}") }],
                album_id: Some(format!("al-{artist}")),
                genres: vec![NamedRef { name: genre.into() }],
                ..Default::default()
            }
        }

        fn fill(lib: &Library, artists: usize, songs: usize) {
            let mut list: Vec<Artist> = (0..artists).map(|i| artist(&format!("a{i}"), &["artist"])).collect();
            list.push(artist("w", &["composer"]));
            let albums: Vec<Album> = (0..artists).map(|i| Album { id: format!("al-a{i}"), name: format!("Album {i}"), artist_id: Some(format!("a{i}")), ..Default::default() }).collect();
            let mut all = Vec::new();
            for i in 0..artists {
                for j in 0..songs {
                    all.push(song(&format!("s{i}-{j}"), &format!("a{i}"), if i % 2 == 0 { "Pop" } else { "Rock" }));
                }
            }
            all.push(song("sw", "w", "Pop"));
            lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
            let cur = lib.begin_sync("1", None, false).unwrap();
            lib.apply_artists("1", &cur, list.len() as u32, &list).unwrap();
            lib.apply_albums("1", &cur, albums.len() as u32, &albums).unwrap();
            lib.apply_songs("1", &cur, all.len() as u32, &all).unwrap();
        }

        #[test]
        fn a_new_empty_account_is_offered_the_card_until_it_picks() {
            let (_d, lib) = open();
            assert!(!lib.artist_picks_offered_at(NOW).unwrap(), "no performers yet, no card");
            fill(&lib, 6, 5);
            assert!(lib.thin_history_at(NOW).unwrap());
            assert!(lib.artist_picks_offered_at(NOW).unwrap());
            assert!(lib.seed_artists_at(NOW).unwrap().is_empty(), "nothing picked");
            lib.save_artist_picks_at(&[], NOW).unwrap();
            assert!(lib.artist_picks_offered_at(NOW).unwrap(), "an empty pick saves nothing");
            lib.save_artist_picks_at(&["a1".into(), "a0".into(), "a1".into()], NOW).unwrap();
            assert_eq!(lib.artist_picks().unwrap(), ["a1", "a0"]);
            assert!(!lib.artist_picks_offered_at(NOW).unwrap(), "gone once picked");
            assert_eq!(lib.seed_artists_at(NOW).unwrap(), ["a1", "a0"]);
        }

        #[test]
        fn not_now_hides_the_card_for_a_week() {
            let (_d, lib) = open();
            fill(&lib, 3, 2);
            lib.artist_picks_later_at(NOW).unwrap();
            assert!(!lib.artist_picks_offered_at(NOW).unwrap());
            assert!(!lib.artist_picks_offered_at(NOW + LATER_SECS - 1).unwrap());
            assert!(lib.artist_picks_offered_at(NOW + LATER_SECS).unwrap());
        }

        #[test]
        fn real_plays_take_over_from_the_picks() {
            let (_d, lib) = open();
            fill(&lib, 6, 6);
            lib.save_artist_picks_at(&["a2".into()], NOW).unwrap();
            let ids: Vec<String> = (0..6).flat_map(|i| (0..4).map(move |j| format!("s{i}-{j}"))).collect();
            played(&lib, &ids.iter().map(String::as_str).collect::<Vec<_>>(), 3, NOW);
            assert!(lib.thin_history_at(NOW).unwrap());
            assert_eq!(lib.seed_artists_at(NOW).unwrap(), ["a2"]);
            played(&lib, &["s0-5"], 3, NOW);
            assert!(!lib.thin_history_at(NOW).unwrap());
            assert!(lib.seed_artists_at(NOW).unwrap().is_empty());
            assert!(lib.thin_history_at(NOW + (THIN_DAYS + 4) * DAY).unwrap());
        }

        #[test]
        fn few_artists_keep_the_history_thin() {
            let (_d, lib) = open();
            fill(&lib, 4, 10);
            let ids: Vec<String> = (0..4).flat_map(|i| (0..10).map(move |j| format!("s{i}-{j}"))).collect();
            played(&lib, &ids.iter().map(String::as_str).collect::<Vec<_>>(), 1, NOW);
            assert!(lib.thin_history_at(NOW).unwrap(), "40 songs by 4 artists");
        }

        #[test]
        fn the_offer_is_performers_only_and_spread_across_genres() {
            let (_d, lib) = open();
            fill(&lib, 4, 3);
            let names: Vec<String> = lib.artist_offer_page(false, 0, 10).unwrap().into_iter().map(|(_, a)| a.id).collect();
            assert_eq!(names.len(), 4);
            assert!(!names.contains(&"w".to_string()));
            let genre = |id: &str| if ["a0", "a2"].contains(&id) { "Pop" } else { "Rock" };
            assert_ne!(genre(&names[0]), genre(&names[1]), "one of each genre in turn: {names:?}");
            assert_eq!(lib.artist_offer_page(false, 3, 10).unwrap().len(), 1);
        }
    }
}
