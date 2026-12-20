//! which data on this computer is an account's. each set has the folder, and the key for everything else, it got at its
//! first address and name, as it always did. the account's id in Navidrome is kept in the set's own library, so a sign-in
//! at another address or under a new name finds it again, and [`Led`] then leads from there to it. nothing is renamed, so
//! an older version still finds every set where it left it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use futures_util::StreamExt;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::client::account_id::canonical;
use crate::client::{Client, ClientConfig, Credentials};
use crate::error::{Error, codes};
use crate::library::{Library, put_meta};
use crate::library::new_ids::META_LOOK;
use crate::private_file;

/// beside the sets' folders, only once an address doesn't lead to the set named after it.
const LED: &str = "accounts.json";
const LIBRARY: &str = "library.sqlite";
const DOWNLOADS: &str = "downloads";
pub(crate) const META_ID: &str = "account_id";
pub(crate) const META_ADDRESS: &str = "account_address";
pub(crate) const META_JOINED: &str = "account_joined";
/// a sign-in goes on without the id after this long.
const LOGIN_WAIT: Duration = Duration::from_secs(12);
/// songs asked for to tell whether a library is the server's, and how long that may take.
const SAMPLE: usize = 20;
const SAMPLE_AT_ONCE: usize = 5;
const SAMPLE_WAIT: Duration = Duration::from_secs(15);

type Map = BTreeMap<String, String>;

fn address_key(url: &str, username: &str) -> String {
    Credentials::new(username, "").account_key(url)
}

fn is_key(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// the two are apart because a name can go to someone else: the address then leads to the new person's set, while the one
/// named after it stays the first person's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Led {
    /// address key to the set used there.
    addresses: Map,
    /// a set whose history and downloads went into another of the same account, to that one.
    joined: Map,
}

