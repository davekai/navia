//! Navidrome 0.64 gave every song, playlist, album and artist of an older one a new id, by a fixed rule ([`renewed`]). to a
//! copy that still has the old ones everything looks removed and added again, and downloads, two-way playlists and favorites
//! would follow. so [`follow`] asks the server which ids it has, once per version and before its answer changes anything,
//! and gives the library's own rows the new ones, with what else is kept under an old id. that also brings back what was
//! left behind by a change long ago.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::Value;

use super::{Library, put_meta};
use crate::client::Client;
use crate::client::account_id::{canonical, renewed};
use crate::client::new_ids::IdOf;
use crate::error::{Error, Result};

/// the server version whose ids the library has.
const META_VERSION: &str = "ids_version";
/// something may be kept under an old id again: an app had some in memory, or another set was joined. the next start looks.
pub(crate) const META_LOOK: &str = "ids_look";
/// old ids the server is asked about until it knows one, as the rest may have left it.
const ASKED: usize = 20;

/// how long one part of a move may hold the library.
const PART: Duration = Duration::from_millis(20);
const PART_FIRST: usize = 32;
/// long enough for whoever waits to get their turn.
const BETWEEN_PARTS: Duration = Duration::from_millis(2);

const ITEMS: [&str; 4] = ["song", "playlist", "album", "artist"];

/// the library's own columns that point at an item, with the row's JSON holding the id too.
const LINKS: [(&str, &str, &str); 5] = [("album", "song", "album_id"), ("artist", "song", "artist_id"), ("artist", "album", "artist_id"), ("playlist", "playlist_song", "playlist_id"), ("song", "playlist_song", "song_id")];

/// what happens to an entry whose item already has one under its new id.
#[derive(Clone, Copy, PartialEq)]
enum Twice {
    /// any number may be there.
    Fine,
    /// it says the same again.
    Drop,
    /// it has something of its own, and stays.
    Keep,
}

/// where else an id is kept: the item, the table, the column and which of its rows.
const KEPT: [(&str, &str, &str, &str, Twice); 21] = [
    ("song", "play_event", "song_id", "", Twice::Fine),
    ("artist", "play_event", "artist_id", "", Twice::Fine),
    ("song", "song_stat", "song_id", "", Twice::Drop),
    ("artist", "artist_stat", "artist_id", "", Twice::Drop),
    ("song", "unsent_play", "song_id", "", Twice::Fine),
    ("song", "not_recommended", "id", "t.kind = 'song'", Twice::Drop),
    ("artist", "not_recommended", "id", "t.kind = 'artist'", Twice::Drop),
    ("song", "autoplay_shown", "song_id", "", Twice::Drop),
    ("song", "autoplay_shown", "lead", "", Twice::Fine),
    ("song", "autoplay_passed", "song_id", "", Twice::Fine),
    ("song", "playlist_sync_base", "song_id", "", Twice::Fine),
    ("song", "liked_sync_base", "song_id", "", Twice::Fine),
    ("song", "liked_unstarred", "song_id", "", Twice::Drop),
    ("song", "download", "song_id", "", Twice::Keep),
    ("song", "collection_song", "song_id", "", Twice::Drop),
    ("playlist", "collection_song", "id", "t.kind = 'playlist'", Twice::Drop),
    ("album", "collection_song", "id", "t.kind = 'album'", Twice::Drop),
    ("playlist", "synced_collection", "id", "t.kind = 'playlist'", Twice::Drop),
    ("album", "synced_collection", "id", "t.kind = 'album'", Twice::Drop),
    // what was agreed with the source goes with the link it belongs to, never to another link of the playlist.
    ("playlist", "playlist_sync_base", "playlist_id", UNLINKED, Twice::Keep),
    ("playlist", "playlist_source_track", "playlist_id", UNLINKED, Twice::Keep),
];
const UNLINKED: &str = "NOT EXISTS (SELECT 1 FROM playlist_source s WHERE s.playlist_id = (SELECT new FROM temp.new_id WHERE old = t.playlist_id))";
const LINK: (&str, &str, &str, &str, Twice) = ("playlist", "playlist_source", "playlist_id", "", Twice::Keep);

