//! imported playlists kept in step with their source. each import records where it came from and
//! which source songs it has handled, an update reads the source again and adds only the songs
//! not handled yet, so a song removed by hand never comes back. what starts an update while
//! Navia is open is in [`super::live`].

use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Confidence, Cover, ImportError, LookupReport, Progress, Service, Shortfall, SourcePlaylist, Spotify, match_playlist, match_playlist_as, plan, read_source};
use crate::deezer::{Deezer, UserAction};
use crate::library::Library;
use crate::library::sync::{PlaylistEditError, Syncer};

const PROFILE_KEY: &str = "import_linked_profile";

fn now_ms() -> i64 {
    crate::engine::playlog::now_ms()
}

fn service_key(service: Service) -> &'static str {
    match service {
        Service::Deezer => "deezer",
        Service::Spotify => "spotify",
    }
}

fn service_of(key: &str) -> Option<Service> {
    match key {
        "deezer" => Some(Service::Deezer),
        "spotify" => Some(Service::Spotify),
        _ => None,
    }
}

/// where an imported playlist came from.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceInfo {
    /// the playlist on the server.
    pub playlist_id: String,
    pub service: Service,
    pub source_id: String,
    /// the source playlist's name when it was read.
    pub name: String,
    pub owner_name: String,
    /// a link to the owner's picture on the service, shown, never downloaded to keep.
    pub owner_picture: Option<String>,
    /// the linked or opened profile it was picked from, if any.
    pub profile_id: Option<String>,
    pub sync: bool,
    /// the last time it was read from the source (Unix ms).
    pub updated_ms: i64,
    /// source songs handled so far.
    pub handled: u32,
}

/// what an import records about its source.
pub struct Record<'a> {
    pub playlist_id: &'a str,
    pub source: &'a SourcePlaylist,
    /// used when the source gives no owner picture: the picture of the profile it was picked from.
    pub owner_picture: Option<&'a str>,
    pub profile_id: Option<&'a str>,
    pub sync: bool,
}

/// keeps an import's source, with every song it read as handled.
pub fn record(db: &Library, r: &Record) -> crate::Result<()> {
    let now = now_ms();
    db.write_quiet(|tx| {
        tx.execute(
            "INSERT INTO playlist_source(playlist_id, service, source_id, name, owner_name, owner_picture, profile_id, sync, updated_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(playlist_id) DO UPDATE SET service=excluded.service, source_id=excluded.source_id, name=excluded.name, owner_name=excluded.owner_name,
             owner_picture=excluded.owner_picture, profile_id=excluded.profile_id, sync=excluded.sync, updated_ms=excluded.updated_ms",
            params![r.playlist_id, service_key(r.source.service), r.source.id, r.source.title, r.source.creator, r.source.owner_picture.as_deref().or(r.owner_picture), r.profile_id, r.sync, now],
        )?;
        let mut st = tx.prepare_cached("INSERT OR IGNORE INTO playlist_source_track(playlist_id, track_id) VALUES (?1, ?2)")?;
        for t in r.source.tracks.iter().filter(|t| !t.id.is_empty()) {
            st.execute(params![r.playlist_id, t.id])?;
        }
        Ok(())
    })
}

type Row = (String, String, String, String, String, Option<String>, Option<String>, bool, i64, u32);

fn info(row: Row) -> Option<SourceInfo> {
    let (playlist_id, service, source_id, name, owner_name, owner_picture, profile_id, sync, updated_ms, handled) = row;
    Some(SourceInfo { playlist_id, service: service_of(&service)?, source_id, name, owner_name, owner_picture, profile_id, sync, updated_ms, handled })
}

const SELECT: &str = "SELECT s.playlist_id, s.service, s.source_id, s.name, s.owner_name, s.owner_picture, s.profile_id, s.sync, s.updated_ms,
    (SELECT count(*) FROM playlist_source_track t WHERE t.playlist_id = s.playlist_id)
    FROM playlist_source s JOIN playlist p ON p.id = s.playlist_id";

