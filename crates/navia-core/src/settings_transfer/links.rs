//! which playlists came from a link and how they stay in step, and how Liked Songs merges. the sign-in itself is a
//! secret and never in the file, so two-way ones wait until the account is connected again.

use std::collections::HashSet;

use rusqlite::{Transaction, params};
use serde_json::{Value, json};

use crate::Result;
use crate::client::Playlist;
use crate::library::{Library, put_meta};
use crate::playlist_import::liked_sync::{self, LikedMode};
use crate::playlist_import::sync::{linked_profile, set_linked_profile};

/// the share of the agreed likes that must be in this library for their merge to go on here.
const LIKED_FOUND: f64 = 0.9;

const SOURCE: [&str; 9] = ["playlist_id", "service", "source_id", "name", "owner_name", "owner_picture", "profile_id", "updated_ms", "sync"];

pub fn export(db: &Library) -> Result<Value> {
    let playlists = db.read(|c| {
        let mut tracks = c.prepare("SELECT track_id FROM playlist_source_track WHERE playlist_id = ?1 ORDER BY track_id")?;
        let mut st = c.prepare(&format!("SELECT {}, two_way FROM playlist_source ORDER BY playlist_id", SOURCE.join(", ")))?;
        let mut rows = st.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            let tracks: Vec<String> = tracks.query_map([&id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            let text = |i| r.get::<_, Option<String>>(i);
            out.push(json!({
                "playlist_id": id, "service": text(1)?, "source_id": text(2)?, "name": text(3)?, "owner_name": text(4)?, "owner_picture": text(5)?, "profile_id": text(6)?,
                "updated_ms": r.get::<_, i64>(7)?, "sync": r.get::<_, bool>(8)?, "two_way": r.get::<_, bool>(9)?, "tracks": tracks,
            }));
        }
        Ok(out)
    })?;
    let mode = match liked_sync::chosen_mode(db) {
        LikedMode::Off => "off",
        LikedMode::Sync => "sync",
        LikedMode::TwoWay => "two_way",
    };
    Ok(json!({ "profile": linked_profile(db), "playlists": playlists, "liked_mode": mode, "liked_base": liked_sync::agreed(db) }))
}

pub fn playlist_ids(section: &Value) -> impl Iterator<Item = &str> {
    section.get("playlists").and_then(Value::as_array).into_iter().flatten().filter_map(|link| link.get("playlist_id")?.as_str())
}

/// makes the links here the file's, for playlists `username` owns. what both sides of a two-way one last agreed on is never
/// taken from the file: it's as old as the file, and a song it has that came back since would look removed. a link that is
/// the same here goes on from what it agreed on itself, and any other starts as if switched on now, when the first sync only
/// adds. true when a two-way one came in, which needs its account connected.
pub fn import(db: &Library, section: &Value, username: &str) -> Result<bool> {
    if let Some(profile) = section.get("profile") {
        set_linked_profile(db, serde_json::from_value(profile.clone()).ok().as_ref())?;
    }
    let liked = import_liked(db, section)?;
    let Some(links) = section.get("playlists").and_then(Value::as_array) else { return Ok(liked) };
    let playlists = db.write_quiet(|tx| {
        let mine = owned(tx, username)?;
        let links: Vec<Link> = links.iter().filter_map(Link::read).filter(|link| mine.contains(link.playlist)).collect();
        let kept: HashSet<&str> = links.iter().map(|link| link.playlist).collect();
        for gone in ids(tx, "SELECT playlist_id FROM playlist_source")?.iter().filter(|id| !kept.contains(id.as_str())) {
            unlink(tx, gone)?;
        }
        for link in &links {
            link.write(tx)?;
        }
        Ok(links.iter().any(|link| link.two_way))
    })?;
    Ok(liked || playlists)
}

fn ids(tx: &Transaction, sql: &str) -> Result<HashSet<String>> {
    Ok(tx.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// another user's public playlist is listed too, and can't be changed from here.
fn owned(tx: &Transaction, username: &str) -> Result<HashSet<String>> {
    let mut st = tx.prepare("SELECT data FROM playlist")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.iter().filter_map(|data| serde_json::from_str::<Playlist>(data).ok()).filter(|p| p.is_owned(username, None)).map(|p| p.id).collect())
}

/// the playlist and its source both stay as they are.
fn unlink(tx: &Transaction, playlist: &str) -> Result<()> {
    for table in ["playlist_source", "playlist_source_track", "playlist_sync_base"] {
        tx.execute(&format!("DELETE FROM {table} WHERE playlist_id = ?1"), [playlist])?;
    }
    Ok(())
}

struct Link<'a> {
    playlist: &'a str,
    service: &'a str,
    source: &'a str,
    sync: bool,
    two_way: bool,
    entry: &'a Value,
}

impl<'a> Link<'a> {
    fn read(entry: &'a Value) -> Option<Self> {
        let text = |key: &str| entry.get(key).and_then(Value::as_str);
        let flag = |key: &str| entry.get(key).and_then(Value::as_bool).unwrap_or(false);
        let service = text("service").filter(|s| matches!(*s, "spotify" | "deezer"))?;
        Some(Self { playlist: text("playlist_id")?, service, source: text("source_id")?, sync: flag("sync"), two_way: flag("two_way") && service == "spotify", entry })
    }

    fn write(&self, tx: &Transaction) -> Result<()> {
        let text = |key: &str| self.entry.get(key).and_then(Value::as_str);
        let same = tx.execute("UPDATE playlist_source SET sync = ?5 WHERE playlist_id = ?1 AND service = ?2 AND source_id = ?3 AND two_way = ?4", params![self.playlist, self.service, self.source, self.two_way, self.sync])? > 0;
        if !same {
            unlink(tx, self.playlist)?;
            // without `source_revision`, so the next sync compares both sides in full.
            tx.execute(
                "INSERT INTO playlist_source(playlist_id, service, source_id, name, owner_name, owner_picture, profile_id, updated_ms, sync, two_way) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![self.playlist, self.service, self.source, text("name").unwrap_or_default(), text("owner_name").unwrap_or_default(), text("owner_picture"), text("profile_id"), self.entry.get("updated_ms").and_then(Value::as_i64).unwrap_or(0), self.sync, self.two_way],
            )?;
        }
        // songs taken from the source once, so one removed by hand doesn't come back.
        let mut st = tx.prepare_cached("INSERT OR IGNORE INTO playlist_source_track(playlist_id, track_id) VALUES (?1, ?2)")?;
        for track in self.entry.get("tracks").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            st.execute([self.playlist, track])?;
        }
        Ok(())
    }
}

