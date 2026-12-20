//! importing a playlist from a Deezer or Spotify link: read the playlist, find its songs in the
//! local library ([`matcher`]), and create a regular playlist on the server with the songs found.
//!
//! it's an action the listener starts, so it may ask Deezer with the recommendations switch off
//! ([`UserAction`]). nothing runs unless an import is under way, and everything it holds (the
//! source's answers, the matcher's lookups) goes when the import's future is dropped, dropping it
//! also stops requests in flight. only ISRCs found for Spotify tracks are kept, in the Deezer cache.

pub mod auto_sync;
pub mod liked_sync;
pub mod link;
pub mod live;
pub mod matcher;
pub mod merge;
pub mod progress;
pub mod public;
pub mod spotify;
pub mod spotify_library;
pub mod spotify_sync;
pub mod sync;
pub mod two_way;
pub mod version;

use std::time::Duration;

use tokio::time::Instant;

pub use crate::deezer::UserAction;
use crate::deezer::{Deezer, DeezerError, ListedTrack};
use crate::lanyard::matching::{first_credited, key};
use crate::library::Library;
use crate::library::sync::Syncer;
pub use link::{Link, Resolved, resolve};
pub use matcher::{CANDIDATES, Candidate, Confidence, Reason, TrackMatch, match_tracks};
pub use spotify::Spotify;
use version::Version;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Deezer,
    Spotify,
}

