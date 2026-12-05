//! public Spotify playlists through the signed-in account: found by a search, and one opened
//! with only the songs the library has, matched as an import matches. answers are kept in
//! memory for a few minutes, so typing, going back and opening again ask nothing new. saving
//! one is the import itself (`sync::import_whole`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::spotify::{strip_tags, unescape};
use super::spotify_library::{FoundPlaylist, LibraryError, SpotifyLibrary};
use super::{Progress, Service, SourceTrack, TrackMatch, UserAction, match_playlist, plan};
use crate::deezer::Deezer;
use crate::library::Library;

/// playlists asked for one page of a search.
pub const SEARCH_PAGE: usize = 20;
/// a search pages no further than this many playlists.
pub const SEARCH_MAX: usize = 100;
/// how long a search or an opened playlist is kept.
const KEEP: Duration = Duration::from_secs(600);
/// answers kept at most, of each kind.
const KEPT_MAX: usize = 64;

/// an opened playlist: what the service says about it and the library songs it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    pub playlist: FoundPlaylist,
    /// songs the service says it has.
    pub total: u32,
    /// the library's songs in the playlist's order, each once (exact and likely matches).
    pub song_ids: Vec<String>,
    /// false while ISRC lookups may still find more.
    pub settled: bool,
    /// every song in the playlist's order: a library song (once), or one the library lacks.
    pub rows: Vec<OpenedRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OpenedRow {
    Song(String),
    Missing(SourceTrack),
}

/// the playlist in its order, taking the songs an import takes (exact and likely matches).
fn opened_rows(tracks: &[SourceTrack], matches: &[TrackMatch]) -> Vec<OpenedRow> {
    let taken: std::collections::HashSet<String> = plan("", "", false, matches, &[]).song_ids.into_iter().collect();
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for (track, m) in tracks.iter().zip(matches) {
        match m.found.as_ref().map(|f| f.song.id.clone()).filter(|id| taken.contains(id)) {
            Some(id) if seen.insert(id.clone()) => rows.push(OpenedRow::Song(id)),
            Some(_) => {}
            None => rows.push(OpenedRow::Missing(track.clone())),
        }
    }
    rows
}

struct Kept<T> {
    at: Instant,
    value: T,
}

/// each page of a search, by `page_key`.
static SEARCHES: Mutex<Option<HashMap<String, Kept<Vec<FoundPlaylist>>>>> = Mutex::new(None);
static OPENED: Mutex<Option<HashMap<String, Kept<Opened>>>> = Mutex::new(None);

fn kept<T: Clone>(map: &Mutex<Option<HashMap<String, Kept<T>>>>, key: &str) -> Option<T> {
    let guard = map.lock().expect("public playlists");
    guard.as_ref()?.get(key).filter(|k| k.at.elapsed() < KEEP).map(|k| k.value.clone())
}

fn keep<T>(map: &Mutex<Option<HashMap<String, Kept<T>>>>, key: &str, value: T) {
    let mut guard = map.lock().expect("public playlists");
    let m = guard.get_or_insert_with(HashMap::new);
    m.retain(|_, k| k.at.elapsed() < KEEP);
    if m.len() >= KEPT_MAX
        && let Some(oldest) = m.iter().min_by_key(|(_, k)| k.at).map(|(key, _)| key.clone())
    {
        m.remove(&oldest);
    }
    m.insert(key.to_string(), Kept { at: Instant::now(), value });
}

/// the query as a key: case and spacing don't make a new search.
pub fn query_key(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// a search's first `pages` pages, and whether a further page may find more.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub playlists: Vec<FoundPlaylist>,
    pub more: bool,
}

fn page_key(key: &str, page: usize) -> String {
    format!("{key}\n{page}")
}

/// how many pages fit under `SEARCH_MAX`.
fn page_cap(pages: usize) -> usize {
    pages.clamp(1, SEARCH_MAX.div_ceil(SEARCH_PAGE))
}

/// joins pages in order, each playlist once. a short page is the last.
fn join(pages: &[Vec<FoundPlaylist>], cap: usize) -> Found {
    let mut seen = std::collections::HashSet::new();
    let mut playlists: Vec<FoundPlaylist> = pages.iter().flatten().filter(|p| seen.insert(p.id.clone())).cloned().collect();
    playlists.truncate(SEARCH_MAX);
    let more = pages.len() == cap && pages.last().is_some_and(|p| p.len() >= SEARCH_PAGE) && playlists.len() < SEARCH_MAX && cap < page_cap(usize::MAX);
    Found { playlists, more }
}

/// the search's first `pages` pages kept from earlier, without asking. `None` unless all are kept.
pub fn kept_search(query: &str, pages: usize) -> Option<Found> {
    let key = query_key(query);
    let cap = page_cap(pages);
    let mut got = Vec::new();
    for page in 0..cap {
        let found = kept(&SEARCHES, &page_key(&key, page))?;
        let short = found.len() < SEARCH_PAGE;
        got.push(found);
        if short {
            break;
        }
    }
    Some(join(&got, cap))
}

