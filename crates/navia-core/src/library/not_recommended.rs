
use std::collections::HashSet;
use std::sync::Arc;

use rusqlite::params;

use super::Library;
use crate::autoplay::song_version;
use crate::client::{Album, Song};
use crate::error::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotRecommendedKind {
    Song,
    Artist,
}

impl NotRecommendedKind {
    fn as_str(self) -> &'static str {
        match self {
            NotRecommendedKind::Song => "song",
            NotRecommendedKind::Artist => "artist",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "song" => Some(NotRecommendedKind::Song),
            "artist" => Some(NotRecommendedKind::Artist),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotRecommendedEntry {
    pub kind: NotRecommendedKind,
    pub id: String,
    pub name: String,
    pub artist: String,
    pub added_at: i64,
}

#[derive(Clone, Debug, Default)]
pub struct NotRecommended {
    songs: HashSet<String>,
    versions: HashSet<String>,
    artists: HashSet<String>,
}

impl NotRecommended {
    pub fn is_empty(&self) -> bool {
        self.songs.is_empty() && self.artists.is_empty()
    }

    pub fn blocks(&self, song: &Song) -> bool {
        if self.is_empty() {
            return false;
        }
        self.songs.contains(&song.id)
            || self.versions.contains(&song_version(song))
            || song.artists.iter().any(|a| self.artists.contains(&a.id))
            || song.artist_id.as_deref().is_some_and(|a| self.artists.contains(a))
    }

    pub fn blocks_artist(&self, artist_id: &str) -> bool {
        self.artists.contains(artist_id)
    }

    pub fn blocks_album(&self, album: &Album) -> bool {
        album.artist_id.as_deref().is_some_and(|a| self.artists.contains(a)) || album.artists.iter().any(|a| self.artists.contains(&a.id))
    }
}

impl Library {
    pub fn dont_recommend(&self, kind: NotRecommendedKind, id: &str) -> Result<bool> {
        let (name, artist, version) = match kind {
            NotRecommendedKind::Song => {
                let Some(song) = self.song(id)? else { return Ok(false) };
                let artist = crate::autoplay::main_artist(&song).to_string();
                (song.title.clone(), artist, song_version(&song))
            }
            NotRecommendedKind::Artist => {
                let Some(artist) = self.artist(id)? else { return Ok(false) };
                (artist.name, String::new(), String::new())
            }
        };
        let now = crate::engine::playlog::now_ms();
        self.write(|tx| {
            tx.execute(
                "INSERT INTO not_recommended(kind, id, name, artist, version, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(kind, id) DO UPDATE SET name = excluded.name, artist = excluded.artist, version = excluded.version",
                params![kind.as_str(), id, name, artist, version, now],
            )?;
            Ok(())
        })?;
        self.not_recommended_changed();
        Ok(true)
    }

    pub fn allow_recommending(&self, kind: NotRecommendedKind, id: &str) -> Result<bool> {
        let removed = self.write(|tx| Ok(tx.execute("DELETE FROM not_recommended WHERE kind = ?1 AND id = ?2", params![kind.as_str(), id])?))?;
        self.not_recommended_changed();
        Ok(removed > 0)
    }

    pub fn not_recommended(&self) -> Result<Vec<NotRecommendedEntry>> {
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT kind, id, name, artist, added_at FROM not_recommended ORDER BY added_at DESC, id")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
            let mut out = Vec::new();
            for row in rows {
                let (kind, id, name, artist, added_at) = row?;
                if let Some(kind) = NotRecommendedKind::parse(&kind) {
                    out.push(NotRecommendedEntry { kind, id, name, artist, added_at });
                }
            }
            Ok(out)
        })
    }

    pub fn not_recommended_filter(&self) -> Arc<NotRecommended> {
        let mut slot = self.inner.not_recommended.lock().expect("not recommended");
        if let Some(f) = slot.as_ref() {
            return f.clone();
        }
        let fresh = Arc::new(self.read(|c| not_recommended_from(c)).unwrap_or_default());
        *slot = Some(fresh.clone());
        fresh
    }