/// the file's way of merging Liked Songs, unless it's the one here already. one way goes on from the likes the file has
/// handled, so a favorite taken back by hand doesn't return. both ways starts with nothing agreed, so its first merge only adds.
/// with most of the agreed songs missing, this isn't the library the file is from.
fn import_liked(db: &Library, section: &Value) -> Result<bool> {
    let (mode, name) = match section.get("liked_mode").and_then(Value::as_str) {
        Some("off") => (LikedMode::Off, None),
        Some("sync") => (LikedMode::Sync, Some("sync")),
        Some("two_way") => (LikedMode::TwoWay, Some("two_way")),
        _ => return Ok(false),
    };
    if liked_sync::chosen_mode(db) == mode {
        return Ok(mode == LikedMode::TwoWay);
    }
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
    let pairs: Vec<(Option<String>, Option<String>)> = section.get("liked_base").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_array).map(|p| (text(p.first()), text(p.get(1)))).collect();
    db.write_quiet(|tx| {
        let songs = ids(tx, "SELECT id FROM song")?;
        let agreed = pairs.iter().filter_map(|(_, song)| song.as_ref()).collect::<Vec<_>>();
        let found = agreed.iter().filter(|id| songs.contains(**id)).count();
        if mode != LikedMode::Off && (found as f64) < LIKED_FOUND * agreed.len() as f64 {
            return Ok(false);
        }
        put_meta(tx, liked_sync::MODE_KEY, name)?;
        tx.execute("DELETE FROM liked_sync_base", [])?;
        tx.execute("DELETE FROM liked_unstarred", [])?;
        let mut st = tx.prepare("INSERT INTO liked_sync_base(remote_id, song_id) VALUES (?1, ?2)")?;
        for (remote, song) in pairs.iter().filter(|_| mode == LikedMode::Sync) {
            let song = song.as_ref().filter(|id| songs.contains(*id));
            if remote.is_some() || song.is_some() {
                st.execute(params![remote, song])?;
            }
        }
        Ok(mode == LikedMode::TwoWay)
    })
}
