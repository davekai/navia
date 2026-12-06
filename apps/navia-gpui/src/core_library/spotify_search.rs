//! public playlists in Search through the connected Spotify account
//! (`navia_core::playlist_import::public`): a search a moment after typing stops, and a
//! playlist page opened with the library's songs. saving one is the import (`import_playlists`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use navia_core::deezer::Deezer;
use navia_core::playlist_import::public::{self, Found, Opened};
use navia_core::playlist_import::ImportError;
use navia_core::playlist_import::spotify_library::FoundPlaylist;

use super::spotify_connect::signed_in;
use super::{CoreLibrary, external_allowed};
use crate::core_player::CoreEvent;

/// typing pauses this long before the account is asked.
const SEARCH_SETTLE: Duration = Duration::from_millis(450);
/// answers are kept as long as the core keeps them, then asked again.
const KEEP: Duration = Duration::from_secs(600);
/// a search or a playlist that failed is asked again only this much later, so a page that rebuilds never loops.
const RETRY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
    /// the query asked last (its key) and how many pages, so a slower earlier answer can't replace it.
    wanted: String,
    wanted_pages: usize,
    /// the last answer, its query, when it came and how many pages it holds. it stays while more pages are asked.
    found: Option<(String, Found, Instant, usize)>,
    /// `wanted` failed then.
    search_failed: Option<Instant>,
    /// each opened playlist's answer and when it came.
    opened: HashMap<String, (Result<Opened, ImportError>, Instant)>,
    /// every playlist a search showed, by id, so an opened one has its head while it's read.
    seen: HashMap<String, FoundPlaylist>,
    opening: Vec<String>,
}

impl State {
    /// asking for `key` now would only repeat an answer still kept, or a failure too recent to try again.
    fn search_settled(&self, key: &str, pages: usize) -> bool {
        if self.wanted != key || self.wanted_pages != pages {
            return false;
        }
        match self.search_failed {
            Some(at) => at.elapsed() < RETRY,
            None => self.found.as_ref().is_none_or(|(k, _, at, got)| k != key || *got != pages || at.elapsed() < KEEP),
        }
    }

    fn open_settled(&self, id: &str) -> bool {
        self.opening.iter().any(|o| o == id)
            || self.opened.get(id).is_some_and(|(answer, at)| match answer {
                Ok(opened) => !opened.settled || at.elapsed() < KEEP,
                Err(_) => at.elapsed() < RETRY,
            })
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// moves whenever an answer lands, so the open page knows to build again.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(STATE.lock().unwrap().get_or_insert_with(State::default))
}

fn changed() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// the library closed (sign-out or an account switch): nothing found or opened for it stays.
pub fn reset() {
    *STATE.lock().unwrap() = None;
    changed();
}

/// changes when anything here changed.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

impl CoreLibrary {
    /// public playlists for the query, its first `pages` pages, asked a moment after typing stops (more pages of the
    /// same query at once), sends `CoreEvent::Refreshed` with the answer.
    pub fn search_spotify_playlists(self: &Arc<Self>, query: &str, pages: usize) {
        let key = public::query_key(query);
        let pages = pages.max(1);
        if key.is_empty() || !external_allowed() || !signed_in() || with(|s| s.search_settled(&key, pages)) {
            return;
        }
        if let Some(found) = public::kept_search(&key, pages) {
            with(|s| {
                s.wanted = key.clone();
                s.wanted_pages = pages;
                s.search_failed = None;
                s.seen.extend(found.playlists.iter().map(|p| (p.id.clone(), p.clone())));
                s.found = Some((key, found, Instant::now(), pages));
            });
            changed();
            return;
        }
        let typing = with(|s| {
            let typing = s.found.as_ref().is_none_or(|(k, ..)| *k != key);
            s.wanted = key.clone();
            s.wanted_pages = pages;
            s.search_failed = None;
            typing
        });
        let (this, library) = (self.clone(), self.spotify_library());
        self.rt.spawn(async move {
            if typing {
                tokio::time::sleep(SEARCH_SETTLE).await;
            }
            if !with(|s| s.wanted == key && s.wanted_pages == pages) {
                return;
            }
            let answer = public::search(&library, &key, pages).await;
            if let Err(e) = &answer {
                eprintln!("navia: playlist search on Spotify: {e}");
            }
            if with(|s| {
                let current = s.wanted == key && s.wanted_pages == pages;
                if current {
                    s.search_failed = answer.is_err().then(Instant::now);
                    let found = answer.unwrap_or_default();
                    s.seen.extend(found.playlists.iter().map(|p| (p.id.clone(), p.clone())));
                    s.found = Some((key.clone(), found, Instant::now(), pages));
                }
                current
            }) {
                changed();
                this.send(CoreEvent::Refreshed);
            }
        });
    }

