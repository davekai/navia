//! two-way sync between a server playlist and a Spotify playlist the user may edit (their own or a
//! collaborative one). both sides are merged against the base kept after the last sync: each
//! side's additions, removals and moves reach the other as small edits, never as a whole list.
//! songs the library lacks stay on Spotify and are kept as dimmed rows in place, songs added in
//! Navia are looked up on Spotify by ISRC, then by a strict title, artist and length search, else
//! stay Navia-only. every sync applies on its own.

use std::collections::{HashMap, HashSet};

use super::auto_sync;
use super::merge::{self, Edit};
use super::spotify_library::{LibraryError, Place, RemoteItem, RemotePlaylist, SpotifyLibrary};
use super::sync::source_info;
use super::two_way::{self, BaseEntry, song_key};
use super::version::Version;
use super::{Confidence, LookupReport, Progress, Service, SourceTrack, match_playlist_as};
use crate::client::models::Song;
use crate::deezer::{Deezer, UserAction};
use crate::library::Library;
use crate::library::sync::{PlaylistEditError, Syncer};

/// Navia songs looked up on Spotify in one sync at most, the rest stay Navia-only until the next.
pub const SPOTIFY_LOOKUPS: usize = 60;
/// a song found by its ISRC may differ in length this much (a remaster's silence).
const ISRC_LENGTH_S: i64 = 10;
/// a song found by name must be this close in length.
const NAME_LENGTH_S: i64 = 3;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SyncError {
    #[error("this playlist isn't synced both ways with Spotify")]
    NotPaired,
    #[error("only the owner and collaborators can change this Spotify playlist")]
    ReadOnly,
    /// Spotify gave only part of the list, merging it would look like removals.
    #[error("Spotify gave only part of the playlist")]
    Partial,
    /// Spotify changed between the plan's read and the edits, twice in a row.
    #[error("the playlist changed meanwhile")]
    Changed,
    #[error(transparent)]
    Spotify(#[from] LibraryError),
    #[error(transparent)]
    Server(#[from] PlaylistEditError),
}

impl From<crate::Error> for SyncError {
    fn from(e: crate::Error) -> Self {
        SyncError::Server(e.into())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: usize,
    pub removed: usize,
    pub moved: usize,
}

impl Counts {
    fn of(edits: &[Edit]) -> Self {
        let mut c = Counts::default();
        for e in edits {
            match e {
                Edit::Insert { .. } => c.added += 1,
                Edit::Remove { .. } => c.removed += 1,
                Edit::Move { .. } => c.moved += 1,
            }
        }
        c
    }

    pub fn is_empty(&self) -> bool {
        *self == Counts::default()
    }
}

/// what a sync does, [`sync`] works it out and carries it out.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncPlan {
    pub playlist_id: String,
    pub source_id: String,
    pub to_spotify: Counts,
    pub to_navia: Counts,
    /// songs on Spotify the library lacks: kept there, shown dimmed in Navia.
    pub missing: Vec<BaseEntry>,
    /// songs only in Navia: nothing on Spotify agreed with them.
    pub navia_only: usize,
    pub lookups: LookupReport,
    /// Navia songs looked up on Spotify, and of those found.
    pub spotify_lookups: (usize, usize),
    /// edit requests sent to Spotify, each one a new revision there.
    pub remote_calls: usize,
    result: Vec<BaseEntry>,
    remote_edits: Vec<Edit>,
    remote_uids: Vec<String>,
    server_before: Vec<String>,
    server_after: Vec<String>,
}

impl SyncPlan {
    pub fn changes_nothing(&self) -> bool {
        self.to_spotify.is_empty() && self.to_navia.is_empty()
    }
}

/// the library song a Spotify search hit stands for, judged strictly.
fn same_song(song: &Song, hit: &SourceTrack, by_isrc: bool) -> bool {
    let (ours, theirs) = (Version::parse(&song.title), Version::parse(&hit.title));
    if ours.core != theirs.core || !ours.same_recording(&theirs) || ours.cut != theirs.cut {
        return false;
    }
    let credit = song.artists.first().map(|a| a.name.clone()).or_else(|| song.artist.clone()).unwrap_or_default();
    let ours: Vec<String> = crate::lanyard::matching::names(&credit);
    if !hit.artists.iter().flat_map(|a| crate::lanyard::matching::names(a)).any(|a| ours.contains(&a)) {
        return false;
    }
    let (Some(d), Some(h)) = (song.duration, hit.duration_s) else { return false };
    (d - h as i64).abs() <= if by_isrc { ISRC_LENGTH_S } else { NAME_LENGTH_S }
}

/// a library song on Spotify: by ISRC first, then by title and first artist.
pub(crate) async fn find_on_spotify(lib: &SpotifyLibrary, song: &Song) -> Result<Option<SourceTrack>, LibraryError> {
    for isrc in song.isrc.iter().map(|i| i.trim()).filter(|i| !i.is_empty()).take(2) {
        if let Some(hit) = lib.search(&format!("isrc:{isrc}"), 5).await?.into_iter().find(|h| same_song(song, h, true)) {
            return Ok(Some(hit));
        }
    }
    let artist = song.artists.first().map(|a| a.name.clone()).or_else(|| song.artist.clone()).unwrap_or_default();
    let title = Version::parse(&song.title);
    let words = format!("track:\"{}\" artist:\"{}\"", title.core.replace('"', ""), artist.replace('"', ""));
    Ok(lib.search(&words, 5).await?.into_iter().find(|h| same_song(song, h, false)))
}

fn entry_from_track(t: &SourceTrack, song_id: Option<String>) -> BaseEntry {
    BaseEntry {
        remote_id: Some(t.id.clone()),
        song_id,
        title: t.title.clone(),
        artists: t.artists.clone(),
        album: t.album.clone(),
        duration_ms: t.duration_s.map(|s| s * 1000),
        isrc: t.isrc.clone(),
        hidden: false,
    }
}

fn entry_from_song(s: &Song, remote_id: Option<String>) -> BaseEntry {
    BaseEntry {
        remote_id,
        song_id: Some(s.id.clone()),
        title: s.title.clone(),
        artists: if s.artists.is_empty() { s.artist.clone().into_iter().collect() } else { s.artists.iter().map(|a| a.name.clone()).collect() },
        album: s.album.clone().unwrap_or_default(),
        duration_ms: s.duration.map(|d| d.max(0) as u32 * 1000),
        isrc: s.isrc.first().cloned(),
        hidden: false,
    }
}

/// reads both sides and works out the sync, changing nothing. `on` hears the library matching.
pub async fn plan(syncer: &Syncer, db: &Library, deezer: &Deezer, lib: &SpotifyLibrary, playlist_id: &str, mut on: impl FnMut(Progress)) -> Result<SyncPlan, SyncError> {
    let info = source_info(db, playlist_id).filter(|i| i.service == Service::Spotify).ok_or(SyncError::NotPaired)?;
    two_way::pair_state(db, playlist_id).filter(|p| p.two_way).ok_or(SyncError::NotPaired)?;
    let base = two_way::base(db, playlist_id);
    let remote = lib.playlist(&info.source_id).await?;
    if !remote.editable {
        return Err(SyncError::ReadOnly);
    }
    if !remote.whole() {
        return Err(SyncError::Partial);
    }
    syncer.refresh_playlist(playlist_id).await?;
    let server: Vec<String> = db.playlist(playlist_id)?.map(|p| p.entry.into_iter().map(|s| s.id).collect()).unwrap_or_default();

    // which library song each Spotify song is: from the base, else matched now (dimmed rows again
    // too, as the library may have gained them).
    let mut song_of: HashMap<String, Option<String>> = HashMap::new();
    for e in &base {
        if let (Some(r), Some(s)) = (&e.remote_id, &e.song_id) {
            song_of.entry(r.clone()).or_insert_with(|| Some(s.clone()));
        }
    }
    let mut seen = HashSet::new();
    let mut wanted: Vec<SourceTrack> = remote.items.iter().map(|i| &i.track).filter(|t| !song_of.contains_key(&t.id) && seen.insert(t.id.clone())).cloned().collect();
    let (matches, lookups) = if wanted.is_empty() { (Vec::new(), LookupReport::default()) } else { match_playlist_as(db, deezer, Service::Spotify, &mut wanted, UserAction::unless_automatic(db), &mut on).await };
    for (t, m) in wanted.iter().zip(&matches) {
        let sure = matches!(m.confidence(), Some(Confidence::Exact | Confidence::Likely));
        song_of.insert(t.id.clone(), m.found.as_ref().filter(|_| sure).map(|c| c.song.id.clone()));
    }

    // Navia's songs the base doesn't pair: the same song matched from Spotify now, else a lookup.
    let rows = two_way::rows(&base, &server);
    let paired: HashSet<&str> = base.iter().filter_map(|e| e.song_id.as_deref()).collect();
    let mut claimable: HashMap<String, Vec<String>> = HashMap::new();
    for i in &remote.items {
        if let Some(Some(s)) = song_of.get(&i.track.id) {
            if !paired.contains(s.as_str()) {
                claimable.entry(s.clone()).or_default().push(i.track.id.clone());
            }
        }
    }
    let mut new_key: HashMap<String, String> = HashMap::new();
    let mut found_tracks: HashMap<String, SourceTrack> = HashMap::new();
    let mut songs: HashMap<String, Song> = HashMap::new();
    let (mut asked, mut found) = (0, 0);
    for id in server.iter().filter(|id| !paired.contains(id.as_str())) {
        if new_key.contains_key(id) {
            continue;
        }
        if let Some(Some(song)) = db.song(id).ok() {
            songs.insert(id.clone(), song);
        }
        let key = if let Some(r) = claimable.get_mut(id).and_then(|q| (!q.is_empty()).then(|| q.remove(0))) {
            r
        } else if asked < SPOTIFY_LOOKUPS && let Some(song) = songs.get(id) {
            asked += 1;
            match find_on_spotify(lib, song).await {
                Ok(Some(hit)) => {
                    found += 1;
                    song_of.insert(hit.id.clone(), Some(id.clone()));
                    let k = hit.id.clone();
                    found_tracks.insert(k.clone(), hit);
                    k
                }
                Ok(None) => song_key(id),
                Err(e @ LibraryError::Busy { .. }) => return Err(e.into()),
                Err(_) => song_key(id),
            }
        } else {
            song_key(id)
        };
        new_key.insert(id.clone(), key);
    }

    let base_keys: Vec<String> = base.iter().map(BaseEntry::key).collect();
    let remote_keys: Vec<String> = remote.items.iter().map(|i| i.track.id.clone()).collect();
    let local_keys = two_way::local_keys(&base, &rows, |id| new_key.get(id).cloned().unwrap_or_else(|| song_key(id)));
    let merged = merge::merge_with(&base_keys, &remote_keys, &local_keys, |k| !k.starts_with("song:"));

    // the agreed list, each entry with what's known of it.
    let tracks: HashMap<&str, &SourceTrack> = remote.items.iter().map(|i| (i.track.id.as_str(), &i.track)).chain(found_tracks.iter().map(|(k, t)| (k.as_str(), t))).collect();
    let by_key: HashMap<String, &BaseEntry> = base.iter().map(|e| (e.key(), e)).collect();
    let result: Vec<BaseEntry> = merged
        .result
        .iter()
        .map(|k| {
            if let Some(id) = k.strip_prefix("song:") {
                return by_key.get(k).map(|e| (*e).clone()).or_else(|| songs.get(id).map(|s| entry_from_song(s, None))).unwrap_or(BaseEntry { song_id: Some(id.to_string()), ..Default::default() });
            }
            let song = song_of.get(k).cloned().flatten();
            match (tracks.get(k.as_str()), by_key.get(k)) {
                (Some(t), _) => entry_from_track(t, song),
                (None, Some(e)) => BaseEntry { song_id: song.or_else(|| e.song_id.clone()), hidden: false, ..(*e).clone() },
                (None, None) => BaseEntry { remote_id: Some(k.clone()), song_id: song, ..Default::default() },
            }
        })
        .collect();
    let server_after: Vec<String> = result.iter().filter_map(|e| e.song_id.clone()).collect();
    let server_edits = merge::edits_between(&server, &server_after);
    let to_spotify = Counts::of(&merged.remote);
    let to_navia = Counts::of(&server_edits);
    Ok(SyncPlan {
        playlist_id: playlist_id.to_string(),
        source_id: info.source_id,
        to_spotify,
        to_navia,
        missing: result.iter().filter(|e| e.placeholder()).cloned().collect(),
        navia_only: result.iter().filter(|e| e.remote_id.is_none()).count(),
        lookups,
        spotify_lookups: (asked, found),
        remote_calls: 0,
        remote_edits: merged.remote,
        remote_uids: remote.items.iter().map(|i| i.uid.clone()).collect(),
        server_before: server,
        server_after,
        result,
    })
}

/// the uids of the list as the edits left it, read again where an edit added songs.
struct Remote<'a> {
    lib: &'a SpotifyLibrary,
    id: &'a str,
    /// (track id, uid when known), in order.
    list: Vec<(String, Option<String>)>,
}

impl Remote<'_> {
    async fn uid(&mut self, at: usize) -> Result<String, SyncError> {
        if self.list[at].1.is_none() {
            let fresh: RemotePlaylist = self.lib.playlist(self.id).await?;
            if fresh.items.len() != self.list.len() || fresh.items.iter().zip(&self.list).any(|(i, (t, _))| &i.track.id != t) {
                return Err(SyncError::Changed);
            }
            self.list = fresh.items.into_iter().map(|RemoteItem { uid, track }| (track.id, Some(uid))).collect();
        }
        Ok(self.list[at].1.clone().expect("read again"))
    }

    async fn place_after(&mut self, index: usize) -> Result<Place, SyncError> {
        Ok(match index {
            0 => Place::Top,
            i => Place::After(self.uid(i - 1).await?),
        })
    }
}