fn query(db: &Library, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Vec<SourceInfo> {
    db.read(|c| {
        let mut st = c.prepare(&format!("{SELECT} {filter} ORDER BY p.sort_name"))?;
        let rows = st.query_map(args, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<Row>>>()?)
    })
    .unwrap_or_default()
    .into_iter()
    .filter_map(info)
    .collect()
}

/// a server playlist's source, if it was imported (and still exists).
pub fn source_info(db: &Library, playlist_id: &str) -> Option<SourceInfo> {
    query(db, "WHERE s.playlist_id = ?1", &[&playlist_id]).pop()
}

/// the playlist already imported from this source, if any.
pub fn imported_from(db: &Library, service: Service, source_id: &str) -> Option<SourceInfo> {
    query(db, "WHERE s.service = ?1 AND s.source_id = ?2", &[&service_key(service), &source_id]).into_iter().next()
}

/// every imported playlist that still exists, by name.
pub fn imported(db: &Library) -> Vec<SourceInfo> {
    query(db, "", &[])
}

/// the imported playlists kept in sync, by name.
pub fn synced(db: &Library) -> Vec<SourceInfo> {
    query(db, "WHERE s.sync = 1", &[])
}

fn set_owner_picture(db: &Library, playlist_id: &str, link: &str) -> crate::Result<()> {
    db.write_quiet(|tx| {
        tx.execute("UPDATE playlist_source SET owner_picture = ?2 WHERE playlist_id = ?1 AND owner_picture IS NULL", params![playlist_id, link])?;
        Ok(())
    })
}

/// the owner's picture for an import recorded without one, read once from the source and kept,
/// `None` when the service has none to give.
pub async fn fill_owner_picture(db: &Library, spotify: &Spotify, playlist_id: &str) -> Option<String> {
    let info = source_info(db, playlist_id)?;
    if info.owner_picture.is_some() {
        return info.owner_picture;
    }
    if info.service != Service::Spotify {
        return None;
    }
    let link = spotify.pictures(&info.source_id).await.owner?;
    set_owner_picture(db, playlist_id, &link).ok()?;
    Some(link)
}

/// turns syncing on or off, the playlist and where it came from stay. off ends two-way sync too.
pub fn set_sync(db: &Library, playlist_id: &str, on: bool) -> crate::Result<()> {
    db.write_quiet(|tx| {
        tx.execute("UPDATE playlist_source SET sync = ?2, source_revision = NULL WHERE playlist_id = ?1", params![playlist_id, on])?;
        Ok(())
    })?;
    if !on {
        super::two_way::set_two_way(db, playlist_id, false)?;
    }
    Ok(())
}

/// the source's edit counter the playlist last reflected, for sources that have one.
pub fn revision(db: &Library, playlist_id: &str) -> Option<u32> {
    db.read(|c| Ok(c.query_row("SELECT source_revision FROM playlist_source WHERE playlist_id = ?1", [playlist_id], |r| r.get::<_, Option<u32>>(0)).optional()?.flatten())).ok().flatten()
}

pub fn set_revision(db: &Library, playlist_id: &str, revision: Option<u32>) -> crate::Result<()> {
    db.write_quiet(|tx| {
        tx.execute("UPDATE playlist_source SET source_revision = ?2 WHERE playlist_id = ?1", params![playlist_id, revision])?;
        Ok(())
    })
}

fn handled(db: &Library, playlist_id: &str) -> HashSet<String> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT track_id FROM playlist_source_track WHERE playlist_id = ?1")?;
        let rows = st.query_map([playlist_id], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<HashSet<String>>>()?)
    })
    .unwrap_or_default()
}