/// the counts of an entry that is there twice, added up.
const COUNTS: [(&str, &str, &str, &str); 2] = [
    ("song", "song_stat", "song_id", "last_completed_ms = max(ifnull(t.last_completed_ms, o.last_completed_ms), ifnull(o.last_completed_ms, t.last_completed_ms)), last_early_skip_ms = max(ifnull(t.last_early_skip_ms, o.last_early_skip_ms), ifnull(o.last_early_skip_ms, t.last_early_skip_ms)),"),
    ("artist", "artist_stat", "artist_id", ""),
];

/// the JSON kept in `meta` that names items.
const META: [&str; 5] = ["artist_picks", "search_opened", "autoplay_offer", "for_you_mixes", "share:%"];

/// asks the server, once per version, whether it has the new ids, and gives the library them if so. it belongs between a
/// read of the server and anything that takes an id missing there for something removed.
pub(crate) async fn follow(client: &Client, library: &Library) -> Result<()> {
    let Some(version) = client.server_version() else { return Ok(()) };
    let settled = || Ok::<_, crate::Error>(library.meta(META_VERSION)?.as_ref() == Some(&version));
    if settled()? {
        return Ok(());
    }
    let _gate = library.inner.ids_gate.lock().await;
    if settled()? {
        return Ok(());
    }
    let (mut new, mut unsure) = (None, None);
    for (of, id) in library.blocking(|l| l.old_ids()).await? {
        match client.ids_renewed(of, &id).await {
            Ok(None) => {}
            Ok(said) => {
                new = said;
                break;
            }
            // it can't tell for this one. another may do.
            Err(e @ Error::Subsonic { .. }) if !e.is_auth_failure() => unsure = Some(e),
            Err(e) => return Err(e),
        }
    }
    if let (None, Some(e)) = (new, unsure) {
        return Err(e);
    }
    library.blocking(move |l| l.settle_ids(&version, new)).await
}

impl Library {
    /// calls `hook` after the library's items got new ids: what an app holds under the old ones moves with
    /// [`Self::new_ids`]. it runs on the writing thread, so it must only signal.
    pub fn on_new_ids(&self, hook: impl Fn() + Send + Sync + 'static) {
        self.inner.ids_hooks.lock().expect("library hooks").push(Box::new(hook));
    }

    /// some of the old ids here, for asking the server about them.
    fn old_ids(&self) -> Result<Vec<(IdOf, String)>> {
        self.read(|c| {
            for (of, table) in [(IdOf::Song, "song"), (IdOf::Playlist, "playlist")] {
                let mut st = c.prepare(&format!("SELECT id FROM {table} WHERE navia_new_id(id) IS NOT NULL ORDER BY random() LIMIT {ASKED}"))?;
                let found: Vec<(IdOf, String)> = st.query_map([], |r| Ok((of, r.get(0)?)))?.collect::<rusqlite::Result<_>>()?;
                if !found.is_empty() {
                    return Ok(found);
                }
            }
            Ok(Vec::new())
        })
    }

    /// `new`: what the server said about one of the old ids here, `None` when there is none or it knows none.
    pub(crate) fn settle_ids(&self, version: &str, new: Option<bool>) -> Result<()> {
        if new == Some(true) {
            self.write_quiet(|tx| {
                put_meta(tx, META_LOOK, Some("1"))?;
                // the covers' addresses have the ids in them, and come with a full pass.
                put_meta(tx, super::sync::META_NEEDS_RECONCILE, Some("1"))
            })?;
        }
        let moved = if new == Some(false) { 0 } else { self.move_ids(new == Some(true))? };
        // noted last, so a move that was cut short goes on at the next read.
        self.set_meta(META_VERSION, Some(version))?;
        if moved > 0 {
            tracing::info!("the server's items have new ids: {moved} entries here follow them");
            self.ids_moved();
        }
        Ok(())
    }

    /// as the library opens, after [`META_LOOK`]: moves what is kept under an old id to the new one, where the library has
    /// the item under that one only.
    pub(crate) fn follow_ids(&self) -> Result<()> {
        if self.meta(META_LOOK)?.is_none() {
            return Ok(());
        }
        let moved = self.move_ids(false)?;
        self.set_meta(META_LOOK, None)?;
        if moved > 0 {
            self.ids_moved();
        }
        Ok(())
    }

