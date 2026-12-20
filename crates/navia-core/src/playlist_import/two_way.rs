//! what two-way sync keeps between syncs: the base (the list both sides agreed on last time),
//! which also holds the source songs the library lacks, shown in Navia as dimmed rows in place.

use rusqlite::params;

use crate::library::Library;

/// one song of the agreed list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BaseEntry {
    /// the song on the source, `None` for a song only in Navia.
    pub remote_id: Option<String>,
    /// the library song, `None` when the library doesn't have it.
    pub song_id: Option<String>,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: Option<u32>,
    pub isrc: Option<String>,
    /// a dimmed row removed in Navia, to be removed on the source at the next sync.
    pub hidden: bool,
    /// the server hid the song at the last sync, as its file was missing.
    pub away: bool,
}

impl BaseEntry {
    /// how the merge knows this song on both sides.
    pub fn key(&self) -> String {
        match (&self.remote_id, &self.song_id) {
            (Some(r), _) => r.clone(),
            (None, Some(s)) => song_key(s),
            (None, None) => String::new(),
        }
    }

    pub fn placeholder(&self) -> bool {
        self.song_id.is_none()
    }
}

/// the key of a library song the source doesn't have.
pub fn song_key(song_id: &str) -> String {
    format!("song:{song_id}")
}

const ARTIST_SEP: char = '\u{1f}';

/// a playlist's place in two-way sync.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PairState {
    pub two_way: bool,
}

pub fn pair_state(db: &Library, playlist_id: &str) -> Option<PairState> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT two_way FROM playlist_source WHERE playlist_id = ?1")?;
        let mut rows = st.query_map([playlist_id], |r| Ok(PairState { two_way: r.get(0)? }))?;
        Ok(rows.next().transpose()?)
    })
    .ok()
    .flatten()
}

/// turns two-way sync on or off. either way the base starts empty: the first sync after turning it
/// on takes Spotify's whole list (songs removed here while one way come back) and sends the songs
/// only here to Spotify.
pub fn set_two_way(db: &Library, playlist_id: &str, on: bool) -> crate::Result<()> {
    db.write_quiet(|tx| {
        tx.execute("UPDATE playlist_source SET two_way = ?2, source_revision = NULL WHERE playlist_id = ?1", params![playlist_id, on])?;
        tx.execute("DELETE FROM playlist_sync_base WHERE playlist_id = ?1", [playlist_id])?;
        Ok(())
    })
}

pub fn base(db: &Library, playlist_id: &str) -> Vec<BaseEntry> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT remote_id, song_id, title, artists, album, duration_ms, isrc, hidden, away FROM playlist_sync_base WHERE playlist_id = ?1 ORDER BY position")?;
        let rows = st.query_map([playlist_id], |r| {
            let artists: String = r.get(3)?;
            Ok(BaseEntry {
                remote_id: r.get(0)?,
                song_id: r.get(1)?,
                title: r.get(2)?,
                artists: artists.split(ARTIST_SEP).filter(|a| !a.is_empty()).map(str::to_string).collect(),
                album: r.get(4)?,
                duration_ms: r.get(5)?,
                isrc: r.get(6)?,
                hidden: r.get(7)?,
                away: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    })
    .unwrap_or_default()
}

/// keeps the list both sides now hold: after a sync went through, or at a two-way import, so
/// edits made before the first sync count as edits.
pub fn store_base(db: &Library, playlist_id: &str, entries: &[BaseEntry]) -> crate::Result<()> {
    db.write_quiet(|tx| {
        tx.execute("DELETE FROM playlist_sync_base WHERE playlist_id = ?1", [playlist_id])?;
        let mut st = tx.prepare_cached("INSERT INTO playlist_sync_base(playlist_id, position, remote_id, song_id, title, artists, album, duration_ms, isrc, hidden, away) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)")?;
        for (i, e) in entries.iter().enumerate() {
            let artists = e.artists.join(&ARTIST_SEP.to_string());
            st.execute(params![playlist_id, i as i64, e.remote_id, e.song_id, e.title, artists, e.album, e.duration_ms, e.isrc, e.hidden, e.away])?;
        }
        Ok(())
    })
}

/// hides a dimmed row in Navia, the next sync removes it on the source.
pub fn hide_placeholder(db: &Library, playlist_id: &str, remote_id: &str) -> crate::Result<()> {
    db.write_quiet(|tx| {
        tx.execute(
            "UPDATE playlist_sync_base SET hidden = 1 WHERE playlist_id = ?1 AND position =
             (SELECT min(position) FROM playlist_sync_base WHERE playlist_id = ?1 AND remote_id = ?2 AND song_id IS NULL AND hidden = 0)",
            params![playlist_id, remote_id],
        )?;
        Ok(())
    })
}

/// one row of a two-way playlist as Navia shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Song(String),
    /// a source song the library lacks.
    Missing(BaseEntry),
}