/// sends Spotify's edits, answers how many requests changed it.
async fn apply_remote(lib: &SpotifyLibrary, plan: &SyncPlan) -> Result<usize, SyncError> {
    if plan.remote_edits.is_empty() {
        return Ok(0);
    }
    let mut calls = 0;
    let read = lib.playlist(&plan.source_id).await?;
    if !read.whole() || read.items.iter().map(|i| &i.uid).ne(plan.remote_uids.iter()) {
        return Err(SyncError::Changed);
    }
    let mut remote = Remote { lib, id: &plan.source_id, list: read.items.into_iter().map(|i| (i.track.id, Some(i.uid))).collect() };
    let removes: Vec<usize> = plan.remote_edits.iter().filter_map(|e| if let Edit::Remove { index, .. } = e { Some(*index) } else { None }).collect();
    if !removes.is_empty() {
        // removals come first, from the bottom up, so each index is still the original one.
        let uids: Vec<String> = removes.iter().map(|&i| remote.list[i].1.clone().expect("read")).collect();
        lib.remove(&plan.source_id, &uids).await?;
        calls += 1;
        for i in removes {
            remote.list.remove(i);
        }
    }
    let rest: Vec<&Edit> = plan.remote_edits.iter().filter(|e| !matches!(e, Edit::Remove { .. })).collect();
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            Edit::Insert { index, .. } => {
                // a run of songs added one after another goes in one request.
                let mut ids = Vec::new();
                let mut j = i;
                while let Some(Edit::Insert { index: at, entry, .. }) = rest.get(j) {
                    if *at != index + ids.len() {
                        break;
                    }
                    ids.push(entry.key.clone());
                    j += 1;
                }
                let place = remote.place_after(*index).await?;
                lib.add(&plan.source_id, &ids, &place).await?;
                calls += 1;
                for (n, id) in ids.into_iter().enumerate() {
                    remote.list.insert(index + n, (id, None));
                }
                i = j;
            }
            Edit::Move { from, to, .. } => {
                let uid = remote.uid(*from).await?;
                let item = remote.list.remove(*from);
                let place = remote.place_after(*to).await?;
                lib.move_items(&plan.source_id, &[uid], &place).await?;
                calls += 1;
                remote.list.insert(*to, item);
                i += 1;
            }
            Edit::Remove { .. } => i += 1,
        }
    }
    Ok(calls)
}

