
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use super::{Library, fetch_data};
use crate::client::{Album, Artist, Playlist, Song};
use crate::error::Result;

pub const QUERY_CAP: usize = 20;
pub const OPENED_CAP: usize = 20;
const META_QUERIES: &str = "search_queries";
const META_OPENED: &str = "search_opened";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenedKind {
    Artist,
    Album,
    Song,
    Playlist,
    Genre,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct OpenedRef {
    pub kind: OpenedKind,
    pub id: String,
}

#[derive(Clone, Debug)]
pub enum OpenedItem {
    Artist(Artist),
    Album(Album),
    Song(Song),
    Playlist(Playlist),
    Genre(String),
}

#[derive(Clone, Debug, Default)]
pub struct SearchHistory {
    pub queries: Vec<String>,
    pub opened: Vec<OpenedItem>,
}

impl SearchHistory {
    pub fn is_empty(&self) -> bool {
        self.queries.is_empty() && self.opened.is_empty()
    }
}

fn put_first<T>(list: &mut Vec<T>, item: T, same: impl Fn(&T, &T) -> bool, cap: usize) {
    list.retain(|x| !same(x, &item));
    list.insert(0, item);
    list.truncate(cap);
}

fn same_query(a: &String, b: &String) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Library {
    fn stored<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Result<Vec<T>> {
        Ok(self.meta(key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
    }

    fn store<T: Serialize>(&self, key: &str, list: &[T]) -> Result<()> {
        if list.is_empty() {
            return self.set_meta(key, None);
        }
        let json = serde_json::to_string(list).map_err(|e| crate::error::Error::Sync(e.to_string()))?;
        self.set_meta(key, Some(&json))
    }

    pub fn recent_searches(&self) -> Result<Vec<String>> {
        self.stored(META_QUERIES)
    }

    pub fn opened_refs(&self) -> Result<Vec<OpenedRef>> {
        self.stored(META_OPENED)
    }

    pub fn search_history(&self) -> Result<SearchHistory> {
        let queries = self.recent_searches()?;
        let refs = self.opened_refs()?;
        let opened = self.read(|c| {
            let mut out = Vec::with_capacity(refs.len());
            for r in &refs {
                let id = r.id.as_str();
                let item = match r.kind {
                    OpenedKind::Artist => fetch_data(c, "SELECT data FROM artist WHERE id = ?1", [id])?.map(OpenedItem::Artist),
                    OpenedKind::Album => fetch_data(c, "SELECT data FROM album WHERE id = ?1", [id])?.map(OpenedItem::Album),
                    OpenedKind::Song => fetch_data(c, "SELECT data FROM song WHERE id = ?1", [id])?.map(OpenedItem::Song),
                    OpenedKind::Playlist => fetch_data::<Playlist, _>(c, "SELECT data FROM playlist WHERE id = ?1", [id])?.map(|mut p| {
                        p.entry.clear();
                        OpenedItem::Playlist(p)
                    }),
                    OpenedKind::Genre => ["album", "song"]
                        .into_iter()
                        .map(|table| {
                            c.prepare_cached(&format!(
                                "SELECT 1 FROM {table} t WHERE EXISTS (SELECT 1 FROM json_each(t.data, '$.genres') g WHERE json_extract(g.value, '$.name') = ?1)
                                   OR json_extract(t.data, '$.genre') = ?1 LIMIT 1"
                            ))?
                            .query_row([id], |_| Ok(()))
                            .optional()
                        })
                        .find(|found| !matches!(found, Ok(None)))
                        .transpose()?
                        .flatten()
                        .map(|_| OpenedItem::Genre(r.id.clone())),
                };
                out.extend(item);
            }
            Ok(out)
        })?;
        Ok(SearchHistory { queries, opened })
    }

    pub fn remember_search(&self, query: &str) -> Result<()> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(());
        }
        let mut list = self.recent_searches()?;
        put_first(&mut list, q.to_string(), same_query, QUERY_CAP);
        self.store(META_QUERIES, &list)
    }

    pub fn forget_search(&self, query: &str) -> Result<()> {
        let q = query.trim().to_string();
        let mut list = self.recent_searches()?;
        list.retain(|x| !same_query(x, &q));
        self.store(META_QUERIES, &list)
    }

    pub fn remember_opened(&self, kind: OpenedKind, id: &str) -> Result<()> {
        if id.is_empty() {
            return Ok(());
        }
        let mut list = self.opened_refs()?;
        put_first(&mut list, OpenedRef { kind, id: id.to_string() }, |a, b| a == b, OPENED_CAP);
        self.store(META_OPENED, &list)
    }

    pub fn forget_opened(&self, kind: OpenedKind, id: &str) -> Result<()> {
        let mut list = self.opened_refs()?;
        list.retain(|r| !(r.kind == kind && r.id == id));
        self.store(META_OPENED, &list)
    }

    pub fn clear_search_history(&self) -> Result<()> {
        self.set_meta(META_QUERIES, None)?;
        self.set_meta(META_OPENED, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{MusicFolder, NamedRef};
    use crate::library::LibraryConfig;

    fn open() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        (dir, lib)
    }

    fn fill(lib: &Library) {
        let artists = vec![Artist { id: "a1".into(), name: "Ana".into(), ..Default::default() }];
        let albums = vec![Album { id: "al1".into(), name: "First".into(), artist_id: Some("a1".into()), ..Default::default() }];
        let songs = vec![Song { id: "s1".into(), title: "One".into(), album_id: Some("al1".into()), genres: vec![NamedRef { name: "Pop".into() }], ..Default::default() }];
        lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cur = lib.begin_sync("1", None, false).unwrap();
        lib.apply_artists("1", &cur, 1, &artists).unwrap();
        lib.apply_albums("1", &cur, 1, &albums).unwrap();
        lib.apply_songs("1", &cur, 1, &songs).unwrap();
    }

    #[test]
    fn searches_are_newest_first_without_repeats_and_capped() {
        let (_d, lib) = open();
        assert!(lib.search_history().unwrap().is_empty());
        lib.remember_search("  ").unwrap();
        assert!(lib.recent_searches().unwrap().is_empty(), "blank text isn't kept");
        lib.remember_search("billie").unwrap();
        lib.remember_search(" dreams ").unwrap();
        lib.remember_search("Billie").unwrap();
        assert_eq!(lib.recent_searches().unwrap(), ["Billie", "dreams"], "a repeat moves to the front as typed last");
        for i in 0..QUERY_CAP + 5 {
            lib.remember_search(&format!("q{i}")).unwrap();
        }
        let list = lib.recent_searches().unwrap();
        assert_eq!(list.len(), QUERY_CAP);
        assert_eq!(list[0], format!("q{}", QUERY_CAP + 4));
    }

    #[test]
    fn one_search_can_be_removed() {
        let (_d, lib) = open();
        lib.remember_search("a").unwrap();
        lib.remember_search("b").unwrap();
        lib.forget_search("A").unwrap();
        assert_eq!(lib.recent_searches().unwrap(), ["b"]);
        lib.forget_search("b").unwrap();
        assert!(lib.meta(META_QUERIES).unwrap().is_none(), "an empty list leaves nothing behind");
    }

    #[test]
    fn opened_items_read_back_from_the_library_and_skip_what_left_it() {
        let (_d, lib) = open();
        fill(&lib);
        lib.remember_opened(OpenedKind::Genre, "Pop").unwrap();
        lib.remember_opened(OpenedKind::Song, "s1").unwrap();
        lib.remember_opened(OpenedKind::Album, "al1").unwrap();
        lib.remember_opened(OpenedKind::Artist, "a1").unwrap();
        lib.remember_opened(OpenedKind::Artist, "gone").unwrap();
        lib.remember_opened(OpenedKind::Genre, "Jazz").unwrap();
        lib.remember_opened(OpenedKind::Song, "s1").unwrap();
        let names: Vec<String> = lib
            .search_history()
            .unwrap()
            .opened
            .into_iter()
            .map(|o| match o {
                OpenedItem::Artist(a) => format!("artist {}", a.name),
                OpenedItem::Album(a) => format!("album {}", a.name),
                OpenedItem::Song(s) => format!("song {}", s.title),
                OpenedItem::Playlist(p) => format!("playlist {}", p.name),
                OpenedItem::Genre(g) => format!("genre {g}"),
            })
            .collect();
        assert_eq!(names, ["song One", "artist Ana", "album First", "genre Pop"]);
        assert_eq!(lib.opened_refs().unwrap().len(), 6, "missing ones stay kept in case they return");
    }

    #[test]
    fn opened_items_are_capped_removed_and_cleared_with_the_searches() {
        let (_d, lib) = open();
        for i in 0..OPENED_CAP + 3 {
            lib.remember_opened(OpenedKind::Album, &format!("al{i}")).unwrap();
        }
        let refs = lib.opened_refs().unwrap();
        assert_eq!(refs.len(), OPENED_CAP);
        assert_eq!(refs[0].id, format!("al{}", OPENED_CAP + 2));
        lib.remember_opened(OpenedKind::Artist, "al5").unwrap();
        lib.forget_opened(OpenedKind::Album, "al5").unwrap();
        let refs = lib.opened_refs().unwrap();
        assert_eq!(refs[0], OpenedRef { kind: OpenedKind::Artist, id: "al5".into() }, "same id, other kind stays");
        assert!(!refs.iter().any(|r| r.kind == OpenedKind::Album && r.id == "al5"));
        lib.remember_search("x").unwrap();
        lib.clear_search_history().unwrap();
        assert!(lib.search_history().unwrap().is_empty());
        assert!(lib.opened_refs().unwrap().is_empty());
    }
}