    fn not_recommended_changed(&self) {
        *self.inner.not_recommended.lock().expect("not recommended") = None;
        let _ = self.home_refresh();
    }
}

fn not_recommended_from(c: &rusqlite::Connection) -> Result<NotRecommended> {
    let mut out = NotRecommended::default();
    let mut st = c.prepare_cached("SELECT kind, id, version FROM not_recommended")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
    for row in rows {
        let (kind, id, version) = row?;
        match NotRecommendedKind::parse(&kind) {
            Some(NotRecommendedKind::Song) => {
                out.songs.insert(id);
                if !version.is_empty() {
                    out.versions.insert(version);
                }
            }
            Some(NotRecommendedKind::Artist) => {
                out.artists.insert(id);
            }
            None => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Artist, ArtistRef, MusicFolder};
    use crate::library::LibraryConfig;

    fn song(id: &str, title: &str, artist: &str) -> Song {
        Song { id: id.into(), title: title.into(), artist: Some(artist.into()), artist_id: Some(format!("ar-{artist}")), artists: vec![ArtistRef { id: format!("ar-{artist}"), name: artist.into() }], ..Default::default() }
    }

    fn library(dir: &tempfile::TempDir, songs: &[Song]) -> Library {
        let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cur = lib.begin_sync("1", None, false).unwrap();
        let artists = [Artist { id: "ar-A".into(), name: "A".into(), ..Default::default() }, Artist { id: "ar-B".into(), name: "B".into(), ..Default::default() }];
        lib.apply_artists("1", &cur, 2, &artists).unwrap();
        lib.apply_songs("1", &cur, songs.len() as u32, songs).unwrap();
        lib
    }

    #[test]
    fn a_song_goes_with_its_other_versions_an_artist_with_every_credit_and_undo_brings_them_back() {
        let dir = tempfile::tempdir().unwrap();
        let hit = song("hit", "Hit", "A");
        let live = song("hit-live", "Hit (Live)", "A");
        let other = song("other", "Other", "A");
        let mut feat = song("feat", "Duet", "C");
        feat.artists.push(ArtistRef { id: "ar-B".into(), name: "B".into() });
        let lib = library(&dir, &[hit.clone(), live.clone(), other.clone(), feat.clone()]);
        assert!(lib.not_recommended_filter().is_empty());
        assert!(lib.dont_recommend(NotRecommendedKind::Song, "hit").unwrap());
        let no = lib.not_recommended_filter();
        assert!(no.blocks(&hit) && no.blocks(&live) && !no.blocks(&other) && !no.blocks(&feat));
        assert!(lib.dont_recommend(NotRecommendedKind::Artist, "ar-B").unwrap());
        let no = lib.not_recommended_filter();
        assert!(no.blocks(&feat) && no.blocks_artist("ar-B") && !no.blocks_artist("ar-A"));
        assert!(no.blocks_album(&Album { artist_id: Some("ar-B".into()), ..Default::default() }));
        let list = lib.not_recommended().unwrap();
        assert_eq!(list.len(), 2);
        let entry = list.iter().find(|e| e.kind == NotRecommendedKind::Song).unwrap();
        assert_eq!((entry.name.as_str(), entry.artist.as_str()), ("Hit", "A"));
        assert!(!lib.dont_recommend(NotRecommendedKind::Song, "missing").unwrap());
        assert!(lib.dont_recommend(NotRecommendedKind::Song, "hit").unwrap());
        assert_eq!(lib.not_recommended().unwrap().len(), 2);
        assert!(lib.allow_recommending(NotRecommendedKind::Song, "hit").unwrap());
        assert!(!lib.allow_recommending(NotRecommendedKind::Song, "hit").unwrap());
        let no = lib.not_recommended_filter();
        assert!(!no.blocks(&hit) && !no.blocks(&live) && no.blocks(&feat));
        drop(lib);
        let again = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        assert_eq!(again.not_recommended().unwrap().iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["ar-B"]);
    }
}