    /// gives every item its new id in place, with all that is kept under the old one. `known`: the server has the new ids.
    /// otherwise only what the library already has under the new one moves. the parts are short, as the window may want to
    /// write too, and each is complete: an item and what is kept under it move together.
    fn move_ids(&self, known: bool) -> Result<usize> {
        // on a connection of its own, as it looks through everything.
        let moves = {
            let c = Connection::open(self.path())?;
            super::configure(&c)?;
            find_moves(&c, known)?
        };
        let (mut moved, mut at, mut size) = (0, 0, PART_FIRST);
        while at < moves.len() {
            let kind = moves[at].kind;
            let part = &moves[at..][..moves[at..].iter().take(size).take_while(|m| m.kind == kind).count()];
            let mut began = Instant::now();
            moved += self.write_quiet(|tx| {
                began = Instant::now();
                move_part(tx, kind, part)
            })?;
            let fit = PART.as_secs_f64() / (began.elapsed().as_secs_f64() / part.len() as f64).max(1e-9);
            size = (fit as usize).clamp(size / 2, size * 2).max(1);
            at += part.len();
            std::thread::sleep(BETWEEN_PARTS);
        }
        moved += self.write(|tx| {
            tx.execute_batch("DROP TABLE IF EXISTS temp.new_id")?;
            follow_meta(tx)
        })?;
        Ok(moved)
    }

    /// for ids of another library of this account: the id an item has here, where that is the other form of it. either may
    /// have been read before their server gave everything a new one.
    pub(crate) fn ids_here<'a>(&self, theirs: impl IntoIterator<Item = &'a str>) -> Result<HashMap<String, String>> {
        self.read(|c| {
            let mut older: HashMap<String, String> = HashMap::new();
            for table in ITEMS {
                let mut st = c.prepare(&format!("SELECT new, id FROM (SELECT id, navia_new_id(id) AS new FROM {table}) WHERE new IS NOT NULL"))?;
                for row in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
                    let (new, old) = row?;
                    older.insert(new, old);
                }
            }
            let mut out = HashMap::new();
            for id in theirs {
                let new = canonical(id);
                if has(c, id)? {
                    continue;
                }
                let here = if new != id && has(c, &new)? { Some(new) } else { older.get(&new).filter(|old| *old != id).cloned() };
                out.extend(here.map(|here| (id.to_string(), here)));
            }
            Ok(out)
        })
    }

    /// another set of this account was joined, and its things belong on the screen.
    pub(crate) fn brought_over(&self) {
        self.ids_moved();
    }

    /// waits while the server's answer about its ids is worked in, and keeps the next one waiting.
    pub(crate) fn hold_ids(&self) -> tokio::sync::MutexGuard<'_, ()> {
        loop {
            match self.inner.ids_gate.try_lock() {
                Ok(gate) => return gate,
                Err(_) => std::thread::sleep(BETWEEN_PARTS),
            }
        }
    }

    fn ids_moved(&self) {
        *self.inner.not_recommended.lock().expect("not recommended") = None;
        for hook in self.inner.ids_hooks.lock().expect("library hooks").iter() {
            hook();
        }
        self.contents_changed();
    }

    /// the id the library has an item under, also for one held in memory since before its server changed it.
    pub(crate) fn id_now<'a>(&self, id: &'a str) -> Cow<'a, str> {
        match self.new_ids([id]).ok().and_then(|mut new| new.remove(id)) {
            Some(new) => Cow::Owned(new),
            None => Cow::Borrowed(id),
        }
    }

    /// the new id of each of these the library has under that one only.
    pub fn new_ids<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Result<HashMap<String, String>> {
        let old: Vec<(&str, String)> = ids.into_iter().filter_map(|id| Some((id, renewed(id)?))).collect();
        if old.is_empty() {
            return Ok(HashMap::new());
        }
        self.read(|c| {
            let mut out = HashMap::new();
            for (id, new) in old {
                if moved(c, id, &new)? {
                    out.insert(id.to_string(), new);
                }
            }
            Ok(out)
        })
    }

    /// [`Self::new_ids`] for every text and key in `value`, also behind a prefix as in `album:<id>`. true when it changed.
    pub fn follow_ids_in(&self, value: &mut Value) -> Result<bool> {
        let mut old = Vec::new();
        texts(value, &mut |text| {
            if renewed(id_in(text)).is_some() {
                old.push(id_in(text).to_string());
            }
        });
        let new = self.new_ids(old.iter().map(String::as_str))?;
        if !new.is_empty() {
            rewrite(value, &new);
        }
        Ok(!new.is_empty())
    }
}