    /// the answer for the query, once it came (the pages so far while more are asked), `None` while asking, signed
    /// out, or for another query.
    pub fn spotify_playlists_found(&self, query: &str) -> Option<Vec<FoundPlaylist>> {
        if !signed_in() {
            return None;
        }
        let key = public::query_key(query);
        with(|s| s.found.as_ref().filter(|(k, ..)| *k == key).map(|(_, f, ..)| f.playlists.clone()))
    }

    /// the query's `pages` pages are in and another page may find more.
    pub fn spotify_playlists_more(&self, query: &str, pages: usize) -> bool {
        let key = public::query_key(query);
        signed_in() && with(|s| s.found.as_ref().is_some_and(|(k, f, _, got)| *k == key && *got == pages.max(1) && f.more))
    }

    /// reads and matches a public playlist, unless it's being read, was read lately, or failed a moment ago (the page
    /// builds again on each answer, so a failure must not ask again at once), and sends `CoreEvent::Refreshed` as it's known.
    pub fn open_spotify_playlist(self: &Arc<Self>, id: &str) {
        if !external_allowed() || with(|s| s.open_settled(id)) {
            return;
        }
        let id = id.to_string();
        with(|s| s.opening.push(id.clone()));
        let (this, spotify, db) = (self.clone(), self.spotify_reader(), self.db.clone());
        self.rt.spawn(async move {
            let early_this = this.clone();
            let early_id = id.clone();
            let opened = match spotify {
                Some(spotify) => {
                    public::open(&db, Deezer::shared(), &spotify, &id, |o| {
                        with(|s| s.opened.insert(early_id.clone(), (Ok(o.clone()), Instant::now())));
                        changed();
                        early_this.send(CoreEvent::Refreshed);
                    })
                    .await
                }
                None => Err(ImportError::Connection("couldn't start the Spotify reader".into())),
            };
            with(|s| {
                s.opening.retain(|o| *o != id);
                s.opened.retain(|_, (_, at)| at.elapsed() < KEEP);
                s.opened.insert(id.clone(), (opened, Instant::now()));
            });
            changed();
            this.send(CoreEvent::Refreshed);
        });
    }

    /// the account is being asked for this query.
    pub fn spotify_playlists_pending(&self, query: &str) -> bool {
        let key = public::query_key(query);
        signed_in() && with(|s| s.wanted == key && s.found.as_ref().is_none_or(|(k, ..)| *k != key))
    }

    /// a playlist a search showed.
    pub fn spotify_playlist_seen(&self, id: &str) -> Option<FoundPlaylist> {
        with(|s| s.seen.get(id).cloned())
    }

    /// what's known of an opened public playlist: `None` while its first answer is on its way.
    pub fn spotify_playlist_opened(&self, id: &str) -> Option<Result<Opened, ImportError>> {
        with(|s| s.opened.get(id).map(|(answer, _)| answer.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_open_is_not_asked_again_until_the_retry_time() {
        let mut state = State::default();
        let failed = |ago: Duration| (Err(ImportError::NotFound), Instant::now() - ago);
        state.opened.insert("p".into(), failed(Duration::ZERO));
        assert!(state.open_settled("p"), "a page that rebuilds on the failure must not ask again at once");
        state.opened.insert("p".into(), failed(RETRY + Duration::from_secs(1)));
        assert!(!state.open_settled("p"));
    }

    #[test]
    fn a_failed_search_is_asked_again_after_the_retry_time() {
        let mut state = State { wanted: "q".into(), wanted_pages: 1, found: Some(("q".into(), Found::default(), Instant::now(), 1)), search_failed: Some(Instant::now()), ..Default::default() };
        assert!(state.search_settled("q", 1));
        state.search_failed = Some(Instant::now() - RETRY - Duration::from_secs(1));
        assert!(!state.search_settled("q", 1));
    }
}
