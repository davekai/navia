
use std::collections::HashMap;
use std::sync::Arc;

use crate::client::Song;
use crate::library::Library;

pub const SESSION_GAP_SECS: i64 = 30 * 60;
pub const WINDOW: usize = 10;
pub const ARTIST_ANCHOR: f32 = 0.4;
pub const NEAR: f32 = 3.0;
pub const HALF_LIFE_SECS: f64 = 45.0 * 86_400.0;
pub const KEEP: usize = 60;
/// a server play this close to an Autoplay start logged here is that pick, not the listener's choice.
pub const PICK_MATCH_SECS: i64 = 120;

#[derive(Clone)]
struct Play {
    song: String,
    artist: String,
    title: String,
    at: i64,
    session: u32,
}

#[derive(Clone)]
pub(crate) struct History {
    plays: Vec<Play>,
    by_artist: HashMap<String, Vec<usize>>,
}

pub(crate) type Mark = (i64, i64, i64);

type Row = (String, String, String, i64);

impl History {
    fn load(db: &Library) -> Self {
        let mut h = Self { plays: Vec::new(), by_artist: HashMap::new() };
        h.append(Self::rows(db, None).unwrap_or_default());
        h
    }

    fn rows(db: &Library, after: Option<i64>) -> crate::Result<Vec<Row>> {
        db.read(|c| {
            // Autoplay's own picks would make it confirm itself
            let mut st = c.prepare_cached(
                "SELECT p.song_id, coalesce(s.artist_id, ''), s.title, p.played_at FROM recent_play p JOIN song s ON s.id = p.song_id WHERE p.id > ?1
                 AND NOT EXISTS (SELECT 1 FROM play_event e WHERE e.song_id = p.song_id AND e.origin = 'autoplay' AND e.started_ms BETWEEN (p.played_at - ?2) * 1000 AND (p.played_at + ?2) * 1000)
                 ORDER BY p.played_at, p.id",
            )?;
            let rows = st.query_map(rusqlite::params![after.unwrap_or(i64::MIN), PICK_MATCH_SECS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    fn append(&mut self, rows: Vec<Row>) {
        let (mut session, mut last) = self.plays.last().map_or((0, None), |p| (p.session, Some(p.at)));
        for (song, artist, title, at) in rows {
            if last.is_some_and(|l| at - l > SESSION_GAP_SECS) {
                session += 1;
            }
            last = Some(at);
            if !artist.is_empty() {
                self.by_artist.entry(artist.clone()).or_default().push(self.plays.len());
            }
            self.plays.push(Play { song, artist, title: title.to_lowercase(), at, session });
        }
    }

    fn added_since(db: &Library, old: Mark, new: Mark) -> Option<Vec<Row>> {
        let ((count, last_id, last_at), (now_count, now_last_id, _)) = (old, new);
        if now_count <= count || now_last_id <= last_id {
            return None;
        }
        let added: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM recent_play WHERE id > ?1", [last_id], |r| r.get(0))?)).ok()?;
        if added != now_count - count {
            return None;
        }
        let rows = Self::rows(db, Some(last_id)).ok()?;
        rows.iter().all(|r| r.3 >= last_at).then_some(rows)
    }

    fn mark(db: &Library) -> Mark {
        db.read(|c| Ok(c.query_row("SELECT count(*), coalesce(max(id), 0), coalesce(max(played_at), 0) FROM recent_play", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)).unwrap_or_default()
    }

    pub(crate) fn of(db: &Library) -> Arc<History> {
        let mark = Self::mark(db);
        let shared = db.engine_shared();
        if let Some(h) = shared.together(mark) {
            return h;
        }
        if let Some((old, mut h)) = shared.take_together()
            && let Some(rows) = Self::added_since(db, old, mark)
        {
            Arc::make_mut(&mut h).append(rows);
            shared.keep_together(mark, h.clone());
            return h;
        }
        let h = Arc::new(Self::load(db));
        shared.keep_together(mark, h.clone());
        h
    }

    pub(crate) fn around(&self, anchor: &Song, now: i64) -> Vec<String> {
        let artist = anchor.artist_id.clone().filter(|a| !a.is_empty()).unwrap_or_default();
        let title = anchor.title.to_lowercase();
        let is_anchor = |p: &Play| p.song == anchor.id || (!artist.is_empty() && p.artist == artist && p.title == title);
        let decay = |at: i64| 0.5f64.powf((now - at) as f64 / HALF_LIFE_SECS) as f32;
        let mut at: Vec<(usize, f32)> = self.plays.iter().enumerate().filter(|(_, p)| p.song == anchor.id).map(|(i, _)| (i, 1.0)).collect();
        for &i in self.by_artist.get(&artist).into_iter().flatten() {
            if self.plays[i].song != anchor.id {
                at.push((i, if is_anchor(&self.plays[i]) { 1.0 } else { ARTIST_ANCHOR }));
            }
        }
        if at.is_empty() {
            return Vec::new();
        }
        let mut score: HashMap<&str, f32> = HashMap::new();
        for (i, w) in at {
            let p = &self.plays[i];
            let w = w * decay(p.at);
            for j in i.saturating_sub(WINDOW)..=(i + WINDOW).min(self.plays.len() - 1) {
                let q = &self.plays[j];
                if j == i || q.session != p.session || is_anchor(q) {
                    continue;
                }
                *score.entry(q.song.as_str()).or_default() += w / (1.0 + i.abs_diff(j) as f32 / NEAR);
            }
        }
        let mut own: HashMap<&str, f32> = score.keys().map(|k| (*k, 0.0)).collect();
        for p in &self.plays {
            if let Some(v) = own.get_mut(p.song.as_str()) {
                *v += decay(p.at);
            }
        }
        let mut ranked: Vec<(f32, &str)> = score.into_iter().map(|(k, v)| (v / (1.0 + own[k]).sqrt(), k)).collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
        ranked.into_iter().take(KEEP).map(|(_, k)| k.to_string()).collect()
    }
}

pub fn around(db: &Library, anchor: &Song) -> Vec<Song> {
    let ids = History::of(db).around(anchor, crate::library::taste::now_unix());
    ids.iter().filter_map(|id| db.song(id).ok().flatten()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::native::ScrobbleEntry;
    use crate::client::{ArtistRef, MusicFolder};
    use crate::library::LibraryConfig;

    const NOW: i64 = 1_800_000_000;

    fn song(id: &str, artist: &str) -> Song {
        Song { id: id.into(), title: id.into(), artist: Some(artist.into()), artist_id: Some(format!("ar-{artist}")), artists: vec![ArtistRef { id: format!("ar-{artist}"), name: artist.into() }], album_id: Some(format!("al-{id}")), ..Default::default() }
    }

    fn library(songs: &[Song]) -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "Music".into() }]).unwrap();
        let cursor = lib.begin_sync("1", None, false).unwrap();
        lib.apply_songs("1", &cursor, songs.len() as u32, songs).unwrap();
        (dir, lib)
    }

    fn session(ids: &[&str], start: i64, gap: i64, first_id: i64) -> Vec<ScrobbleEntry> {
        ids.iter().enumerate().map(|(i, id)| ScrobbleEntry { id: first_id + i as i64, song_id: id.to_string(), played_at: start + i as i64 * gap }).collect()
    }

    #[test]
    fn songs_near_the_anchor_in_its_sessions_come_first_and_other_sessions_never() {
        let songs: Vec<Song> = ["seed", "next", "far", "other", "fav", "lone"].iter().map(|id| song(id, &format!("A-{id}"))).collect();
        let (_d, lib) = library(&songs);
        let day = 86_400;
        let mut plays = session(&["far", "x1", "x2", "x3", "next", "seed", "fav"], NOW - 2 * day, 200, 1);
        plays.extend(session(&["lone"], NOW - 2 * day + 7 * 200 + SESSION_GAP_SECS + 1, 200, 50));
        for k in 0..20 {
            plays.extend(session(&["fav", "other"], NOW - (3 + k) * day, 200, 100 + k * 2));
        }
        lib.replace_recent_plays(&plays).unwrap();
        let h = History::of(&lib);
        let got = h.around(&songs[0], NOW);
        assert_eq!(got.first().map(String::as_str), Some("next"), "{got:?}");
        assert!(got.iter().position(|s| s == "next") < got.iter().position(|s| s == "far"), "nearer counts more: {got:?}");
        assert!(got.iter().position(|s| s == "fav") > got.iter().position(|s| s == "next"), "a favorite is damped: {got:?}");
        assert!(!got.contains(&"lone".to_string()), "another session: {got:?}");
        assert!(!got.contains(&"other".to_string()), "never near the seed: {got:?}");
        assert!(!got.contains(&"seed".to_string()));
    }

    #[test]
    fn the_artists_other_songs_anchor_too_and_old_sessions_fade() {
        let mut songs = vec![song("seed", "S"), song("seed2", "S"), song("near", "N"), song("old", "O")];
        songs[1].title = "another".into();
        let (_d, lib) = library(&songs);
        let mut plays = session(&["seed2", "near"], NOW - 86_400, 200, 1);
        plays.extend(session(&["seed", "old"], NOW - 400 * 86_400, 200, 10));
        lib.replace_recent_plays(&plays).unwrap();
        let got = History::of(&lib).around(&songs[0], NOW);
        assert_eq!(got, ["near", "old"], "the artist's song anchors at 0.4, a year-old play of the seed itself counts less");
    }

    #[test]
    fn autoplays_own_picks_are_no_evidence() {
        use crate::engine::AutoplayMode;
        use crate::engine::playlog::{Ended, Origin, record_end, record_start};
        let songs = vec![song("seed", "S"), song("mine", "M"), song("pick", "P")];
        let (_d, lib) = library(&songs);
        let row = record_start(&lib, "pick", Some(200_000), Origin::Autoplay(AutoplayMode::Navia), (NOW + 400) * 1000).unwrap();
        record_end(&lib, row, 200_000, Ended::Finished, false, (NOW + 600) * 1000).unwrap();
        lib.replace_recent_plays(&session(&["seed", "mine", "pick"], NOW, 200, 1)).unwrap();
        assert_eq!(History::of(&lib).around(&songs[0], NOW + 600), ["mine"]);
    }

    #[test]
    fn no_history_gives_nothing_and_new_plays_are_seen() {
        let songs = vec![song("seed", "S"), song("b", "B"), song("c", "C")];
        let (_d, lib) = library(&songs);
        assert!(around(&lib, &songs[0]).is_empty());
        lib.replace_recent_plays(&session(&["seed", "b"], NOW, 60, 1)).unwrap();
        assert_eq!(around(&lib, &songs[0]).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b"]);
        lib.replace_recent_plays(&session(&["seed", "b", "c"], NOW, 60, 1)).unwrap();
        assert_eq!(around(&lib, &songs[0]).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        let mut plays = session(&["c"], NOW - 30, 0, 0);
        plays.extend(session(&["seed", "b", "c"], NOW, 60, 1));
        lib.replace_recent_plays(&plays).unwrap();
        assert_eq!(History::of(&lib).plays.iter().map(|p| p.song.as_str()).collect::<Vec<_>>(), ["c", "seed", "b", "c"]);
    }
}