/// the playlist's songs on the server with the base's dimmed rows put back in place: each goes
/// after the nearest entry before it in the base that's still there, else at the top.
pub fn rows(base: &[BaseEntry], songs: &[String]) -> Vec<Row> {
    rows_with(base, songs, |_| false)
}

/// [`rows`], where songs of the base that `stays` names are put back in place too when the list lacks them.
pub fn rows_with(base: &[BaseEntry], songs: &[String], stays: impl Fn(&BaseEntry) -> bool) -> Vec<Row> {
    let mut out: Vec<Row> = songs.iter().cloned().map(Row::Song).collect();
    // which copy of a song each base entry is, to find it among the server's songs.
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut last: Option<usize> = None;
    for e in base {
        match &e.song_id {
            Some(id) => {
                let copy = seen.entry(id).or_default();
                *copy += 1;
                if let Some((at, _)) = out.iter().enumerate().filter(|(_, r)| matches!(r, Row::Song(s) if s == id)).nth(*copy - 1) {
                    last = Some(at);
                } else if stays(e) {
                    let at = last.map_or(0, |i| i + 1);
                    out.insert(at, Row::Song(id.clone()));
                    last = Some(at);
                }
            }
            None if e.hidden => {}
            None => {
                let at = last.map_or(0, |i| i + 1);
                out.insert(at, Row::Missing(e.clone()));
                last = Some(at);
            }
        }
    }
    out
}

/// Navia's side for the merge: each row's key, a server song known to the base by its pairing,
/// any other through `new_key` (its source id when the source has it).
pub fn local_keys(base: &[BaseEntry], rows: &[Row], new_key: impl Fn(&str) -> String) -> Vec<String> {
    let mut paired: std::collections::HashMap<&str, std::collections::VecDeque<String>> = std::collections::HashMap::new();
    for e in base.iter().filter(|e| e.song_id.is_some()) {
        paired.entry(e.song_id.as_deref().unwrap()).or_default().push_back(e.key());
    }
    rows.iter()
        .map(|r| match r {
            Row::Song(id) => paired.get_mut(id.as_str()).and_then(|q| if q.len() > 1 { q.pop_front() } else { q.front().cloned() }).unwrap_or_else(|| new_key(id)),
            Row::Missing(e) => e.key(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, remote: Option<&str>) -> BaseEntry {
        BaseEntry { song_id: Some(id.into()), remote_id: remote.map(Into::into), title: id.into(), ..Default::default() }
    }

    fn missing(remote: &str) -> BaseEntry {
        BaseEntry { remote_id: Some(remote.into()), title: remote.into(), artists: vec!["A".into(), "B".into()], ..Default::default() }
    }

    fn ids(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| match r { Row::Song(s) => s.clone(), Row::Missing(e) => format!("~{}", e.key()) }).collect()
    }

    #[test]
    fn missing_rows_keep_their_place() {
        let base = vec![missing("r0"), song("s1", Some("r1")), missing("r2"), song("s3", Some("r3")), song("s4", None)];
        assert_eq!(ids(&rows(&base, &["s1".into(), "s3".into(), "s4".into()])), ["~r0", "s1", "~r2", "s3", "s4"]);
        // s1 removed in Navia: r2 follows the top.
        assert_eq!(ids(&rows(&base, &["s3".into(), "x".into()])), ["~r0", "~r2", "s3", "x"]);
        let mut hidden = base.clone();
        hidden[2].hidden = true;
        assert_eq!(ids(&rows(&hidden, &["s1".into(), "s3".into()])), ["~r0", "s1", "s3"]);
    }

    #[test]
    fn local_keys_pair_through_the_base() {
        let base = vec![song("s1", Some("r1")), missing("r2"), song("s4", None), song("s1", Some("r9"))];
        let r = rows(&base, &["s1".into(), "s4".into(), "s1".into(), "n".into()]);
        let keys = local_keys(&base, &r, |id| if id == "n" { "rn".into() } else { song_key(id) });
        assert_eq!(keys, ["r1", "r2", "song:s4", "r9", "rn"]);
    }

    #[test]
    fn the_base_is_stored_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let db = Library::open(&crate::library::LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
        db.write_quiet(|tx| {
            tx.execute("INSERT INTO playlist_source(playlist_id, service, source_id) VALUES ('p', 'spotify', 'x')", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(pair_state(&db, "p"), Some(PairState::default()));
        set_two_way(&db, "p", true).unwrap();
        let entries = vec![song("s1", Some("r1")), missing("r2"), song("s4", None)];
        store_base(&db, "p", &entries).unwrap();
        assert_eq!(base(&db, "p"), entries);
        assert_eq!(pair_state(&db, "p"), Some(PairState { two_way: true }));
        hide_placeholder(&db, "p", "r2").unwrap();
        assert!(base(&db, "p")[1].hidden);
        set_two_way(&db, "p", true).unwrap();
        assert!(base(&db, "p").is_empty(), "turning it on again starts from Spotify's whole list");
        store_base(&db, "p", &entries).unwrap();
        set_two_way(&db, "p", false).unwrap();
        assert!(base(&db, "p").is_empty());
    }
}