/// drops every kept answer, at a sign-in or sign-out, so no account sees another's.
pub(crate) fn forget() {
    *SEARCHES.lock().expect("public playlists") = None;
    *OPENED.lock().expect("public playlists") = None;
}

/// an opened playlist's matches belong to one library.
fn opened_key(db: &Library, id: &str) -> String {
    format!("{}\n{id}", db.path().display())
}

/// public playlists for a query, its first `pages` pages of `SEARCH_PAGE`. an empty query, no
/// account, a changed web player or a limit answer the first page with an error, and the apps show
/// no section then. a later page that fails ends the list quietly with what came before.
pub async fn search(lib: &SpotifyLibrary, query: &str, pages: usize) -> Result<Found, LibraryError> {
    let key = query_key(query);
    if key.is_empty() {
        return Ok(Found::default());
    }
    if !lib.signed_in() {
        return Err(LibraryError::SignedOut);
    }
    let cap = page_cap(pages);
    let mut got: Vec<Vec<FoundPlaylist>> = Vec::new();
    for page in 0..cap {
        let found = match kept(&SEARCHES, &page_key(&key, page)) {
            Some(found) => found,
            None => match lib.search_playlists(&key, page * SEARCH_PAGE, SEARCH_PAGE).await {
                Ok(found) => {
                    keep(&SEARCHES, &page_key(&key, page), found.clone());
                    found
                }
                Err(e) if page == 0 => return Err(e),
                Err(e) => {
                    tracing::info!("playlist search page {page}: {e}");
                    return Ok(Found { more: false, ..join(&got, cap) });
                }
            },
        };
        let short = found.len() < SEARCH_PAGE;
        got.push(found);
        if short {
            break;
        }
    }
    Ok(join(&got, cap))
}

/// opens a public playlist: reads it whole and matches it. `early` hears the matches by name
/// before the slower ISRC lookups, when there are any.
pub async fn open(db: &Library, deezer: &Deezer, lib: &SpotifyLibrary, id: &str, mut early: impl FnMut(&Opened)) -> Result<Opened, LibraryError> {
    if !lib.signed_in() {
        return Err(LibraryError::SignedOut);
    }
    let key = opened_key(db, id);
    if let Some(opened) = kept(&OPENED, &key) {
        return Ok(opened);
    }
    let remote = lib.playlist(id).await?;
    let mut tracks: Vec<SourceTrack> = remote.items.into_iter().map(|i| i.track).collect();
    let playlist = FoundPlaylist {
        id: id.to_string(),
        name: unescape(&remote.name),
        description: unescape(&strip_tags(&remote.description)).trim().to_string(),
        owner_name: unescape(&remote.owner_name),
        picture: remote.pictures.cover,
        owner_picture: remote.pictures.owner,
    };
    let mut opened = Opened { playlist, total: remote.total.max(tracks.len() as u32), song_ids: Vec::new(), settled: false, rows: Vec::new() };
    // the matcher holds the tracks while it works, the early answer needs them too.
    let listed = tracks.clone();
    let mut so_far = vec![TrackMatch::default(); tracks.len()];
    let (matches, _) = match_playlist(db, deezer, Service::Spotify, &mut tracks, UserAction::by_listener(), |p| match p {
        Progress::Track(i, m) => {
            if let Some(at) = so_far.get_mut(i) {
                *at = m.clone();
            }
        }
        Progress::Lookups { done: 0, .. } => {
            opened.song_ids = plan("", "", false, &so_far, &[]).song_ids;
            opened.rows = opened_rows(&listed, &so_far);
            early(&opened);
        }
        Progress::Lookups { .. } => {}
    })
    .await;
    opened.song_ids = plan("", "", false, &matches, &[]).song_ids;
    opened.rows = opened_rows(&tracks, &matches);
    opened.settled = true;
    keep(&OPENED, &key, opened.clone());
    Ok(opened)
}


#[cfg(test)]
mod tests {
    use super::*;

    fn page(from: usize, n: usize) -> Vec<FoundPlaylist> {
        (from..from + n).map(|i| FoundPlaylist { id: i.to_string(), ..Default::default() }).collect()
    }

    #[test]
    fn pages_join_once_each_and_stop_at_a_short_page_or_the_cap() {
        let full = join(&[page(0, SEARCH_PAGE)], 1);
        assert_eq!(full.playlists.len(), SEARCH_PAGE);
        assert!(full.more, "a full page may have more behind it");
        let short = join(&[page(0, SEARCH_PAGE), page(SEARCH_PAGE, 3)], 2);
        assert!(!short.more);
        let repeated = join(&[page(0, SEARCH_PAGE), page(SEARCH_PAGE - 1, SEARCH_PAGE)], 2);
        assert_eq!(repeated.playlists.len(), 2 * SEARCH_PAGE - 1, "a playlist on two pages shows once");
        let cap = page_cap(usize::MAX);
        let all: Vec<_> = (0..cap).map(|p| page(p * SEARCH_PAGE, SEARCH_PAGE)).collect();
        let capped = join(&all, cap);
        assert_eq!(capped.playlists.len(), SEARCH_MAX);
        assert!(!capped.more);
    }
}