async fn apply_server(syncer: &Syncer, plan: &SyncPlan, form: bool) -> Result<(), SyncError> {
    if plan.server_before == plan.server_after {
        return Ok(());
    }
    let id = plan.playlist_id.as_str();
    let mut want: HashMap<&str, usize> = HashMap::new();
    for s in &plan.server_after {
        *want.entry(s).or_default() += 1;
    }
    let mut removes = Vec::new();
    let mut kept = Vec::new();
    for (i, s) in plan.server_before.iter().enumerate() {
        match want.get_mut(s.as_str()) {
            Some(n) if *n > 0 => {
                *n -= 1;
                kept.push(s.clone());
            }
            _ => removes.push(i),
        }
    }
    if !removes.is_empty() {
        syncer.remove_from_playlist(id, &plan.server_before, &removes, form).await?;
    }
    let mut owed: HashMap<&str, usize> = HashMap::new();
    for s in &plan.server_after {
        *owed.entry(s).or_default() += 1;
    }
    for s in &kept {
        if let Some(n) = owed.get_mut(s.as_str()) {
            *n -= 1;
        }
    }
    let mut adds = Vec::new();
    for s in &plan.server_after {
        if let Some(n) = owed.get_mut(s.as_str()).filter(|n| **n > 0) {
            *n -= 1;
            adds.push(s.clone());
        }
    }
    if !adds.is_empty() {
        syncer.add_to_playlist(id, &adds, form).await?;
    }
    let now: Vec<String> = kept.into_iter().chain(adds).collect();
    if now != plan.server_after {
        syncer.save_playlist_order(id, &now, &plan.server_after).await?;
    }
    Ok(())
}