impl Service {
    pub fn name(self) -> &'static str {
        match self {
            Service::Deezer => "Deezer",
            Service::Spotify => "Spotify",
        }
    }

    /// the public web page of a playlist imported from this service.
    pub fn playlist_link(self, source_id: &str) -> String {
        match self {
            Service::Spotify if source_id == spotify::LIKED_SONGS => "https://open.spotify.com/collection/tracks".to_string(),
            Service::Spotify => format!("https://open.spotify.com/playlist/{source_id}"),
            Service::Deezer => format!("https://www.deezer.com/playlist/{source_id}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    #[error("this isn't a link to a Deezer or Spotify playlist")]
    BadLink,
    /// the service answers that there's no such public playlist.
    #[error("this playlist is private or no longer exists")]
    NotFound,
    /// the service's page or answer no longer has the expected shape.
    #[error("can't read this playlist: {0}")]
    Unreadable(String),
    #[error("couldn't reach the service: {0}")]
    Connection(String),
    #[error(transparent)]
    Deezer(DeezerError),
    /// the link is a profile, not a playlist: list its playlists instead.
    #[error("this is a profile, not a playlist")]
    Profile { service: Service, id: String },
}

impl From<DeezerError> for ImportError {
    fn from(e: DeezerError) -> Self {
        match e {
            // Deezer's "no data".
            DeezerError::Api { code: 800, .. } => ImportError::NotFound,
            DeezerError::Parse(m) => ImportError::Unreadable(m),
            e => ImportError::Deezer(e),
        }
    }
}

/// one song of the playlist being imported.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceTrack {
    /// the service's track id.
    pub id: String,
    pub title: String,
    /// credits as the service gives them, first credited first.
    pub artists: Vec<String>,
    /// empty when the service doesn't say.
    pub album: String,
    pub album_id: Option<String>,
    pub duration_s: Option<u32>,
    pub isrc: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourcePlaylist {
    pub service: Service,
    pub id: String,
    pub title: String,
    pub creator: String,
    pub description: String,
    /// songs the service says the playlist has.
    pub total: u32,
    /// the service's largest image link: shown in the dialog, and uploaded once as the new
    /// playlist's image ([`set_cover`]).
    pub picture: Option<String>,
    /// a link to the owner's picture on the service, when it gives one.
    pub owner_picture: Option<String>,
    pub tracks: Vec<SourceTrack>,
    /// fewer tracks could be read than `total`.
    pub truncated: bool,
    /// why, when `truncated`.
    pub shortfall: Option<Shortfall>,
}

/// why a playlist could only be read in part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortfall {
    /// the service says too many requests, try again after this (Unix ms) when it said.
    Limited { retry_at_ms: Option<i64> },
    /// the service didn't give the rest.
    Unavailable,
}

/// everything the Deezer side of one import may take.
const DEEZER_BUDGET: Duration = Duration::from_secs(60);
/// one Deezer search for a Spotify track's ISRC.
const SEARCH_BUDGET: Duration = Duration::from_secs(8);
/// a search hit must be this close in length to lend its ISRC.
const ISRC_LOOKUP_S: i64 = 2;
/// kept ISRCs for Spotify tracks: found, and none found.
const ISRC_KEEP_MS: i64 = 30 * 86_400_000;
const ISRC_MISS_KEEP_MS: i64 = 7 * 86_400_000;
const ISRC_PREFIX: &str = "spotify_isrc:";

/// reads the playlist a pasted link points at, following a short link first. `db` keeps what
/// Spotify's routes said for the next import.
pub async fn fetch(text: &str, db: Option<&Library>, deezer: &Deezer, action: UserAction) -> Result<SourcePlaylist, ImportError> {
    let spotify = Spotify::new(spotify::SPOTIFY_WEB, spotify::SPOTIFY_API, spotify::SPOTIFY_PARTNER, db.cloned())?;
    fetch_with(text, deezer, &spotify, action).await
}

/// [`fetch`] with another Spotify reader (tests).
pub async fn fetch_with(text: &str, deezer: &Deezer, spotify: &Spotify, action: UserAction) -> Result<SourcePlaylist, ImportError> {
    match resolve(text).await? {
        Resolved::Playlist { service, id } => read_source(service, &id, deezer, spotify, action).await,
        Resolved::Profile { service, id } => Err(ImportError::Profile { service, id }),
    }
}

/// reads one source playlist by its id.
pub async fn read_source(service: Service, id: &str, deezer: &Deezer, spotify: &Spotify, action: UserAction) -> Result<SourcePlaylist, ImportError> {
    match service {
        Service::Deezer => deezer_playlist(deezer, id, action).await,
        Service::Spotify => spotify.playlist(id).await,
    }
}

async fn deezer_playlist(deezer: &Deezer, id: &str, action: UserAction) -> Result<SourcePlaylist, ImportError> {
    let id: u64 = id.parse().map_err(|_| ImportError::BadLink)?;
    let p = deezer.playlist(id, Instant::now() + DEEZER_BUDGET, action).await?;
    let tracks: Vec<SourceTrack> = p.tracks.iter().map(deezer_track).collect();
    Ok(SourcePlaylist {
        service: Service::Deezer,
        id: p.id.to_string(),
        truncated: (tracks.len() as u32) < p.nb_tracks,
        shortfall: ((tracks.len() as u32) < p.nb_tracks).then_some(Shortfall::Unavailable),
        total: p.nb_tracks.max(tracks.len() as u32),
        title: p.title,
        creator: p.creator.name,
        description: p.description,
        picture: [p.picture_xl, p.picture_big].into_iter().find(|u| !u.is_empty()),
        owner_picture: None,
        tracks,
    })
}

pub(crate) fn deezer_track(t: &ListedTrack) -> SourceTrack {
    SourceTrack {
        id: t.id.to_string(),
        title: t.title.clone(),
        artists: vec![t.artist.name.clone()].into_iter().filter(|a| !a.is_empty()).collect(),
        album: t.album.title.clone(),
        album_id: (t.album.id != 0).then(|| t.album.id.to_string()),
        duration_s: t.duration.map(|d| d as u32),
        isrc: t.isrc.clone().map(|i| i.trim().to_ascii_uppercase()).filter(|i| !i.is_empty()),
    }
}

use crate::dates::now_ms;

/// whether two titles are the same recording: the same title and tags, an artist in common (each list already split
/// into names), and both lengths known and within `window_s`.
pub(crate) fn same_recording(ours: &str, theirs: &str, our_artists: &[String], their_artists: &[String], lengths: (Option<i64>, Option<i64>), window_s: i64) -> bool {
    let (ours, theirs) = (Version::parse(ours), Version::parse(theirs));
    if ours.core != theirs.core || !ours.same_recording(&theirs) || ours.cut != theirs.cut {
        return false;
    }
    if !their_artists.iter().any(|a| our_artists.contains(a)) {
        return false;
    }
    let (Some(a), Some(b)) = lengths else { return false };
    (a - b).abs() <= window_s
}

/// whether a Deezer search hit is the same recording as the track: the same title and tags, its
/// artist among the track's, the length within 2 s, and the same album when the track names one.
pub fn agrees(track: &SourceTrack, hit: &ListedTrack) -> bool {
    let artists: Vec<String> = track.artists.iter().flat_map(|a| crate::lanyard::matching::names(a)).collect();
    let lengths = (track.duration_s.map(|d| d as i64), hit.duration.map(|d| d as i64));
    if !same_recording(&track.title, &hit.title, &artists, &crate::lanyard::matching::names(&hit.artist.name), lengths, ISRC_LOOKUP_S) {
        return false;
    }
    track.album.is_empty() || crate::lanyard::matching::album_key(&track.album) == crate::lanyard::matching::album_key(&hit.album.title)
}

/// an ISRC for a track that has none, from a strict Deezer search at low priority, kept by the
/// track's id. `Ok(None)`: Deezer has no song that agrees.
pub async fn look_up_isrc(db: &Library, deezer: &Deezer, service: Service, track: &SourceTrack, action: UserAction) -> Result<Option<String>, DeezerError> {
    let cache_key = (!track.id.is_empty()).then(|| format!("{ISRC_PREFIX}{}:{}", service.name().to_ascii_lowercase(), track.id));
    let now = now_ms();
    if let Some(k) = &cache_key
        && let Some((at, value)) = crate::deezer::stored(db, k)
    {
        let keep = if value.is_empty() { ISRC_MISS_KEEP_MS } else { ISRC_KEEP_MS };
        if now - at < keep {
            crate::deezer::touch(db, k, now);
            return Ok(Some(value).filter(|v| !v.is_empty()));
        }
    }
    let Some(artist) = track.artists.first().map(|a| first_credited(a)) else { return Ok(None) };
    let words = format!("{} {}", artist, Version::parse(&track.title).bare);
    let hits = deezer.search_tracks(&words, Instant::now() + SEARCH_BUDGET, action).await?;
    // a hit without its ISRC isn't asked for again: the search answer has it nearly always.
    let isrc = hits.into_iter().find(|h| agrees(track, h)).and_then(|h| h.isrc).map(|i| i.trim().to_ascii_uppercase()).filter(|i| !i.is_empty());
    if let Some(k) = &cache_key {
        crate::deezer::store(db, k, isrc.as_deref().unwrap_or_default(), now);
    }
    Ok(isrc)
}

/// Deezer lookups one import may make at most, the rest match by name, album and length.
pub const IMPORT_LOOKUPS: usize = 500;
/// lookups under way at once: they share Deezer's pace with everything else, this only overlaps the waits.
const LOOKUP_CONCURRENCY: usize = 3;

/// what the ISRC lookups did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookupReport {
    /// tracks looked up on Deezer (kept answers included).
    pub asked: usize,
    pub found: usize,
    /// tracks that already matched exactly by name, album and length, so weren't looked up.
    pub not_needed: usize,
    /// tracks left without a lookup: past [`IMPORT_LOOKUPS`], after Deezer stopped answering, or
    /// all of them in a sync on its own with the switch off.
    pub left_out: usize,
    /// why lookups stopped early (Deezer's quota, the hour's allowance).
    pub stopped: Option<DeezerError>,
}