/// lists an app keeps that name each item once between them, with the new ids in the old ones' places. an item that is
/// named by its new id too was placed there later, and that counts.
pub fn follow_lists<const N: usize>(lists: [&mut Vec<String>; N], new: &HashMap<String, String>) {
    let here: HashSet<String> = lists.iter().flat_map(|l| l.iter().cloned()).collect();
    for list in lists {
        list.retain(|id| new.get(id).is_none_or(|n| !here.contains(n)));
        for id in list.iter_mut() {
            if let Some(new) = new.get(id) {
                id.clone_from(new);
            }
        }
    }
}

fn has(c: &Connection, id: &str) -> Result<bool> {
    for table in ITEMS {
        if c.prepare_cached(&format!("SELECT 1 FROM {table} WHERE id = ?1"))?.query_row([id], |_| Ok(())).optional()?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn moved(c: &Connection, old: &str, new: &str) -> Result<bool> {
    Ok(has(c, new)? && !has(c, old)?)
}

fn id_in(text: &str) -> &str {
    text.rsplit_once(':').map_or(text, |(_, id)| id)
}

pub(crate) fn texts(value: &Value, on: &mut impl FnMut(&str)) {
    match value {
        Value::String(s) => on(s),
        Value::Array(a) => a.iter().for_each(|v| texts(v, on)),
        Value::Object(o) => o.iter().for_each(|(k, v)| {
            on(k);
            texts(v, on);
        }),
        _ => {}
    }
}

pub(crate) fn rewrite(value: &mut Value, new: &HashMap<String, String>) {
    let follow = |text: &str| {
        let id = id_in(text);
        new.get(id).map(|n| format!("{}{n}", &text[..text.len() - id.len()]))
    };
    match value {
        Value::String(s) => {
            if let Some(n) = follow(s) {
                *s = n;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| rewrite(v, new)),
        Value::Object(o) => {
            o.values_mut().for_each(|v| rewrite(v, new));
            let keys: Vec<(String, String)> = o.keys().filter_map(|k| Some((k.clone(), follow(k)?))).collect();
            for (old, new) in keys {
                let entry = o.remove(&old).unwrap_or_default();
                o.entry(new).or_insert(entry);
            }
        }
        _ => {}
    }
}

/// an item's old id and its new one.
struct Move {
    kind: &'static str,
    old: String,
    new: String,
}

/// what there is to move. `known`: also the library's own rows, as the server has the new ids.
fn find_moves(c: &Connection, known: bool) -> Result<Vec<Move>> {
    let mut moves = Vec::new();
    for kind in ITEMS {
        let mut seen = HashSet::new();
        let mut find = |sql: &str| -> Result<()> {
            for row in c.prepare(sql)?.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
                let (old, new) = row?;
                if seen.insert(old.clone()) {
                    moves.push(Move { kind, old, new });
                }
            }
            Ok(())
        };
        if known {
            find(&format!("SELECT old, new FROM (SELECT id AS old, navia_new_id(id) AS new FROM {kind}) WHERE new IS NOT NULL"))?;
        }
        let kept = KEPT.iter().chain([&LINK]).map(|k| (k.0, k.1, k.2)).chain(LINKS);
        for (_, table, column) in kept.filter(|k| k.0 == kind) {
            find(&format!(
                "SELECT old, new FROM (SELECT old, navia_new_id(old) AS new FROM (SELECT DISTINCT {column} AS old FROM {table}))
                 WHERE new IS NOT NULL AND EXISTS (SELECT 1 FROM {kind} WHERE id = new) AND NOT EXISTS (SELECT 1 FROM {kind} WHERE id = old)"
            ))?;
        }
    }
    Ok(moves)
}

/// what moves one column of a table. the old ids are looked up one by one, as the play log is far longer than a part.
fn follow_sql(table: &str, column: &str, also: &str, only: &str) -> String {
    let only = if only.is_empty() { "1" } else { only };
    format!("UPDATE OR IGNORE {table} AS t SET {column} = (SELECT new FROM temp.new_id WHERE old = t.{column}){also} WHERE t.{column} IN (SELECT old FROM temp.new_id) AND {only}")
}

/// moves these items and every entry kept under them. the library's rows change in place, so nothing points elsewhere. one
/// that is there under both ids keeps its old row for the sync to clear away.
fn move_part(tx: &Transaction, kind: &str, part: &[Move]) -> Result<usize> {
    tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS new_id (old TEXT PRIMARY KEY, new TEXT NOT NULL) WITHOUT ROWID; DELETE FROM temp.new_id; PRAGMA defer_foreign_keys = ON")?;
    {
        let mut st = tx.prepare_cached("INSERT INTO temp.new_id(old, new) VALUES (?1, ?2)")?;
        for m in part {
            st.execute([&m.old, &m.new])?;
        }
    }
    let mut moved = tx.execute(
        &format!("UPDATE {kind} AS t SET id = r.new, data = replace(t.data, r.old, r.new) FROM temp.new_id r WHERE t.id = r.old AND NOT EXISTS (SELECT 1 FROM {kind} x WHERE x.id = r.new)"),
        [],
    )?;
    for (_, table, column) in LINKS.iter().filter(|l| l.0 == kind) {
        let data = format!(", data = replace(t.data, t.{column}, (SELECT new FROM temp.new_id WHERE old = t.{column}))");
        moved += tx.execute(&follow_sql(table, column, &data, ""), [])?;
    }
    for (_, table, column, last) in COUNTS.iter().filter(|c| c.0 == kind) {
        tx.execute(
            &format!(
                "UPDATE {table} AS t SET {last} completions = t.completions + o.completions, early_skips = t.early_skips + o.early_skips, late_skips = t.late_skips + o.late_skips
                 FROM (SELECT r.new, s.* FROM temp.new_id r JOIN {table} s ON s.{column} = r.old) o WHERE t.{column} = o.new"
            ),
            [],
        )?;
    }
    for (_, table, column, only, twice) in KEPT.iter().chain([&LINK]).filter(|k| k.0 == kind) {
        moved += tx.execute(&follow_sql(table, column, "", only), [])?;
        if *twice == Twice::Drop {
            let only = if only.is_empty() { "1" } else { only };
            tx.execute(&format!("DELETE FROM {table} AS t WHERE {only} AND t.{column} IN (SELECT old FROM temp.new_id)"), [])?;
        }
    }
    Ok(moved)
}

fn follow_meta(tx: &Transaction) -> Result<usize> {
    let mut changed = 0;
    for name in META {
        let kept: Vec<(String, String)> = tx.prepare_cached("SELECT key, value FROM meta WHERE key LIKE ?1")?.query_map([name], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        for (key, value) in kept {
            let Ok(mut value) = serde_json::from_str::<Value>(&value) else { continue };
            let mut new = HashMap::new();
            let mut failed = None;
            texts(&value, &mut |text| {
                if let Some(n) = renewed(id_in(text)) {
                    match moved(tx, id_in(text), &n) {
                        Ok(true) => drop(new.insert(id_in(text).to_string(), n)),
                        Ok(false) => {}
                        Err(e) => failed = Some(e),
                    }
                }
            });
            if let Some(e) = failed {
                return Err(e);
            }
            if !new.is_empty() {
                rewrite(&mut value, &new);
                put_meta(tx, &key, Some(&value.to_string()))?;
                changed += 1;
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Artist, MusicFolder, Playlist, Song};
    use crate::library::LibraryConfig;
    use serde_json::json;

    /// as a Navidrome 0.63 made them.
    const A: &str = "9autKHvHixDoYnIUmua4Kl";
    const B: &str = "dp7BT6uagNNv7OcM1j2ZBo";
    const GONE: &str = "iCIca9SyYVLYYNck70VGOC";
    const LIST: &str = "H4fCEhVOirufMKQJUrtTTz";
    const OTHER: &str = "B67X5Uxkm7UMZNQOuRFcTr";
    const ARTIST: &str = "0123456789abcdef0123456789abcdef";

    fn new(id: &str) -> String {
        renewed(id).unwrap()
    }

    /// a library that synced after the server's ids changed.
    fn library(dir: &tempfile::TempDir) -> Library {
        let db = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
        db.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cursor = db.begin_sync("1", None, false).unwrap();
        db.apply_artists("1", &cursor, 1, &[Artist { id: new(ARTIST), name: "Band".into(), ..Default::default() }]).unwrap();
        db.apply_songs("1", &cursor, 2, &[A, B].map(|id| Song { id: new(id), title: "T".into(), ..Default::default() })).unwrap();
        for id in [LIST, OTHER] {
            db.store_playlist(&Playlist { id: new(id), name: "P".into(), ..Default::default() }).unwrap();
        }
        db
    }

    fn rows(db: &Library, sql: &str) -> Vec<String> {
        db.read(|c| {
            let mut st = c.prepare(sql)?;
            let n = st.column_count();
            let rows = st.query_map([], |r| (0..n).map(|i| Ok(r.get::<_, Option<rusqlite::types::Value>>(i)?.map_or("-".into(), |v| match v { rusqlite::types::Value::Integer(n) => n.to_string(), rusqlite::types::Value::Text(t) => t, _ => "-".into() }))).collect::<rusqlite::Result<Vec<String>>>())?;
            Ok(rows.map(|r| r.map(|r| r.join(" "))).collect::<rusqlite::Result<_>>()?)
        })
        .unwrap()
    }

    #[test]
    fn what_was_kept_under_old_ids_comes_back_and_adds_up() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(&dir);
        let (a, b, gone, list, other, artist) = (A, B, GONE, LIST, OTHER, ARTIST);
        let (na, nb, nl, no, nr) = (new(A), new(B), new(LIST), new(OTHER), new(ARTIST));
        let all = format!(
            "INSERT INTO play_event(song_id, artist_id, session, started_ms, origin) VALUES ('{a}', '{artist}', 1, 1, 'user'), ('{na}', '{nr}', 2, 2, 'user'), ('{gone}', NULL, 1, 3, 'user');
             INSERT INTO song_stat VALUES ('{a}', 5, 1, 0, 900, NULL), ('{na}', 2, 0, 1, 700, 600), ('{b}', 3, 0, 0, NULL, NULL), ('{gone}', 9, 0, 0, NULL, NULL);
             INSERT INTO artist_stat VALUES ('{artist}', 4, 1, 1), ('{nr}', 1, 0, 0);
             INSERT INTO unsent_play(song_id, played_at_ms) VALUES ('{b}', 5);
             INSERT INTO not_recommended(kind, id, added_at) VALUES ('song', '{a}', 1), ('song', '{na}', 2), ('artist', '{artist}', 3);
             INSERT INTO autoplay_shown(song_id, lead, shown_ms, mode) VALUES ('{a}', '{b}', 1, 'navia');
             INSERT INTO autoplay_passed VALUES ('{b}', 1);
             INSERT INTO liked_unstarred VALUES ('{b}');
             INSERT INTO liked_sync_base VALUES ('r', '{a}'), ('s', '{gone}');
             INSERT INTO download(song_id, path, size, added_at) VALUES ('{a}', 'aa/a', 1, 1), ('{b}', 'bb/b', 1, 1), ('{nb}', 'cc/b', 1, 1);
             INSERT INTO synced_collection(kind, id, since_ms, complete) VALUES ('playlist', '{list}', 7, 1), ('playlist', '{other}', 8, 1), ('playlist', '{no}', 9, 0);
             INSERT INTO collection_song VALUES ('playlist', '{list}', '{a}'), ('playlist', '{other}', '{b}'), ('playlist', '{no}', '{nb}');
             INSERT INTO playlist_source(playlist_id, service, source_id, two_way) VALUES ('{list}', 'deezer', 'x', 1), ('{other}', 'deezer', 'y', 1), ('{no}', 'deezer', 'z', 1);
             INSERT INTO playlist_source_track VALUES ('{list}', 't');
             INSERT INTO playlist_sync_base(playlist_id, position, remote_id, song_id) VALUES ('{list}', 0, 'r', '{a}'), ('{other}', 0, 's', '{b}');
             INSERT INTO playlist_song VALUES ('{nl}', 0, '{a}', '{{\"id\":\"{a}\"}}');"
        );
        db.write_quiet(|tx| Ok(tx.execute_batch(&all)?)).unwrap();
        db.save_artist_picks(&[ARTIST.into()]).unwrap();
        let told = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        db.on_new_ids({
            let told = told.clone();
            move || {
                told.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        });

        // the second and third time find nothing left to do.
        for _ in 0..3 {
            db.settle_ids("0.64.2", None).unwrap();
            assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert_eq!(rows(&db, "SELECT song_id, artist_id FROM play_event ORDER BY started_ms"), [format!("{na} {nr}"), format!("{na} {nr}"), format!("{gone} -")], "a song that's gone keeps its id");
            let mut stats = [format!("{na} 7 1 1 900 600"), format!("{nb} 3 0 0 - -"), format!("{gone} 9 0 0 - -")];
            stats.sort();
            assert_eq!(rows(&db, "SELECT * FROM song_stat ORDER BY song_id"), stats);
            assert_eq!(rows(&db, "SELECT * FROM artist_stat"), [format!("{nr} 5 1 1")]);
            assert_eq!(rows(&db, "SELECT song_id FROM unsent_play"), [nb.clone()]);
            assert_eq!(rows(&db, "SELECT kind, id, added_at FROM not_recommended ORDER BY added_at"), [format!("song {na} 2"), format!("artist {nr} 3")]);
            assert_eq!(rows(&db, "SELECT song_id, lead FROM autoplay_shown"), [format!("{na} {nb}")]);
            assert_eq!(rows(&db, "SELECT song_id FROM autoplay_passed UNION ALL SELECT song_id FROM liked_unstarred"), [nb.clone(), nb.clone()]);
            assert_eq!(rows(&db, "SELECT * FROM liked_sync_base"), [format!("r {na}"), format!("s {gone}")]);
            assert_eq!(rows(&db, "SELECT song_id, path FROM download ORDER BY path"), [format!("{na} aa/a"), format!("{b} bb/b"), format!("{nb} cc/b")], "a file that's there twice is the download manager's to clear");
            assert_eq!(rows(&db, "SELECT id, since_ms, complete FROM synced_collection ORDER BY since_ms"), [format!("{nl} 7 1"), format!("{no} 9 0")]);
            assert_eq!(rows(&db, "SELECT id, song_id FROM collection_song ORDER BY id = ?1".replace("?1", &format!("'{no}'")).as_str()), [format!("{nl} {na}"), format!("{no} {nb}")]);
            assert_eq!(rows(&db, "SELECT playlist_id, source_id FROM playlist_source ORDER BY source_id"), [format!("{nl} x"), format!("{other} y"), format!("{no} z")]);
            assert_eq!(rows(&db, "SELECT playlist_id, song_id FROM playlist_sync_base ORDER BY remote_id"), [format!("{nl} {na}"), format!("{other} {nb}")], "what another link agreed on never reaches a link made since");
            assert_eq!(rows(&db, "SELECT playlist_id FROM playlist_source_track"), [nl.clone()]);
            assert_eq!(rows(&db, "SELECT song_id, data FROM playlist_song"), [format!("{na} {{\"id\":\"{na}\"}}")]);
            assert_eq!(db.artist_picks().unwrap(), [nr.clone()]);
            assert_eq!(rows(&db, "SELECT count(*) FROM pragma_foreign_key_check"), ["0"]);
        }
    }

    /// each part of a move runs these once, and reading through such a table every time would take minutes.
    #[test]
    fn a_part_looks_its_songs_up_in_the_long_tables() {
        let dir = tempfile::tempdir().unwrap();
        library(&dir)
            .write_quiet(|tx| {
                tx.execute_batch("CREATE TEMP TABLE new_id (old TEXT PRIMARY KEY, new TEXT NOT NULL) WITHOUT ROWID")?;
                for (table, column) in [("play_event", "song_id"), ("song_stat", "song_id"), ("playlist_song", "song_id"), ("collection_song", "song_id"), ("download", "song_id")] {
                    let plan: Vec<String> = tx.prepare(&format!("EXPLAIN QUERY PLAN {}", follow_sql(table, column, "", "")))?.query_map([], |r| r.get(3))?.collect::<rusqlite::Result<_>>()?;
                    assert!(plan.iter().any(|step| step.starts_with("SEARCH t ")), "{table}: {plan:?}");
                }
                Ok(())
            })
            .unwrap();
    }

    /// a table that keeps items by id has to be in one of these lists, so what it keeps isn't lost with the next change.
    #[test]
    fn every_table_with_an_id_is_decided_on() {
        // asked or measured again.
        const FILLS_AGAIN: [(&str, &str); 5] = [("recent_play", "song_id"), ("similar_artist", "artist_id"), ("top_songs", "artist_id"), ("song_edges", "song_id"), ("apple_art", "id")];
        let dir = tempfile::tempdir().unwrap();
        let known: Vec<(&str, &str)> = KEPT.iter().chain([&LINK]).map(|k| (k.1, k.2)).chain(LINKS.map(|l| (l.1, l.2))).chain(FILLS_AGAIN).collect();
        let columns = rows(&library(&dir), "SELECT m.name, c.name FROM sqlite_master m, pragma_table_info(m.name) c WHERE m.type = 'table' AND m.name NOT LIKE 'fts_%'
            AND (c.name IN ('song_id', 'artist_id', 'album_id', 'playlist_id', 'lead') OR c.name = 'id' AND EXISTS (SELECT 1 FROM pragma_table_info(m.name) k WHERE k.name = 'kind'))");
        assert!(columns.len() > 20);
        for column in &columns {
            assert!(known.iter().any(|(t, c)| format!("{t} {c}") == *column), "what happens to {column} when a server gives its items new ids? (KEPT)");
        }
    }

    #[test]
    fn an_old_id_that_is_still_here_or_whose_new_one_isnt_stays() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(&dir);
        let cursor = db.begin_sync("1", None, false).unwrap();
        db.apply_songs("1", &cursor, 1, &[Song { id: A.into(), title: "T".into(), ..Default::default() }]).unwrap();
        db.write_quiet(|tx| Ok(tx.execute_batch(&format!("INSERT INTO unsent_play(song_id, played_at_ms) VALUES ('{A}', 1), ('{GONE}', 2), ('plain', 3)"))?)).unwrap();
        for said in [None, Some(false)] {
            db.settle_ids("0.64.2", said).unwrap();
            assert_eq!(rows(&db, "SELECT song_id FROM unsent_play"), [A, GONE, "plain"]);
        }
        assert_eq!(db.new_ids([A, B, GONE, "plain"]).unwrap(), [(B.to_string(), new(B))].into());
    }

    #[test]
    fn an_apps_own_lists_follow_too() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(&dir);
        let mut kept = json!({"order": [LIST, "x", GONE], "sorts": {LIST: "title:asc", "liked": "added:desc"}, "twice": {LIST: 1, new(LIST): 2}, "source": {"link": format!("playlist:{LIST}")}, "stars": {format!("song:{A}"): true}, "n": 3});
        assert!(db.follow_ids_in(&mut kept).unwrap());
        let (l, a) = (new(LIST), new(A));
        assert_eq!(kept, json!({"order": [l, "x", GONE], "sorts": {&l: "title:asc", "liked": "added:desc"}, "twice": {&l: 2}, "source": {"link": format!("playlist:{l}")}, "stars": {format!("song:{a}"): true}, "n": 3}));
        assert!(!db.follow_ids_in(&mut kept).unwrap());

        // the player still holds the song it had before.
        use crate::engine::playlog::{Origin, record_start};
        let first = record_start(&db, &a, None, Origin::User, 1).unwrap();
        assert_eq!(record_start(&db, A, None, Origin::User, 2).unwrap(), first, "the song that was playing goes on");
        db.set_starred(crate::library::StarTable::Song, A, true).unwrap();
        db.record_play(A, 5).unwrap();
        assert_eq!(rows(&db, "SELECT e.song_id, s.starred IS NOT NULL, s.play_count FROM play_event e JOIN song s ON s.id = e.song_id"), [format!("{a} 1 1")]);

        // something that was still in memory was written meanwhile. the next start finds it, and later ones don't look.
        let wait = |song: &str| db.push_unsent_play(song, 1, 10).unwrap();
        let waiting = || rows(&db, "SELECT song_id FROM unsent_play ORDER BY seq");
        wait(B);
        db.follow_ids().unwrap();
        assert_eq!(waiting(), [B]);
        db.set_meta(META_LOOK, Some("1")).unwrap();
        db.follow_ids().unwrap();
        wait(B);
        db.follow_ids().unwrap();
        assert_eq!(waiting(), [new(B), B.to_string()]);

        let new_ids = db.new_ids([LIST, OTHER]).unwrap();
        let (mut first, mut second) = (vec![LIST.to_string(), "x".into(), OTHER.into()], vec![new(LIST)]);
        follow_lists([&mut first, &mut second], &new_ids);
        assert_eq!((first, second), (vec!["x".to_string(), new(OTHER)], vec![l]), "one named under both stays where it was put last");
    }
}