impl Led {
    fn read(root: &Path) -> Self {
        let mut led: Self = std::fs::read(root.join(LED)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for map in [&mut led.addresses, &mut led.joined] {
            map.retain(|from, to| is_key(from) && is_key(to) && from != to);
        }
        led
    }

    /// leads `addresses` to the set `to`, which takes over the sets in `joined` with every address they had.
    fn lead(root: &Path, addresses: &[String], joined: &[String], to: &str) -> Result<()> {
        let before = Self::read(root);
        let mut led = before.clone();
        for set in joined.iter().filter(|set| *set != to) {
            // the address it's named after, unless that is someone else's by now.
            led.addresses.entry(set.clone()).or_insert_with(|| set.clone());
            led.joined.insert(set.clone(), set.clone());
            for leads in led.addresses.values_mut().chain(led.joined.values_mut()).filter(|leads| *leads == set) {
                *leads = to.to_string();
            }
        }
        led.joined.remove(to);
        led.addresses.extend(addresses.iter().map(|a| (a.clone(), to.to_string())));
        led.addresses.retain(|from, to| from != to);
        if led == before {
            return Ok(());
        }
        Ok(private_file::replace(&root.join(LED), serde_json::to_string_pretty(&led).unwrap_or_default().as_bytes())?)
    }
}

/// the key of the data this login uses, in the folder `root` that holds every account's. never asks the server.
pub fn data_key(root: &Path, url: &str, username: &str) -> String {
    let address = address_key(url, username);
    Led::read(root).addresses.remove(&address).unwrap_or(address)
}

/// a set that isn't open, read without changing it.
struct Set {
    key: String,
    id: Option<String>,
    plays: i64,
    used_ms: u64,
}

fn library_of(root: &Path, key: &str) -> PathBuf {
    root.join(key).join(LIBRARY)
}

/// an older version's library stays as it is, so it's never opened to write.
fn look(path: &Path) -> Option<Connection> {
    let wal = path.with_extension("sqlite-wal");
    let settled = std::fs::metadata(&wal).map_or(true, |m| m.len() == 0);
    let mut uri = url::Url::from_file_path(path).ok()?;
    uri.set_query(Some(if settled { "mode=ro&immutable=1" } else { "mode=ro" }));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = path.is_file().then(|| Connection::open_with_flags(uri.as_str(), flags).ok())??;
    conn.busy_timeout(Duration::from_secs(5)).ok()?;
    Some(conn)
}

fn changed_ms(path: &Path) -> u64 {
    let at = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    at(path).max(at(&path.with_extension("sqlite-wal")))
}

fn read_set(root: &Path, key: &str) -> Option<Set> {
    let path = library_of(root, key);
    let conn = look(&path)?;
    let id = conn.query_row("SELECT value FROM meta WHERE key = ?1", [META_ID], |r| r.get(0)).optional().ok()?;
    let plays = conn.query_row("SELECT count(*) FROM play_event WHERE ended IS NOT NULL", [], |r| r.get(0)).unwrap_or(0);
    Some(Set { key: key.to_string(), id, plays, used_ms: changed_ms(&path) })
}

/// the sets of the account `id` that no other took over, the last used first.
fn sets_of(root: &Path, id: &str) -> Vec<Set> {
    let joined = Led::read(root).joined;
    let names = std::fs::read_dir(root).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
    let mut sets: Vec<Set> = names.filter(|n| is_key(n) && !joined.contains_key(n)).filter_map(|key| read_set(root, &key)).filter(|s| s.id.as_deref() == Some(id)).collect();
    sets.sort_by_key(|s| std::cmp::Reverse(s.used_ms));
    sets
}

fn sample(conn: &Connection) -> Vec<String> {
    let spread = format!("SELECT id FROM song WHERE (rowid - (SELECT min(rowid) FROM song)) % max((SELECT count(*) FROM song) / {SAMPLE}, 1) = 0 ORDER BY rowid LIMIT {SAMPLE}");
    conn.prepare(&spread).and_then(|mut st| st.query_map([], |r| r.get(0))?.collect()).unwrap_or_default()
}

/// whether most songs of that library are on this server. `None` when it can't be told.
async fn has_songs_of(client: &Client, path: &Path) -> Option<bool> {
    let ids = sample(&look(path)?);
    if ids.is_empty() {
        return None;
    }
    let of = ids.len();
    let asked = futures_util::stream::iter(ids).map(|id| async move {
        // the server may have written its ids anew since.
        let now = Some(canonical(&id)).filter(|now| *now != id);
        for id in [Some(id), now].into_iter().flatten() {
            match client.song(&id).await {
                Ok(_) => return Some(true),
                Err(Error::Subsonic { code: codes::NOT_FOUND, .. }) => {}
                Err(_) => return None,
            }
        }
        Some(false)
    });
    let found: Option<Vec<bool>> = tokio::time::timeout(SAMPLE_WAIT, asked.buffer_unordered(SAMPLE_AT_ONCE).collect::<Vec<_>>()).await.ok()?.into_iter().collect();
    Some(found?.iter().filter(|f| **f).count() * 2 >= of)
}

/// a login the server accepted, to open its library with.
pub struct SignedIn {
    client: Client,
}

impl SignedIn {
    /// the client to go on with, in the same native session.
    pub fn client(&self, config: ClientConfig) -> Result<Client> {
        self.client.continued(config)
    }
}

/// before the library of a login that was just accepted is opened: finds the account's data and leads this address to it.
/// where the id can't be had, the address and name decide as before.
pub async fn sign_in(root: &Path, url: &str, username: &str, password: &str) -> Result<SignedIn> {
    let client = Client::new(ClientConfig::new(url, Credentials::new(username, password)).read_only())?;
    match tokio::time::timeout(LOGIN_WAIT, client.ask_account_id()).await.ok().flatten() {
        Some(id) => settle(root, &client, &id).await?,
        None => tracing::info!("no account id from this server, its address and the name decide"),
    }
    Ok(SignedIn { client })
}

async fn settle(root: &Path, client: &Client, id: &str) -> Result<()> {
    let typed = client.credentials().username().to_string();
    let address = address_key(client.base_url(), &typed);
    let here = read_set(root, &data_key(root, client.base_url(), &typed));
    let here_key = here.as_ref().map(|h| h.key.clone());
    let spelled = client.account_name().filter(|name| *name != typed);
    let mut addresses = vec![address.clone()];
    let mut sets = Vec::new();
    for set in sets_of(root, id) {
        // one copied with its server and given other music since is another library. when the server can't tell, the set of
        // this address stays in use, and [`note`] compares the two at a later start.
        if here_key.as_ref() == Some(&set.key) || has_songs_of(client, &library_of(root, &set.key)).await == Some(true) {
            sets.push(set);
        }
    }
    let (mut without_id, mut other) = (Vec::new(), None);
    match here {
        Some(here) if here.id.is_none() => without_id.push(here),
        Some(here) if here.id.as_deref() != Some(id) => other = Some(here),
        _ => {}
    }
    if let Some(name) = spelled {
        addresses.push(address_key(client.base_url(), &name));
        without_id.extend(read_set(root, &data_key(root, client.base_url(), &name)).filter(|s| s.id.is_none() && here_key.as_ref() != Some(&s.key)));
    }
    if sets.is_empty() && without_id.len() == 1 {
        sets.append(&mut without_id);
    }
    // next to another set, one without an id may be from a server that was at this address before.
    for set in without_id {
        match has_songs_of(client, &library_of(root, &set.key)).await {
            Some(true) => sets.push(set),
            Some(false) => {}
            None if here_key.as_ref() == Some(&set.key) => return Ok(()),
            None => {}
        }
    }
    let Some(used) = sets.iter().max_by_key(|s| (s.plays, s.id.is_some(), s.used_ms)).map(|s| s.key.clone()) else {
        let Some(other) = other else { return Ok(()) };
        // a new id where another account's data is. on the same server the name went to someone else. on a server set up
        // again it's still this person's.
        if has_songs_of(client, &library_of(root, &other.key)).await == Some(true) {
            let new = format!("{:x}", md5::compute(format!("{address}\0{id}")));
            return Led::lead(root, &[address], &[], &new);
        }
        return Ok(());
    };
    let rest: Vec<String> = sets.into_iter().map(|s| s.key).filter(|k| *k != used).collect();
    Led::lead(root, &addresses, &rest, &used)
}

/// before a settings file is saved or read: the account's id, with one login when none has said it yet.
pub async fn learn(client: &Client, db: &Library) {
    if db.meta(META_ID).is_ok_and(|id| id.is_none()) {
        let _ = tokio::time::timeout(LOGIN_WAIT, client.ask_account_id()).await;
    }
}

/// once the library of `client`'s login is open and before anything else reads it: keeps the account's id as soon as a login
/// says it.
pub fn opened(root: &Path, client: &Client, db: &Library) {
    let key = data_key(root, client.base_url(), client.credentials().username());
    if let Err(e) = moved_here(db, &key, &address_key(client.base_url(), client.credentials().username())) {
        tracing::warn!("noting this address: {e}");
    }
    let (folder, set, library) = (root.to_path_buf(), key.clone(), db.clone());
    client.on_account_id(move |id| {
        if let Err(e) = note(&folder, &set, &library, id) {
            tracing::warn!("noting the account's id: {e}");
        }
    });
}

/// once the window is up and off its thread, as it can take seconds: what is still in sets this one replaced comes over, and
/// what is left under old ids follows.
pub fn bring_over(db: &Library) {
    let Some((root, key)) = db.path().parent().and_then(|set| Some((set.parent()?, set.file_name()?.to_str()?))) else { return };
    let _gate = db.hold_ids();
    let mut came = false;
    for (from, _) in Led::read(root).joined.into_iter().filter(|(_, to)| to == key) {
        match join(root, &from, key, db) {
            Ok(joined) => came |= joined,
            Err(e) => tracing::warn!("joining an older set of this account: {e}"),
        }
    }
    if let Err(e) = db.follow_ids() {
        tracing::warn!("moving what is kept under old ids: {e}");
    }
    if came {
        db.brought_over();
    }
}

/// at another address than last time, two-way lists start over with nothing agreed, so their first sync there only adds.
fn moved_here(db: &Library, key: &str, address: &str) -> Result<()> {
    let last = db.meta(META_ADDRESS)?;
    if last.as_deref() == Some(address) {
        return Ok(());
    }
    // a set is named after the address it was first used at.
    if last.as_deref().unwrap_or(key) != address {
        start_links_over(db)?;
    }
    db.set_meta(META_ADDRESS, Some(address))
}

fn start_links_over(db: &Library) -> Result<()> {
    use crate::playlist_import::liked_sync::{LikedMode, chosen_mode};
    let liked = chosen_mode(db) == LikedMode::TwoWay;
    db.write_quiet(|tx| {
        tx.execute_batch("UPDATE playlist_source SET source_revision = NULL WHERE two_way = 1; DELETE FROM playlist_sync_base")?;
        if liked {
            tx.execute_batch("DELETE FROM liked_sync_base; DELETE FROM liked_unstarred")?;
        }
        Ok(())
    })
}

/// a login said the id of the account whose set is open.
fn note(root: &Path, key: &str, db: &Library, id: &str) -> Result<()> {
    match db.meta(META_ID)? {
        Some(known) if known == id => return Ok(()),
        Some(_) => start_links_over(db)?,
        None => {
            // the sign-in couldn't learn the id, and the account has data from another address: from the next start on
            // they're one. a library still being read can't be compared yet, the next login tries again.
            let Some(theirs) = sets_of(root, id).into_iter().find(|s| s.key != key) else { return db.set_meta(META_ID, Some(id)) };
            if !db.synced_once() {
                return Ok(());
            }
            // one that can't be read now is compared at a later start. one without songs has nothing in common.
            let Some(songs) = look(&library_of(root, &theirs.key)).map(|c| sample(&c)) else { return Ok(()) };
            let other_form = db.ids_here(songs.iter().map(String::as_str))?;
            let here = songs.iter().filter(|s| other_form.contains_key(*s) || db.song(s).ok().flatten().is_some()).count();
            if !songs.is_empty() && here * 2 >= songs.len() {
                let mine = read_set(root, key).map_or(0, |s| s.plays);
                let (from, to) = if mine > theirs.plays { (theirs.key.as_str(), key) } else { (key, theirs.key.as_str()) };
                Led::lead(root, &[], &[from.to_string()], to)?;
                if to != key {
                    return Ok(());
                }
            }
        }
    }
    db.set_meta(META_ID, Some(id))
}

/// brings the history, Suggest Less, waiting plays and downloads of the set `from` into the one open, and the first time also
/// what this one has none of. `from` keeps everything but the files moved. done again whenever an older version used it since,
/// and after a crash: only what is new there is added. true when it was looked through.
fn join(root: &Path, from: &str, key: &str, db: &Library) -> Result<bool> {
    let path = library_of(root, from);
    let (state, now) = (changed_ms(&path).to_string(), crate::dates::now_ms());
    let mut joined: Map = db.meta(META_JOINED)?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    // as of which change, and when.
    let last = joined.get(from).and_then(|at| at.split_once(' ')).map(|(state, when)| (state.to_string(), when.parse().unwrap_or(0)));
    if last.as_ref().is_some_and(|(at, _)| *at == state) {
        return Ok(false);
    }
    let Some(theirs) = look(&path) else { return Ok(false) };
    let since = last.map(|(_, when)| when);
    crate::settings_transfer::join_history(db, &theirs, now, since)?;
    join_waiting_plays(db, &theirs, since)?;
    if since.is_none() {
        take_where_none(db, &theirs)?;
    }
    // the table came with the last change to how downloads are kept.
    if has_table(&theirs, "synced_collection")? {
        move_downloads(&theirs, &root.join(from).join(DOWNLOADS), &root.join(key).join(DOWNLOADS), db)?;
    }
    joined.insert(from.to_string(), format!("{state} {now}"));
    db.set_meta(META_LOOK, Some("1"))?;
    db.set_meta(META_JOINED, Some(&serde_json::to_string(&joined).unwrap_or_default()))?;
    Ok(true)
}

/// plays heard there that never reached the server. after the first time only later ones, as the others may be sent by now.
fn join_waiting_plays(db: &Library, theirs: &Connection, since: Option<i64>) -> Result<()> {
    let waiting: Vec<(String, i64)> = theirs.prepare("SELECT song_id, played_at_ms FROM unsent_play WHERE played_at_ms > ?1 ORDER BY seq")?.query_map([since.unwrap_or(-1)], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let here = db.ids_here(waiting.iter().map(|w| w.0.as_str()))?;
    db.write_quiet(|tx| {
        let mut st = tx.prepare("INSERT INTO unsent_play(song_id, played_at_ms) SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM unsent_play WHERE song_id = ?1 AND played_at_ms = ?2)")?;
        for (song, at) in &waiting {
            st.execute(params![here.get(song).unwrap_or(song), at])?;
        }
        Ok(())
    })
}

/// linked playlists, how Liked Songs is merged and the artists picked, each only where this set has none. a link starts with
/// nothing agreed, so its first sync only adds.
fn take_where_none(db: &Library, theirs: &Connection) -> Result<()> {
    type Link = (String, String, String, String, String, Option<String>, Option<String>, i64, bool, bool);
    // an older version's library can lack the table or a column of it.
    let links: Vec<Link> = match theirs.prepare("SELECT playlist_id, service, source_id, name, owner_name, owner_picture, profile_id, updated_ms, sync, two_way FROM playlist_source") {
        Ok(mut st) => st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))?.collect::<rusqlite::Result<_>>()?,
        Err(_) => Vec::new(),
    };
    let here = db.ids_here(links.iter().map(|l| l.0.as_str()))?;
    let mut tracks = if links.is_empty() { None } else { Some(theirs.prepare("SELECT track_id FROM playlist_source_track WHERE playlist_id = ?1")?) };
    let kept = |name: &str| theirs.query_row("SELECT value FROM meta WHERE key = ?1", [name], |r| r.get::<_, String>(0)).optional();
    let mut metas = Vec::new();
    for name in [crate::playlist_import::liked_sync::MODE_KEY, "artist_picks", "import_linked_profile"] {
        let Some(value) = kept(name)? else { continue };
        let mut value = value;
        if let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&value) {
            let mut ids = Vec::new();
            crate::library::new_ids::texts(&json, &mut |t| ids.push(t.to_string()));
            let ids = db.ids_here(ids.iter().map(String::as_str))?;
            if !ids.is_empty() {
                crate::library::new_ids::rewrite(&mut json, &ids);
                value = json.to_string();
            }
        }
        metas.push((name, value));
    }
    db.write_quiet(|tx| {
        for link in &links {
            let playlist = here.get(&link.0).unwrap_or(&link.0);
            let new = tx.execute(
                "INSERT OR IGNORE INTO playlist_source(playlist_id, service, source_id, name, owner_name, owner_picture, profile_id, updated_ms, sync, two_way) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![playlist, link.1, link.2, link.3, link.4, link.5, link.6, link.7, link.8, link.9],
            )?;
            if let (1, Some(tracks)) = (new, &mut tracks) {
                for track in tracks.query_map([&link.0], |r| r.get::<_, String>(0))? {
                    tx.execute("INSERT OR IGNORE INTO playlist_source_track(playlist_id, track_id) VALUES (?1, ?2)", params![playlist, track?])?;
                }
            }
        }
        for (name, value) in &metas {
            if !tx.query_row("SELECT EXISTS (SELECT 1 FROM meta WHERE key = ?1)", [name], |r| r.get::<_, bool>(0))? {
                put_meta(tx, name, Some(value))?;
            }
        }
        Ok(())
    })
}