/// what a match run tells as it goes.
pub enum Progress<'a> {
    /// a track's match, a later one for the same index replaces it.
    Track(usize, &'a TrackMatch),
    Lookups { done: usize, of: usize },
    /// tracks whose match is final, of all of them: no lookup is left that could change it.
    Settled { done: usize, of: usize },
}

/// matches a playlist's tracks, showing each as soon as it's known: first by what the service
/// gave, then, for tracks without an ISRC that didn't match exactly, with an ISRC from a strict
/// Deezer search (not for Deezer's own tracks), then once more with album context.
pub async fn match_playlist(db: &Library, deezer: &Deezer, service: Service, tracks: &mut [SourceTrack], action: UserAction, on: impl FnMut(Progress)) -> (Vec<TrackMatch>, LookupReport) {
    match_playlist_as(db, deezer, service, tracks, Some(action), on).await
}

/// [`match_playlist`], with no lookups at all when `action` is `None` (the switch is off for
/// work that runs on its own).
pub(crate) async fn match_playlist_as(db: &Library, deezer: &Deezer, service: Service, tracks: &mut [SourceTrack], action: Option<UserAction>, mut on: impl FnMut(Progress)) -> (Vec<TrackMatch>, LookupReport) {
    use futures_util::StreamExt;
    let total = tracks.len();
    let looks = action.is_some() && service != Service::Deezer;
    let mut settled = 0;
    let mut counted = vec![false; total];
    let mut found = match_tracks(db, tracks, |i, m| {
        on(Progress::Track(i, m));
        if (!looks || tracks[i].isrc.is_some() || m.confidence() == Some(Confidence::Exact)) && !std::mem::replace(&mut counted[i], true) {
            settled += 1;
            on(Progress::Settled { done: settled, of: total });
        }
    });
    let mut report = LookupReport::default();
    let wanting: Vec<usize> = if service == Service::Deezer {
        Vec::new()
    } else {
        (0..tracks.len()).filter(|&i| tracks[i].isrc.is_none()).collect()
    };
    let (exact, wanting): (Vec<usize>, Vec<usize>) = wanting.into_iter().partition(|&i| found[i].confidence() == Some(Confidence::Exact));
    report.not_needed = exact.len();
    let Some(action) = action else {
        report.left_out = wanting.len();
        on(Progress::Settled { done: total, of: total });
        return (found, report);
    };
    report.left_out = wanting.len().saturating_sub(IMPORT_LOOKUPS);
    let wanting: Vec<usize> = wanting.into_iter().take(IMPORT_LOOKUPS).collect();
    let of = wanting.len();
    let mut settled = total - of;
    on(Progress::Settled { done: settled, of: total });
    if of > 0 {
        on(Progress::Lookups { done: 0, of });
        let jobs: Vec<(usize, SourceTrack)> = wanting.iter().map(|&i| (i, tracks[i].clone())).collect();
        let asks = jobs.into_iter().map(|(i, track)| async move { (i, look_up_isrc(db, deezer, service, &track, action).await) });
        let mut answers = futures_util::stream::iter(asks).buffer_unordered(LOOKUP_CONCURRENCY);
        let mut done = 0;
        while let Some((i, answer)) = answers.next().await {
            done += 1;
            match answer {
                Ok(Some(isrc)) => {
                    report.found += 1;
                    tracks[i].isrc = Some(isrc);
                    let again = match_tracks(db, std::slice::from_ref(&tracks[i]), |_, _| {}).pop().unwrap_or_default();
                    if again.confidence() > found[i].confidence() {
                        on(Progress::Track(i, &again));
                        found[i] = again;
                    }
                }
                Ok(None) => {}
                Err(e @ (DeezerError::Quota | DeezerError::BackingOff | DeezerError::HourlyCap)) => {
                    // stop here: what's left matches by name, album and length.
                    report.stopped = Some(e);
                    report.left_out += of - done;
                    on(Progress::Lookups { done, of });
                    break;
                }
                Err(_) => {}
            }
            report.asked += 1;
            on(Progress::Lookups { done, of });
            settled += 1;
            on(Progress::Settled { done: settled, of: total });
        }
    }
    if report.found > 0 {
        let last = match_tracks(db, tracks, |_, _| {});
        for (i, m) in last.into_iter().enumerate() {
            if m != found[i] {
                on(Progress::Track(i, &m));
                found[i] = m;
            }
        }
    }
    on(Progress::Settled { done: total, of: total });
    (found, report)
}