/// carries out a plan: Spotify's edits first (checked against the list the plan read), then the
/// server's, then the new base.
async fn apply(syncer: &Syncer, db: &Library, lib: &SpotifyLibrary, plan: &mut SyncPlan, form: bool) -> Result<(), SyncError> {
    plan.remote_calls = apply_remote(lib, plan).await?;
    apply_server(syncer, plan, form).await?;
    two_way::store_base(db, &plan.playlist_id, &plan.result)?;
    Ok(())
}

/// one sync, however it was started: both sides read, merged and the edits sent. a Spotify list
/// that moved on between the read and the edits is read again once.
pub async fn sync(syncer: &Syncer, db: &Library, deezer: &Deezer, lib: &SpotifyLibrary, playlist_id: &str, form: bool, mut on: impl FnMut(Progress)) -> Result<SyncPlan, SyncError> {
    auto_sync::exclusive(playlist_id, async {
        let mut tries = 0;
        loop {
            let mut plan = plan(syncer, db, deezer, lib, playlist_id, &mut on).await?;
            match apply(syncer, db, lib, &mut plan, form).await {
                Err(SyncError::Changed) if tries == 0 => tries += 1,
                done => return done.map(|_| plan),
            }
        }
    })
    .await
}

/// the agreed list at a two-way import: the source's songs in order, each with the library song
/// it was imported as, the rest dimmed.
pub(crate) fn import_base(tracks: &[SourceTrack], matches: &[super::TrackMatch]) -> Vec<BaseEntry> {
    let mut taken = HashSet::new();
    tracks
        .iter()
        .zip(matches)
        .map(|(t, m)| {
            let sure = matches!(m.confidence(), Some(Confidence::Exact | Confidence::Likely));
            // the playlist holds a song once, so a repeat stays dimmed rather than look removed.
            let song = m.found.as_ref().filter(|c| sure && taken.insert(c.song.id.clone())).map(|c| c.song.id.clone());
            entry_from_track(t, song)
        })
        .collect()
}