/// each file is written down here before it moves, so a crash leaves it in one place or the other with the way to it known.
fn move_downloads(theirs: &Connection, from: &Path, to: &Path, db: &Library) -> Result<()> {
    type Row = (String, String, i64, i64, Option<String>, Option<i64>, bool);
    let mut st = theirs.prepare("SELECT song_id, path, size, added_at, quality_format, quality_kbps, single FROM download")?;
    let rows: Vec<Row> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?.collect::<rusqlite::Result<_>>()?;
    let is_whole = |p: &Path, size: u64| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == size);
    let renumbered = db.ids_here(rows.iter().map(|r| r.0.as_str()))?;
    let mut left = 0;
    for (song, path, size, added, format, kbps, single) in rows {
        let song = renumbered.get(&song).cloned().unwrap_or(song);
        let (old, new) = (from.join(&path), to.join(&path));
        let whole = |p: &Path| is_whole(p, size as u64);
        if !plain_path(&path) {
            continue;
        }
        if let Some(kept) = db.download_path(&song)?.map(|p| to.join(p)).filter(|p| p.is_file()) {
            let one = std::slice::from_ref(&song);
            // the older set's copy would only take space where nothing shows it.
            if db.downloaded_among(one)?.get(&song).is_some_and(|size| is_whole(&kept, *size)) {
                if single {
                    db.download_set_single(one, true)?;
                }
                if let Err(e) = std::fs::remove_file(&old)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!("a second copy of a download stays: {e}");
                }
            }
            continue;
        }
        if !(whole(&old) || whole(&new)) {
            continue;
        }
        db.write_quiet(|tx| {
            tx.execute(
                "INSERT INTO download(song_id, path, size, added_at, quality_format, quality_kbps, single) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(song_id) DO UPDATE SET path = excluded.path, size = excluded.size, added_at = excluded.added_at, quality_format = excluded.quality_format, quality_kbps = excluded.quality_kbps, single = excluded.single",
                params![song, path, size, added, format, kbps, single],
            )?;
            Ok(())
        })?;
        if whole(&old)
            && let Err(e) = new.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(&old, &new))
        {
            tracing::warn!("a download of an older set stays there for now: {e}");
            left += 1;
        }
    }
    let collections: Vec<(String, String, i64)> = theirs.prepare("SELECT kind, id, since_ms FROM synced_collection")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let songs: Vec<(String, String, String)> = theirs.prepare("SELECT kind, id, song_id FROM collection_song")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    db.write_quiet(|tx| {
        for (kind, id, since) in &collections {
            // one that is kept here already has its own list of songs.
            if tx.execute("INSERT OR IGNORE INTO synced_collection(kind, id, since_ms) VALUES (?1, ?2, ?3)", params![kind, id, since])? == 1 {
                for (_, _, song) in songs.iter().filter(|(k, i, _)| k == kind && i == id) {
                    tx.execute("INSERT OR IGNORE INTO collection_song(kind, id, song_id) VALUES (?1, ?2, ?3)", [kind, id, song])?;
                }
            }
        }
        Ok(())
    })?;
    if left > 0 { Err(std::io::Error::other(format!("{left} downloads couldn't be moved")).into()) } else { Ok(()) }
}