/// what an import would create, without writing anything.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportPlan {
    pub name: String,
    pub description: String,
    pub public: bool,
    /// the library songs, in the playlist's order, each once.
    pub song_ids: Vec<String>,
    pub exact: usize,
    pub likely: usize,
    /// unsure matches left out unless chosen.
    pub unsure: usize,
    pub missing: usize,
}

/// the plan for these matches: exact and likely songs always, unsure ones only when chosen
/// (`take_unsure`, by track index), and a song listed twice only once.
pub fn plan(name: &str, description: &str, public: bool, matches: &[TrackMatch], take_unsure: &[usize]) -> ImportPlan {
    let mut out = ImportPlan { name: name.trim().to_string(), description: description.trim().to_string(), public, song_ids: Vec::new(), exact: 0, likely: 0, unsure: 0, missing: 0 };
    let mut seen = std::collections::HashSet::new();
    for (i, m) in matches.iter().enumerate() {
        let take = match m.confidence() {
            Some(Confidence::Exact) => {
                out.exact += 1;
                true
            }
            Some(Confidence::Likely) => {
                out.likely += 1;
                true
            }
            Some(Confidence::Unsure) => {
                out.unsure += 1;
                take_unsure.contains(&i)
            }
            None => {
                out.missing += 1;
                false
            }
        };
        if take
            && let Some(found) = &m.found
            && seen.insert(found.song.id.clone())
        {
            out.song_ids.push(found.song.id.clone());
        }
    }
    out
}