fn mark_handled(db: &Library, playlist_id: &str, ids: &[String]) -> crate::Result<()> {
    let now = now_ms();
    db.write_quiet(|tx| {
        let mut st = tx.prepare_cached("INSERT OR IGNORE INTO playlist_source_track(playlist_id, track_id) VALUES (?1, ?2)")?;
        for id in ids {
            st.execute(params![playlist_id, id])?;
        }
        tx.execute("UPDATE playlist_source SET updated_ms = ?2 WHERE playlist_id = ?1", params![playlist_id, now])?;
        Ok(())
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateReport {
    /// songs new on the source since the last read.
    pub new_on_source: usize,
    /// of those, songs added to the playlist.
    pub added: usize,
    /// new songs the library doesn't have.
    pub not_in_library: usize,
    /// new songs only an unsure match was found for, not added.
    pub unsure: usize,
    pub lookups: LookupReport,
    /// the source could only be read in part, the rest is looked at next time.
    pub shortfall: Option<Shortfall>,
    /// a two-way playlist's changes sent to the source, and taken from it.
    pub sent: super::spotify_sync::Counts,
    pub received: super::spotify_sync::Counts,
    /// edit requests the source got, each one a new revision there.
    pub remote_calls: usize,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum UpdateError {
    #[error("this playlist wasn't imported from a link")]
    NotImported,
    #[error(transparent)]
    Source(#[from] ImportError),
    #[error(transparent)]
    Server(#[from] PlaylistEditError),
    /// a two-way playlist needs a Spotify sign-in.
    #[error("sign in to Spotify to sync this playlist")]
    SignedOut,
    #[error(transparent)]
    TwoWay(#[from] super::spotify_sync::SyncError),
}

/// reads the playlist's source again and appends the songs that are new there and in the
/// library, every new source song is handled from then on, found or not.
pub async fn update(syncer: &Syncer, db: &Library, deezer: &Deezer, spotify: &Spotify, playlist_id: &str, form: bool, on: impl FnMut(Progress)) -> Result<UpdateReport, UpdateError> {
    let running = super::progress::Running::start(playlist_id);
    let on = super::progress::heard_by(running.as_ref(), on);
    let info = source_info(db, playlist_id).ok_or(UpdateError::NotImported)?;
    if super::two_way::pair_state(db, playlist_id).is_some_and(|p| p.two_way) {
        let lib = spotify.account().ok_or(UpdateError::SignedOut)?;
        let plan = super::spotify_sync::sync(syncer, db, deezer, lib, playlist_id, form, on).await?;
        return Ok(UpdateReport {
            new_on_source: plan.to_navia.added,
            added: plan.to_navia.added,
            not_in_library: plan.missing.len(),
            lookups: plan.lookups,
            sent: plan.to_spotify,
            received: plan.to_navia,
            remote_calls: plan.remote_calls,
            ..Default::default()
        });
    }
    super::auto_sync::exclusive(playlist_id, one_way(syncer, db, deezer, spotify, info, form, on)).await
}

async fn one_way(syncer: &Syncer, db: &Library, deezer: &Deezer, spotify: &Spotify, info: SourceInfo, form: bool, mut on: impl FnMut(Progress)) -> Result<UpdateReport, UpdateError> {
    let playlist_id = info.playlist_id.as_str();
    let action = UserAction::unless_automatic(db);
    let source = match (info.service, action) {
        // the switch is off: a Deezer playlist updates only when asked.
        (Service::Deezer, None) => return Ok(UpdateReport::default()),
        (Service::Deezer, Some(action)) => read_source(Service::Deezer, &info.source_id, deezer, spotify, action).await?,
        (Service::Spotify, _) => spotify.playlist(&info.source_id).await?,
    };
    if info.owner_picture.is_none()
        && let Some(link) = &source.owner_picture
    {
        let _ = set_owner_picture(db, playlist_id, link);
    }
    let seen = handled(db, playlist_id);
    let mut fresh: Vec<_> = source.tracks.iter().filter(|t| !t.id.is_empty() && !seen.contains(&t.id)).cloned().collect();
    let mut report = UpdateReport { new_on_source: fresh.len(), shortfall: source.shortfall, ..Default::default() };
    if fresh.is_empty() {
        mark_handled(db, playlist_id, &[]).map_err(|e| UpdateError::Server(e.into()))?;
        return Ok(report);
    }
    let (matches, lookups) = match_playlist_as(db, deezer, info.service, &mut fresh, action, &mut on).await;
    report.lookups = lookups;
    let p = plan(&info.name, "", false, &matches, &[]);
    report.unsure = p.unsure;
    report.not_in_library = p.missing;
    let present: HashSet<String> = db.playlist(playlist_id).ok().flatten().map(|p| p.entry.into_iter().map(|s| s.id).collect()).unwrap_or_default();
    let add: Vec<String> = p.song_ids.into_iter().filter(|id| !present.contains(id)).collect();
    if !add.is_empty() {
        syncer.add_to_playlist(playlist_id, &add, form).await?;
    }
    report.added = add.len();
    let ids: Vec<String> = fresh.iter().map(|t| t.id.clone()).collect();
    mark_handled(db, playlist_id, &ids).map_err(|e| UpdateError::Server(e.into()))?;
    Ok(report)
}

/// updates every synced playlist, one at a time, `on_done` hears each.
pub async fn update_all(syncer: &Syncer, db: &Library, deezer: &Deezer, spotify: &Spotify, form: bool, mut on_done: impl FnMut(&SourceInfo, &Result<UpdateReport, UpdateError>)) -> Vec<(String, Result<UpdateReport, UpdateError>)> {
    let mut out = Vec::new();
    for info in synced(db) {
        let result = update(syncer, db, deezer, spotify, &info.playlist_id, form, |_| {}).await;
        on_done(&info, &result);
        out.push((info.playlist_id, result));
    }
    out
}

/// the listener's own profile on a service, linked in Settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkedProfile {
    pub service: String,
    pub id: String,
    pub name: String,
    pub picture: Option<String>,
}

pub fn linked_profile(db: &Library) -> Option<LinkedProfile> {
    db.meta(PROFILE_KEY).ok().flatten().and_then(|v| serde_json::from_str(&v).ok())
}

/// `None` unlinks it, imported playlists stay as they are.
pub fn set_linked_profile(db: &Library, profile: Option<&LinkedProfile>) -> crate::Result<()> {
    let value = profile.and_then(|p| serde_json::to_string(p).ok());
    db.set_meta(PROFILE_KEY, value.as_deref())
}

/// how an imported playlist stays linked to its source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keep {
    /// a copy, with no link.
    #[default]
    Once,
    /// songs new on the source are added.
    Sync,
    /// both sides' edits reach the other (a Spotify playlist the account may change).
    TwoWay,
}

/// a whole import in one go, for picking several playlists of a profile: read, match, create
/// with the confident songs, and record the source.
pub struct Imported {
    pub playlist_id: Option<String>,
    pub source: SourcePlaylist,
    pub found: usize,
    pub not_in_library: usize,
    pub unsure: usize,
    pub lookups: LookupReport,
    /// what became of the source's image, [`Cover::None`] when no playlist was made.
    pub cover: Cover,
}

#[allow(clippy::too_many_arguments)]
pub async fn import_whole(
    syncer: &Syncer,
    db: &Library,
    deezer: &Deezer,
    spotify: &Spotify,
    service: Service,
    source_id: &str,
    profile: Option<(&str, Option<&str>)>,
    keep: Keep,
    form: bool,
    on: impl FnMut(Progress),
) -> Result<Imported, UpdateError> {
    let mut source = read_source(service, source_id, deezer, spotify, UserAction::by_listener()).await?;
    let (matches, lookups) = match_playlist(db, deezer, service, &mut source.tracks, UserAction::by_listener(), on).await;
    let p = plan(&source.title, &source.description, false, &matches, &[]);
    let found = matches.iter().filter(|m| m.confidence() >= Some(Confidence::Likely)).count();
    let mut out = Imported { playlist_id: None, found, not_in_library: p.missing, unsure: p.unsure, lookups, source: source.clone(), cover: Cover::None };
    if p.song_ids.is_empty() {
        return Ok(out);
    }
    let id = super::create(syncer, &p, form).await.map_err(|e| UpdateError::Server(e.into()))?;
    if let Some(id) = &id {
        let (profile_id, owner_picture) = profile.map_or((None, None), |(id, picture)| (Some(id), picture));
        record(db, &Record { playlist_id: id, source: &source, owner_picture, profile_id, sync: keep != Keep::Once }).map_err(|e| UpdateError::Server(e.into()))?;
        if keep == Keep::TwoWay && service == Service::Spotify {
            let seeded = super::two_way::set_two_way(db, id, true).and_then(|_| super::two_way::store_base(db, id, &super::spotify_sync::import_base(&source.tracks, &matches)));
            seeded.map_err(|e| UpdateError::Server(e.into()))?;
        }
        out.cover = super::set_cover(syncer, id, &source).await;
    }
    out.playlist_id = id;
    Ok(out)
}