pub(crate) fn has_table(conn: &Connection, name: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [name], |r| r.get(0))?)
}

fn plain_path(path: &str) -> bool {
    Path::new(path).components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::*;
    use crate::client::{MusicFolder, Song};
    use crate::engine::playlog::{Ended, Origin, record_end, record_start};
    use crate::library::LibraryConfig;
    use crate::library::not_recommended::NotRecommendedKind;

    const OLD_ID: &str = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
    const ID: &str = "7rke2SAWaicSeSYzkhww6R";
    const T0: i64 = 1_700_000_000_000;

    /// a server with these songs, whose native login gives each name its id, or refuses everyone without any.
    async fn server(songs: &[&str], ids: &[(&str, &str)]) -> MockServer {
        let server = MockServer::start().await;
        let songs: Vec<String> = songs.iter().map(|s| s.to_string()).collect();
        Mock::given(path_regex("^/rest/.*$"))
            .respond_with(move |r: &Request| {
                let id = r.url.query_pairs().find(|(k, _)| k == "id").map(|(_, v)| v.into_owned()).unwrap_or_default();
                let body = match r.url.path() {
                    "/rest/getSong" if songs.contains(&id) => json!({"status": "ok", "version": "1.16.1", "song": {"id": id, "title": id}}),
                    "/rest/getSong" => json!({"status": "failed", "version": "1.16.1", "error": {"code": 70, "message": "not found"}}),
                    _ => json!({"status": "ok", "version": "1.16.1", "type": "navidrome", "serverVersion": "0.64.2"}),
                };
                ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": body}))
            })
            .mount(&server)
            .await;
        log_ins(&server, ids).await;
        server
    }

    async fn log_ins(server: &MockServer, ids: &[(&str, &str)]) {
        let ids: HashMap<String, (String, String)> = ids.iter().map(|(name, id)| (name.to_lowercase(), (name.to_string(), id.to_string()))).collect();
        Mock::given(method("POST"))
            .and(path("/auth/login"))
            .respond_with(move |r: &Request| {
                let asked: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                match ids.get(&asked["username"].as_str().unwrap().to_lowercase()) {
                    Some((name, id)) => ResponseTemplate::new(200).set_body_json(json!({"token": "jwt", "id": id, "username": name})),
                    None => ResponseTemplate::new(403),
                }
            })
            .mount(server)
            .await;
    }

    struct Place(tempfile::TempDir);

    impl Place {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn root(&self) -> &Path {
            self.0.path()
        }

        fn db(&self, key: &str) -> Library {
            Library::open(&LibraryConfig { path: library_of(self.root(), key) }).unwrap()
        }

        /// a set with these songs and a play of each at those times, left closed.
        fn set(&self, url: &str, name: &str, songs: &[&str], plays: &[(&str, i64)], id: Option<&str>) -> String {
            let key = address_key(url, name);
            let db = self.db(&key);
            fill(&db, songs);
            for (song, at) in plays {
                play(&db, song, *at);
            }
            db.set_meta(META_ID, id).unwrap();
            key
        }

        /// what an app does when someone signs in.
        async fn sign_in(&self, server: &MockServer, name: &str) -> (String, Library) {
            let url = server.uri();
            let signed_in = sign_in(self.root(), &url, name, "pw").await.unwrap();
            let client = signed_in.client(ClientConfig::new(&url, Credentials::new(name, "pw"))).unwrap();
            self.open(&client)
        }

        /// what an app does at every start.
        fn open(&self, client: &Client) -> (String, Library) {
            let key = data_key(self.root(), client.base_url(), client.credentials().username());
            let db = self.db(&key);
            opened(self.root(), client, &db);
            bring_over(&db);
            (key, db)
        }

        fn rows(&self, key: &str, sql: &str) -> Vec<String> {
            self.db(key)
                .read(|c| {
                    let mut st = c.prepare(sql)?;
                    let n = st.column_count();
                    let rows = st.query_map([], |r| (0..n).map(|i| Ok(format!("{:?}", r.get::<_, rusqlite::types::Value>(i)?))).collect::<rusqlite::Result<Vec<_>>>())?;
                    Ok(rows.map(|r| r.map(|r| r.join(" "))).collect::<rusqlite::Result<_>>()?)
                })
                .unwrap()
        }

        fn file(&self, key: &str, name: &str) -> PathBuf {
            self.root().join(key).join(DOWNLOADS).join(name)
        }
    }

    fn fill(db: &Library, songs: &[&str]) {
        db.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cursor = db.begin_sync("1", None, false).unwrap();
        let songs: Vec<Song> = songs.iter().map(|id| Song { id: (*id).into(), title: format!("Title {id}"), artist: Some("A".into()), ..Default::default() }).collect();
        db.apply_songs("1", &cursor, songs.len() as u32, &songs).unwrap();
        db.set_meta("last_completed_at", Some("1")).unwrap();
    }

    fn play(db: &Library, song: &str, at: i64) {
        let row = record_start(db, song, Some(200_000), Origin::User, at).unwrap();
        record_end(db, row, 200_000, Ended::Finished, false, at + 200_000).unwrap();
    }

    fn plays(db: &Library) -> Vec<(String, i64)> {
        db.read(|c| Ok(c.prepare("SELECT song_id, started_ms FROM play_event ORDER BY started_ms")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)).unwrap()
    }

    fn finished(db: &Library, song: &str) -> i64 {
        db.read(|c| Ok(c.query_row("SELECT completions FROM song_stat WHERE song_id = ?1", [song], |r| r.get(0)).optional()?)).unwrap().unwrap_or(0)
    }

    fn login(url: &str, name: &str) -> Client {
        Client::new(ClientConfig::new(url, Credentials::new(name, "pw"))).unwrap()
    }

    /// the folder's files with their sizes and times, to see that nothing there changed.
    fn files(root: &Path, key: &str) -> Vec<(String, u64, std::time::SystemTime)> {
        let mut all: Vec<_> = std::fs::read_dir(root.join(key)).unwrap().map(|e| e.unwrap()).filter(|e| e.file_type().unwrap().is_file()).map(|e| (e.file_name().into_string().unwrap(), e.metadata().unwrap().len(), e.metadata().unwrap().modified().unwrap())).collect();
        all.sort();
        all
    }

    #[tokio::test]
    async fn a_start_needs_no_server_and_the_id_is_noted_at_the_next_login() {
        let place = Place::new();
        let s = server(&["s1"], &[("sam", OLD_ID)]).await;
        let key = place.set(&s.uri(), "sam", &["s1"], &[("s1", T0)], None);
        let client = login(&s.uri(), "sam");
        let (opened_key, db) = place.open(&client);
        assert_eq!((&opened_key, plays(&db).len()), (&key, 1));
        assert_eq!(db.meta(META_ID).unwrap(), None);
        assert!(s.received_requests().await.unwrap().is_empty());

        client.ask_account_id().await.unwrap();
        assert_eq!(db.meta(META_ID).unwrap().as_deref(), Some(ID));
        assert!(!place.root().join(LED).exists(), "nobody who stayed at one address gets the file");
        assert_eq!(data_key(place.root(), "http://offline.example.org", "sam"), address_key("http://offline.example.org", "sam"));
    }

    #[tokio::test]
    async fn a_new_address_or_name_finds_the_same_data() {
        let place = Place::new();
        // the id from before the server's update to 0.64 is the same account.
        let key = place.set("http://old.example.org", "sam", &["s1", "s2"], &[("s1", T0)], Some(ID));
        for (name, id) in [("sam", OLD_ID), ("sammy", ID)] {
            let s = server(&["s1", "s2"], &[(name, id)]).await;
            let (used, db) = place.sign_in(&s, name).await;
            assert_eq!((&used, plays(&db).len()), (&key, 1), "{name}");
            assert_eq!(data_key(place.root(), &s.uri(), name), key, "and at the next start, with no server");
            assert!(!place.root().join(address_key(&s.uri(), name)).exists());
        }
        assert_eq!(data_key(place.root(), "http://old.example.org", "sam"), key, "an older version's way to it stays");
    }

    #[tokio::test]
    async fn two_sets_of_one_account_become_one_with_every_play_once() {
        let place = Place::new();
        let s = server(&["s1", "s2"], &[("sam", ID)]).await;
        let busy = place.set("http://lan.example.org", "sam", &["s1", "s2"], &[("s1", T0), ("s2", T0 + 1_000_000), ("s1", T0 + 2_000_000)], Some(ID));
        let quiet = place.set(&s.uri(), "sam", &["s1", "s2"], &[("s2", T0 + 1_000_000), ("s2", T0 + 3_000_000)], None);
        place.db(&quiet).dont_recommend(NotRecommendedKind::Song, "s2").unwrap();
        let before = files(place.root(), &quiet);

        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!(used, busy, "the one with more plays goes on");
        let all = [("s1", T0), ("s2", T0 + 1_000_000), ("s1", T0 + 2_000_000), ("s2", T0 + 3_000_000)].map(|(s, at)| (s.to_string(), at));
        assert_eq!(plays(&db), all);
        assert_eq!((finished(&db, "s1"), finished(&db, "s2")), (2, 2));
        assert_eq!(db.not_recommended().unwrap().len(), 1);
        assert_eq!(files(place.root(), &quiet), before, "the other stays as it was");
        drop(db);

        // an older version goes on with the other one for a while.
        play(&place.db(&quiet), "s1", T0 + 4_000_000);
        let (used, db) = place.open(&login(&s.uri(), "sam"));
        assert_eq!((used, plays(&db).len()), (busy.clone(), 5));
        drop(db);
        let (_, db) = place.open(&login("http://lan.example.org", "sam"));
        assert_eq!((plays(&db).len(), finished(&db, "s1")), (5, 3), "and never twice");
    }

    #[tokio::test]
    async fn plays_of_songs_the_fuller_set_has_not_read_yet_come_along() {
        let place = Place::new();
        let s = server(&["s1", "new"], &[("sam", ID)]).await;
        let fuller = place.set("http://lan.example.org", "sam", &["s1"], &[("s1", T0), ("s1", T0 + 1_000_000)], Some(ID));
        let other = place.set(&s.uri(), "sam", &["s1", "new"], &[("new", T0 + 2_000_000)], None);
        place.db(&other).dont_recommend(NotRecommendedKind::Song, "new").unwrap();
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!((&used, plays(&db).len(), finished(&db, "new"), db.not_recommended().unwrap().len()), (&fuller, 3, 1, 1));
    }

    #[tokio::test]
    async fn the_set_at_this_address_goes_on_when_it_has_more_plays() {
        let place = Place::new();
        let s = server(&["s1"], &[("sam", ID)]).await;
        let tried = place.set("http://trip.example.org", "sam", &["s1"], &[("s1", T0)], Some(ID));
        let home = place.set(&s.uri(), "sam", &["s1"], &[("s1", T0 + 1_000_000), ("s1", T0 + 2_000_000)], None);
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!((&used, plays(&db).len()), (&home, 3));
        assert_eq!(db.meta(META_ID).unwrap().as_deref(), Some(ID));
        assert_eq!(data_key(place.root(), "http://trip.example.org", "sam"), home);
        assert!(library_of(place.root(), &tried).exists());
    }

    #[tokio::test]
    async fn one_id_with_other_songs_is_another_library() {
        let place = Place::new();
        let s = server(&["x1", "x2", "x3"], &[("sam", ID)]).await;
        place.set("http://first.example.org", "sam", &["s1", "s2", "s3"], &[("s1", T0)], Some(ID));
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!((used, plays(&db).len()), (address_key(&s.uri(), "sam"), 0));
    }

    #[tokio::test]
    async fn another_id_under_the_same_address_and_name() {
        // set up again with other songs: still this person's.
        let place = Place::new();
        let s = server(&["n1", "n2"], &[("sam", ID)]).await;
        let key = place.set(&s.uri(), "sam", &["s1", "s2"], &[("s1", T0)], Some("5cLJPkLA5DK2BADhoeotPk"));
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!((&used, plays(&db).len(), db.meta(META_ID).unwrap().as_deref()), (&key, 1, Some(ID)));

        // the same songs: the name went to someone else, who gets a set of their own.
        let place = Place::new();
        let s = server(&["s1", "s2"], &[("sam", ID), ("samuel", "5cLJPkLA5DK2BADhoeotPk")]).await;
        let first = place.set(&s.uri(), "sam", &["s1", "s2"], &[("s1", T0)], Some("5cLJPkLA5DK2BADhoeotPk"));
        let (theirs, db) = place.sign_in(&s, "sam").await;
        assert!(theirs != first && plays(&db).is_empty());
        assert_eq!(place.sign_in(&s, "sam").await.0, theirs);
        let (renamed, db) = place.sign_in(&s, "samuel").await;
        assert_eq!((&renamed, plays(&db).len()), (&first, 1), "and the first still finds theirs");
    }

    #[tokio::test]
    async fn two_people_on_one_computer_never_share() {
        let place = Place::new();
        let s = server(&["s1"], &[("sam", ID), ("alex", "5cLJPkLA5DK2BADhoeotPk")]).await;
        let (sam, db) = place.sign_in(&s, "sam").await;
        fill(&db, &["s1"]);
        play(&db, "s1", T0);
        drop(db);
        let (alex, db) = place.sign_in(&s, "alex").await;
        assert!(sam != alex && plays(&db).is_empty());
        assert!(!place.root().join(LED).exists());
    }

    #[tokio::test]
    async fn a_name_typed_in_other_case_is_the_same_account() {
        let place = Place::new();
        let s = server(&["s1"], &[("Sam", ID)]).await;
        let spelled = place.set(&s.uri(), "Sam", &["s1"], &[("s1", T0)], None);
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!((used, plays(&db).len()), (spelled, 1));
    }

    #[tokio::test]
    async fn an_id_learned_only_later_joins_from_the_next_start_on() {
        let place = Place::new();
        let old = place.set("http://old.example.org", "sam", &["s1", "s2"], &[("s1", T0), ("s2", T0 + 1_000_000)], Some(ID));
        let s = server(&["s1", "s2"], &[]).await;
        let (here, db) = place.sign_in(&s, "sam").await;
        assert_eq!((&here, plays(&db).len()), (&address_key(&s.uri(), "sam"), 0), "a proxy kept the login out, the address decides");

        s.reset().await;
        log_ins(&s, &[("sam", ID)]).await;
        Mock::given(path("/rest/ping")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": {"status": "ok", "version": "1.16.1", "type": "navidrome"}}))).mount(&s).await;
        let client = login(&s.uri(), "sam");
        opened(place.root(), &client, &db);
        client.ask_account_id().await.unwrap();
        assert_eq!(data_key(place.root(), &s.uri(), "sam"), here, "its library isn't read yet, so nothing is decided");
        fill(&db, &["s1", "s2"]);
        play(&db, "s2", T0 + 5_000_000);
        let client = login(&s.uri(), "sam");
        opened(place.root(), &client, &db);
        client.ask_account_id().await.unwrap();
        drop(db);
        let (used, db) = place.open(&login(&s.uri(), "sam"));
        assert_eq!((used, plays(&db).len()), (old, 3));
    }

    #[tokio::test]
    async fn downloads_move_one_by_one_and_a_crash_loses_none() {
        let place = Place::new();
        let songs = ["s1", "s2", "s3", "s4", "s5"];
        let s = server(&songs, &[("sam", ID)]).await;
        let used = place.set("http://lan.example.org", "sam", &songs, &[("s1", T0), ("s2", T0 + 1_000_000)], Some(ID));
        let other = place.set(&s.uri(), "sam", &songs, &[], None);
        let put = |key: &str, song: &str, text: &str, size: u64| {
            let path = place.file(key, &format!("aa/{song}.flac"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            place.db(key).download_record_as(song, &format!("aa/{song}.flac"), size, None).unwrap();
        };
        put(&other, "s1", "one", 3);
        put(&other, "s2", "cut sho", 99);
        put(&other, "s3", "three", 5);
        put(&other, "s4", "theirs", 6);
        put(&used, "s4", "mine", 4);
        place.db(&used).download_set_single(&["s4".into()], false).unwrap();
        put(&other, "s5", "whole", 5);
        put(&used, "s5", "cut", 9);
        place.db(&other).write_quiet(|tx| Ok(tx.execute_batch("INSERT INTO synced_collection(kind, id, since_ms) VALUES ('playlist', 'p1', 7); INSERT INTO collection_song VALUES ('playlist', 'p1', 's3')")?)).unwrap();
        let text = |key: &str, song: &str| std::fs::read_to_string(place.file(key, &format!("aa/{song}.flac"))).ok();

        // a crash after the row and before the move, as the next start finds it.
        place.db(&used).download_record_as("s1", "aa/s1.flac", 3, None).unwrap();

        let (key, db) = place.sign_in(&s, "sam").await;
        assert_eq!(key, used);
        assert_eq!((text(&used, "s1").as_deref(), text(&other, "s1")), (Some("one"), None));
        assert_eq!((text(&used, "s3").as_deref(), text(&other, "s3")), (Some("three"), None));
        assert_eq!((text(&used, "s2"), text(&other, "s2").as_deref()), (None, Some("cut sho")), "a file that isn't whole stays");
        assert_eq!((text(&used, "s4").as_deref(), text(&other, "s4")), (Some("mine"), None), "one that's whole here isn't kept twice");
        assert!(db.is_single_download("s4").unwrap(), "asked for on its own there, so it stays when its playlist's download goes");
        assert_eq!((text(&used, "s5").as_deref(), text(&other, "s5").as_deref()), (Some("cut"), Some("whole")), "one that isn't whole here takes nothing away");
        let mut have: Vec<String> = db.downloads().unwrap().into_iter().map(|d| d.0).collect();
        have.sort();
        assert_eq!(have, ["s1", "s3", "s4", "s5"]);
        let kept: Vec<String> = db.read(|c| Ok(c.prepare("SELECT song_id FROM collection_song WHERE id = 'p1'")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)).unwrap();
        assert_eq!(kept, ["s3"]);
        assert_eq!(place.db(&other).downloads().unwrap().len(), 5, "its own list is left alone");

        // a crash after the move and before anything else was noted.
        db.set_meta(META_JOINED, None).unwrap();
        drop(db);
        let (_, db) = place.open(&login(&s.uri(), "sam"));
        assert_eq!((text(&used, "s1").as_deref(), db.downloads().unwrap().len()), (Some("one"), 4));
    }

    #[tokio::test]
    async fn two_way_lists_start_over_at_another_address_and_only_there() {
        let place = Place::new();
        let links = "INSERT INTO playlist_source(playlist_id, service, source_id, source_revision, sync, two_way) VALUES ('p', 'deezer', 'x', 7, 1, 1); INSERT INTO playlist_sync_base(playlist_id, position, remote_id, song_id) VALUES ('p', 0, 'r', 's1'); INSERT INTO liked_sync_base(remote_id, song_id) VALUES ('r', 's1')";
        let agreed = |db: &Library| db.read(|c| Ok(c.query_row("SELECT (SELECT count(*) FROM playlist_sync_base), (SELECT count(*) FROM liked_sync_base), (SELECT source_revision FROM playlist_source)", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?)))?)).unwrap();
        let key = place.set("http://a.example.org", "sam", &["s1"], &[], Some(ID));
        let db = place.db(&key);
        db.set_meta("spotify_liked_mode", Some("two_way")).unwrap();
        db.write_quiet(|tx| Ok(tx.execute_batch(links)?)).unwrap();
        for _ in 0..2 {
            opened(place.root(), &login("http://a.example.org", "sam"), &db);
            assert_eq!(agreed(&db), (1, 1, Some(7)), "the first start after the update and later ones keep them");
        }
        opened(place.root(), &login("http://b.example.org", "sam"), &db);
        assert_eq!(agreed(&db), (0, 0, None));
        assert_eq!(db.read(|c| Ok(c.query_row("SELECT two_way FROM playlist_source", [], |r| r.get::<_, bool>(0))?)).unwrap(), true, "the link itself stays");
    }

    /// someone else has the name now, at the address the first person's set is named after.
    #[tokio::test]
    async fn a_set_whose_address_went_to_someone_else_is_never_theirs() {
        let place = Place::new();
        let s = server(&["s1", "s2"], &[("sam", ID), ("samuel", "5cLJPkLA5DK2BADhoeotPk")]).await;
        let first = place.set(&s.uri(), "sam", &["s1", "s2"], &[("s1", T0)], Some("5cLJPkLA5DK2BADhoeotPk"));
        let (theirs, _) = place.sign_in(&s, "sam").await;
        // the first person's set is taken over by a fuller one of theirs.
        let fuller = place.set("http://lan.example.org", "samuel", &["s1", "s2"], &[("s1", T0 + 1_000_000), ("s2", T0 + 2_000_000)], Some("5cLJPkLA5DK2BADhoeotPk"));
        let (used, db) = place.sign_in(&s, "samuel").await;
        assert_eq!((&used, plays(&db).len()), (&fuller, 3));
        let (again, db) = place.open(&login(&s.uri(), "sam"));
        assert!(again == theirs && again != first && plays(&db).is_empty(), "the new person still has their own, and it's empty");
    }

    #[test]
    fn a_damaged_list_of_addresses_is_as_good_as_none() {
        let place = Place::new();
        let [a, b, c] = ["a", "b", "c"].map(|k| k.repeat(32));
        for text in ["", "{", "[]", r#"{"addresses": 1}"#, r#"{"addresses": {"../x": "../y"}, "joined": {"a": "b"}}"#] {
            std::fs::write(place.root().join(LED), text).unwrap();
            assert_eq!(Led::read(place.root()), Led::default(), "{text}");
        }
        Led::lead(place.root(), &[], &[a.clone()], &b).unwrap();
        Led::lead(place.root(), &[], &[b.clone()], &c).unwrap();
        let both = Map::from([(a.clone(), c.clone()), (b.clone(), c.clone())]);
        assert_eq!(Led::read(place.root()), Led { addresses: both.clone(), joined: both }, "one step is always enough");
        Led::lead(place.root(), &[], &[c.clone()], &a).unwrap();
        let back = Map::from([(b, a.clone()), (c, a)]);
        assert_eq!(Led::read(place.root()), Led { addresses: back.clone(), joined: back });
    }

    fn heard(db: &Library) -> (usize, i64) {
        let counted = db.read(|c| Ok(c.query_row("SELECT ifnull(sum(completions), 0) FROM song_stat", [], |r| r.get(0))?)).unwrap();
        (plays(db).len(), counted)
    }

    /// after the server gave its songs new ids, an older version goes on in its own set and is heard there again.
    #[tokio::test]
    async fn a_set_joined_again_adds_only_what_is_new_whatever_form_its_ids_have() {
        const A: &str = "9autKHvHixDoYnIUmua4Kl";
        const B: &str = "dp7BT6uagNNv7OcM1j2ZBo";
        let new = canonical;
        let place = Place::new();
        let s = server(&[A, B], &[("sam", ID)]).await;
        let quiet = place.set(&s.uri(), "sam", &[A, B], &[(B, T0 + 3_000_000), (B, T0 + 4_000_000)], None);
        place.db(&quiet).dont_recommend(crate::library::not_recommended::NotRecommendedKind::Song, B).unwrap();
        let busy = place.set("http://lan.example.org", "sam", &[A, B], &[(A, T0), (B, T0 + 1_000_000), (A, T0 + 2_000_000)], Some(ID));
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!((used, heard(&db)), (busy, (5, 5)));
        // an older version read the new ids in its set before this one did.
        let theirs = place.db(&quiet);
        fill(&theirs, &[&new(A), &new(B)]);
        play(&theirs, &new(A), T0 + 9_000_000);
        drop((db, theirs));
        let (_, db) = place.open(&login(&s.uri(), "sam"));
        assert_eq!(heard(&db), (6, 6));
        db.settle_ids("0.64.2", Some(true)).unwrap();
        assert_eq!(heard(&db), (6, 6), "and then this one follows");
        // taken out again here, it stays out.
        db.allow_recommending(crate::library::not_recommended::NotRecommendedKind::Song, &new(B)).unwrap();
        drop(db);
        for at in [19_000_000, 29_000_000] {
            play(&place.db(&quiet), &new(A), T0 + at);
            let (_, db) = place.open(&login(&s.uri(), "sam"));
            let all = plays(&db).len() as i64;
            assert_eq!((heard(&db), all), ((6 + at as usize / 10_000_000, 6 + at / 10_000_000), 6 + at / 10_000_000));
            assert!(db.not_recommended().unwrap().is_empty());
        }
        let before = place.rows(&used_key(&place, &s), "SELECT song_id, started_ms, session FROM play_event ORDER BY id");
        std::fs::File::open(library_of(place.root(), &quiet)).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(60)).unwrap();
        let (key, db) = place.open(&login(&s.uri(), "sam"));
        assert_eq!(heard(&db), (8, 8));
        drop(db);
        assert_eq!(place.rows(&key, "SELECT song_id, started_ms, session FROM play_event ORDER BY id"), before, "a newer file with nothing new in it");
    }

    fn used_key(place: &Place, s: &MockServer) -> String {
        data_key(place.root(), &s.uri(), "sam")
    }

    /// the address had another server with other music before, and this account's own set is named after another address.
    #[tokio::test]
    async fn a_set_without_an_id_counts_only_with_this_servers_songs() {
        let place = Place::new();
        let s = server(&["s1", "s2"], &[("admin", ID)]).await;
        let old = place.set(&s.uri(), "admin", &["q1", "q2"], &[("q1", T0), ("q2", T0 + 1_000_000), ("q1", T0 + 2_000_000)], None);
        let mine = place.set("http://lan.example.org", "admin", &["s1", "s2"], &[("s1", T0 + 5_000_000)], Some(ID));
        let before = files(place.root(), &old);
        let (used, db) = place.sign_in(&s, "admin").await;
        assert_eq!((used, plays(&db)), (mine.clone(), vec![("s1".into(), T0 + 5_000_000)]));
        assert_eq!(data_key(place.root(), "http://lan.example.org", "admin"), mine);
        assert_eq!(files(place.root(), &old), before);
    }

    /// `getSong` gives no real answer, so nothing says whose songs those are.
    #[tokio::test]
    async fn what_cant_be_told_joins_and_opens_nothing_until_a_later_start() {
        let place = Place::new();
        let s = MockServer::start().await;
        let answer = |v: serde_json::Value| ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": v}));
        Mock::given(path("/rest/getSong")).respond_with(answer(json!({"status": "failed", "version": "1.16.1", "error": {"code": 0, "message": "busy"}}))).mount(&s).await;
        Mock::given(path_regex("^/rest/.*$")).respond_with(answer(json!({"status": "ok", "version": "1.16.1", "type": "navidrome", "serverVersion": "0.64.2"}))).mount(&s).await;
        log_ins(&s, &[("sam", ID)]).await;
        let first = place.set("http://first.example.org", "sam", &["s1", "s2", "s3"], &[("s1", T0), ("s2", T0 + 1_000_000)], Some(ID));
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_ne!(used, first, "a new address starts on its own");
        assert!(plays(&db).is_empty());
        drop(db);
        // with a set of its own there that has no id, that one stays in use too.
        let place = Place::new();
        let first = place.set("http://first.example.org", "sam", &["s1", "s2", "s3"], &[("s1", T0), ("s2", T0 + 1_000_000)], Some(ID));
        let here = place.set(&s.uri(), "sam", &["s1", "s2", "s3"], &[("s3", T0 + 2_000_000)], None);
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!((&used, plays(&db).len()), (&here, 1));
        // both are read by now, so the next login can compare them here.
        let client = login(&s.uri(), "sam");
        drop(db);
        let (_, db) = place.open(&client);
        client.ask_account_id().await.unwrap();
        drop(db);
        let (used, db) = place.open(&login(&s.uri(), "sam"));
        assert_eq!((used, plays(&db).len()), (first, 3));
    }

    #[tokio::test]
    async fn the_set_with_fewer_plays_hands_over_what_the_other_has_none_of() {
        let place = Place::new();
        let s = server(&["s1", "s2"], &[("sam", ID)]).await;
        let full = place.set("http://lan.example.org", "sam", &["s1", "s2"], &[("s1", T0), ("s2", T0 + 1_000_000)], Some(ID));
        let here = place.set(&s.uri(), "sam", &["s1", "s2"], &[("s1", T0 + 3_000_000)], None);
        let link = |p: &str, source: &str| format!("INSERT INTO playlist_source(playlist_id, service, source_id, source_revision, sync, two_way) VALUES ('{p}', 'deezer', '{source}', 7, 1, 1); INSERT INTO playlist_source_track VALUES ('{p}', 't-{source}'); INSERT INTO playlist_sync_base(playlist_id, position, remote_id, song_id) VALUES ('{p}', 0, 'r', 's1');");
        place.db(&full).write_quiet(|tx| Ok(tx.execute_batch(&link("p1", "mine"))?)).unwrap();
        let db = place.db(&here);
        db.write_quiet(|tx| Ok(tx.execute_batch(&format!("{}{}INSERT INTO unsent_play(song_id, played_at_ms) VALUES ('s1', 5), ('s2', 6)", link("p1", "theirs"), link("p2", "theirs")))?)).unwrap();
        db.set_meta("spotify_liked_mode", Some("two_way")).unwrap();
        db.set_meta("artist_picks", Some("{\"ids\":[\"a\"],\"at\":1}")).unwrap();
        db.set_meta("import_linked_profile", Some("{\"x\":1}")).unwrap();
        drop(db);
        let (used, db) = place.sign_in(&s, "sam").await;
        assert_eq!(used, full);
        assert_eq!(db.unsent_plays().unwrap().into_iter().map(|p| (p.song_id, p.played_at_ms)).collect::<Vec<_>>(), [("s1".to_string(), 5), ("s2".into(), 6)]);
        db.read(|c| {
            let links: Vec<String> = c.prepare("SELECT playlist_id || ' ' || source_id || ' ' || two_way || ' ' || ifnull(source_revision, '-') || ' ' || (SELECT count(*) FROM playlist_source_track t WHERE t.playlist_id = s.playlist_id) || ' ' || (SELECT count(*) FROM playlist_sync_base b WHERE b.playlist_id = s.playlist_id) FROM playlist_source s ORDER BY 1")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            assert_eq!(links, ["p1 mine 1 - 1 0", "p2 theirs 1 - 1 0"], "its own link stays, and both start with nothing agreed at this address");
            Ok(())
        })
        .unwrap();
        assert_eq!((db.meta("spotify_liked_mode").unwrap().as_deref(), db.artist_picks().unwrap()), (Some("two_way"), vec!["a".to_string()]));
        // sent meanwhile, it isn't sent again when the older set is looked at once more.
        for p in db.unsent_plays().unwrap() {
            db.remove_unsent_play(p.seq).unwrap();
        }
        db.set_meta("spotify_liked_mode", None).unwrap();
        drop(db);
        play(&place.db(&here), "s1", T0 + 9_000_000);
        let (_, db) = place.open(&login(&s.uri(), "sam"));
        assert_eq!((plays(&db).len(), db.unsent_plays().unwrap().len(), db.meta("spotify_liked_mode").unwrap()), (4, 0, None));
    }
}