/// creates the planned playlist on the server and stores it: the songs in one go, then its
/// description and visibility. returns the new playlist's id.
pub async fn create(syncer: &Syncer, plan: &ImportPlan, form: bool) -> crate::Result<Option<String>> {
    if plan.name.is_empty() || plan.song_ids.is_empty() {
        return Err(crate::Error::Sync("an imported playlist needs a name and at least one song".into()));
    }
    let Some(id) = syncer.create_playlist_with(&plan.name, &plan.song_ids, form).await? else { return Ok(None) };
    if !plan.description.is_empty() || plan.public {
        let details = crate::client::PlaylistDetails { name: None, comment: Some(plan.description.clone()).filter(|d| !d.is_empty()), public: plan.public.then_some(true) };
        syncer.update_playlist_details(&id, details).await?;
    }
    Ok(Some(id))
}

/// what became of the source's image on a new playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cover {
    /// the source has none, so the playlist keeps the library's collage.
    None,
    Set,
    /// the playlist was made, but its image couldn't be set, why, in words.
    Failed(String),
}

const COVER_TIMEOUT: Duration = Duration::from_secs(20);
const COVER_MAX_BYTES: usize = 20 * 1024 * 1024;
/// Spotify's 300 px image ids and their 640 px siblings: a playlist's own image, an album cover.
const SPOTIFY_COVER_SIZES: [(&str, &str); 2] = [("/image/ab67706f00000002", "/image/ab67706f00000003"), ("/image/ab67616d00001e02", "/image/ab67616d0000b273")];
const SPOTIFY_MOSAIC: &str = "https://mosaic.scdn.co/";

/// the links to try for an image, largest first: Spotify gives some playlist images only at
/// 300 px, while the same image at 640 px sits under a sibling id (a grid under a sibling size).
pub fn cover_links(picture: &str) -> Vec<String> {
    let mut out = Vec::new();
    if picture.starts_with("https://i.scdn.co/") {
        out.extend(SPOTIFY_COVER_SIZES.iter().filter(|(small, _)| picture.contains(small)).map(|(small, large)| picture.replacen(small, large, 1)));
    }
    if let Some(rest) = picture.strip_prefix(SPOTIFY_MOSAIC)
        && let Some((size, tail)) = rest.split_once('/')
        && size.parse::<u32>().is_ok_and(|s| s < 640)
    {
        out.push(format!("{SPOTIFY_MOSAIC}640/{tail}"));
    }
    out.push(picture.to_string());
    out
}

/// one image, read whole within a size cap, an answer that isn't an image is refused.
async fn download_image(http: &reqwest::Client, link: &str) -> Result<Vec<u8>, String> {
    if !(link.starts_with("https://") || link.starts_with("http://")) {
        return Err("not a web link".into());
    }
    let mut response = http.get(link).send().await.map_err(|e| e.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("the service answered HTTP {}", response.status().as_u16()));
    }
    if response.content_length().is_some_and(|n| n as usize > COVER_MAX_BYTES) {
        return Err("the image is too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url().to_string())? {
        if bytes.len() + chunk.len() > COVER_MAX_BYTES {
            return Err("the image is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    image::guess_format(&bytes).map_err(|_| "the service's answer isn't an image".to_string())?;
    Ok(bytes)
}

/// downloads the source's image once and uploads it as the new playlist's image, the way a
/// picked image is. only for a playlist an import just created: updates never touch the image.
pub async fn set_cover(syncer: &Syncer, playlist_id: &str, source: &SourcePlaylist) -> Cover {
    let Some(picture) = source.picture.as_deref().filter(|p| !p.is_empty()) else { return Cover::None };
    let http = match reqwest::Client::builder().user_agent(crate::client::user_agent()).timeout(COVER_TIMEOUT).build() {
        Ok(h) => h,
        Err(e) => return Cover::Failed(e.to_string()),
    };
    let mut last = String::new();
    let mut bytes = None;
    for link in cover_links(picture) {
        match download_image(&http, &link).await {
            Ok(b) => {
                bytes = Some(b);
                break;
            }
            Err(e) => last = e,
        }
    }
    let Some(bytes) = bytes else {
        tracing::info!("imported playlist's image not downloaded: {last}");
        return Cover::Failed(format!("couldn't download {}'s image: {last}", source.service.name()));
    };
    match syncer.set_playlist_image_bytes(playlist_id, bytes).await {
        Ok(_) => Cover::Set,
        Err(e) => {
            tracing::info!("imported playlist's image not uploaded: {e}");
            Cover::Failed(e.to_string())
        }
    }
}

/// whether a name is already used by one of the library's playlists, compared as keys.
pub fn name_taken(db: &Library, name: &str) -> bool {
    let wanted = key(name);
    !wanted.is_empty() && db.playlist_targets().unwrap_or_default().iter().any(|p| key(&p.name) == wanted)
}
