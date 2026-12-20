
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};


use super::Library;
use super::taste::{Taste, now_unix};
use crate::error::Result;

pub const HOME_AWAY_SECS: i64 = 3600;
/// albums on Home's Recently Added and Top Albums shelves.
pub const HOME_SHELF_ALBUMS: usize = 16;
/// albums Discover reads for its Recently Added shelf.
pub const DISCOVER_RECENT_ALBUMS: usize = 22;
/// albums and songs the All tab of search shows.
pub const SEARCH_ALBUMS_SHOWN: usize = 20;
pub const SEARCH_SONGS_SHOWN: usize = 12;

/// places in `matches` of the songs a search lists. All Results leaves out the songs its top card
/// shows, then keeps [`SEARCH_SONGS_SHOWN`]. other scopes list every match.
pub fn search_songs_shown<T: PartialEq>(matches: &[T], in_card: &[T], all_results: bool) -> Vec<usize> {
    if !all_results {
        return (0..matches.len()).collect();
    }
    (0..matches.len()).filter(|i| !in_card.contains(&matches[*i])).take(SEARCH_SONGS_SHOWN).collect()
}
const META_HOME_TURN: &str = "home_turn";

#[derive(Default)]
pub(crate) struct HomeState {
    wanted: AtomicBool,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    turn: Option<i64>,
    on_screen: bool,
    left_at: Option<i64>,
    taste: Option<Arc<Taste>>,
}

impl Library {
    fn home_seen(&self) -> MutexGuard<'_, Seen> {
        self.inner.home.seen.lock().expect("home state poisoned")
    }

    pub fn home_turn(&self) -> Result<i64> {
        self.turn_in(&mut self.home_seen())
    }

    pub fn home_taste(&self) -> Result<Arc<Taste>> {
        let mut seen = self.home_seen();
        if let Some(t) = &seen.taste {
            return Ok(t.clone());
        }
        let fresh = self.taste()?;
        seen.taste = Some(fresh.clone());
        Ok(fresh)
    }

    pub fn set_home_on_screen(&self, on: bool) {
        self.inner.home.wanted.store(on, Ordering::SeqCst);
    }

    pub fn home_settle(&self) -> Result<bool> {
        self.home_settle_at(now_unix())
    }

    pub fn home_settle_at(&self, now: i64) -> Result<bool> {
        let mut seen = self.home_seen();
        let on = self.inner.home.wanted.load(Ordering::SeqCst);
        if seen.on_screen == on {
            return Ok(false);
        }
        seen.on_screen = on;
        if !on {
            seen.left_at = Some(now);
            return Ok(false);
        }
        let mut moved = false;
        if seen.left_at.is_some_and(|left| now - left >= HOME_AWAY_SECS) {
            let next = self.turn_in(&mut seen)? + 1;
            self.save_turn(next)?;
            seen.turn = Some(next);
            moved = true;
        }
        Ok(self.repin(&mut seen)? || moved)
    }

    pub fn home_refresh(&self) -> Result<bool> {
        self.repin(&mut self.home_seen())
    }

    fn repin(&self, seen: &mut Seen) -> Result<bool> {
        let fresh = self.taste()?;
        let changed = seen.taste.as_ref().is_none_or(|old| !old.same_rows(&fresh));
        seen.taste = Some(fresh);
        Ok(changed)
    }

    fn turn_in(&self, seen: &mut Seen) -> Result<i64> {
        if let Some(turn) = seen.turn {
            return Ok(turn);
        }
        let saved: i64 = self.meta(META_HOME_TURN)?.and_then(|v| v.split(':').next()?.parse().ok()).unwrap_or(0);
        let turn = saved + 1;
        self.save_turn(turn)?;
        seen.turn = Some(turn);
        Ok(turn)
    }

    fn save_turn(&self, turn: i64) -> Result<()> {
        self.write_quiet(|tx| super::put_meta(tx, META_HOME_TURN, Some(&turn.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::native::ScrobbleEntry;
    use crate::client::{MusicFolder, Song};
    use crate::library::LibraryConfig;

    const NOW: i64 = 1_800_000_000;
    const MINUTE: i64 = 60;

    #[test]
    fn all_results_leaves_out_the_top_card_songs_before_counting() {
        let matches: Vec<u32> = (0..20).collect();
        let shown = search_songs_shown(&matches, &[0, 3], true);
        assert_eq!(shown.len(), SEARCH_SONGS_SHOWN);
        assert!(!shown.contains(&0) && !shown.contains(&3));
        assert_eq!(search_songs_shown(&matches, &[0, 3], false).len(), 20);
    }

    fn library(dir: &tempfile::TempDir) -> Library {
        let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cur = lib.begin_sync("1", None, false).unwrap();
        let song = |id: &str, plays: i64| Song { id: id.into(), title: id.to_uppercase(), artist_id: Some("a".into()), play_count: Some(plays), played: (plays > 0).then(|| "2026-11-01T00:00:00Z".into()), ..Default::default() };
        let songs = [song("x", 1), song("y", 0)];
        lib.apply_songs("1", &cur, songs.len() as u32, &songs).unwrap();
        lib
    }

    fn shown(lib: &Library, on: bool, now: i64) -> bool {
        lib.set_home_on_screen(on);
        lib.home_settle_at(now).unwrap()
    }

    fn play_y(lib: &Library) {
        lib.replace_recent_plays(&[ScrobbleEntry { id: 1, song_id: "y".into(), played_at: now_unix() - 3600 }]).unwrap();
    }

    #[test]
    fn a_launch_moves_the_turn_on_once() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir);
        assert_eq!(lib.home_turn().unwrap(), 1);
        assert_eq!(lib.clone().home_turn().unwrap(), 1, "steady for the rest of the run");
        drop(lib);
        let again = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        assert_eq!(again.home_turn().unwrap(), 2, "the next launch moves on from the saved turn");
    }

    #[test]
    fn home_moves_on_only_after_an_hour_away() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir);
        let first = lib.home_turn().unwrap();
        shown(&lib, true, NOW);
        assert_eq!(lib.home_turn().unwrap(), first);
        shown(&lib, false, NOW + MINUTE);
        assert!(!shown(&lib, true, NOW + MINUTE + HOME_AWAY_SECS - 1));
        assert_eq!(lib.home_turn().unwrap(), first);
        shown(&lib, false, NOW + 2 * HOME_AWAY_SECS);
        assert!(shown(&lib, true, NOW + 3 * HOME_AWAY_SECS));
        assert_eq!(lib.home_turn().unwrap(), first + 1);
        drop(lib);
        let again = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        assert_eq!(again.home_turn().unwrap(), first + 2);
    }

    #[test]
    fn home_never_moves_while_on_screen() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir);
        let first = lib.home_turn().unwrap();
        shown(&lib, true, NOW);
        assert!(!shown(&lib, true, NOW + 24 * HOME_AWAY_SECS));
        assert_eq!(lib.home_turn().unwrap(), first);
        shown(&lib, false, NOW + 24 * HOME_AWAY_SECS);
        assert!(!shown(&lib, true, NOW + 24 * HOME_AWAY_SECS + 10 * MINUTE));
        assert_eq!(lib.home_turn().unwrap(), first);
    }

    #[test]
    fn a_late_settle_applies_what_shows_now() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir);
        let first = lib.home_turn().unwrap();
        shown(&lib, true, NOW);
        lib.set_home_on_screen(false);
        lib.set_home_on_screen(true);
        assert!(!lib.home_settle_at(NOW + 2 * HOME_AWAY_SECS).unwrap());
        assert!(!lib.home_settle_at(NOW + 2 * HOME_AWAY_SECS).unwrap());
        assert_eq!(lib.home_turn().unwrap(), first);
    }

    #[test]
    fn new_plays_reach_home_when_it_opens_not_while_it_shows() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir);
        shown(&lib, true, NOW);
        let before = lib.home_taste().unwrap();
        assert_eq!(before.songs.len(), 1);
        play_y(&lib);
        assert_eq!(lib.taste().unwrap().songs.len(), 2);
        assert!(Arc::ptr_eq(&before, &lib.home_taste().unwrap()), "Home keeps what it shows");
        let turn = lib.home_turn().unwrap();
        shown(&lib, false, NOW + MINUTE);
        assert!(shown(&lib, true, NOW + 2 * MINUTE));
        assert_eq!(lib.home_taste().unwrap().songs.len(), 2);
        assert_eq!(lib.home_turn().unwrap(), turn);
        shown(&lib, false, NOW + 3 * MINUTE);
        assert!(!shown(&lib, true, NOW + 4 * MINUTE));
    }

    #[test]
    fn an_asked_for_sync_reaches_home_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(&dir);
        shown(&lib, true, NOW);
        lib.home_taste().unwrap();
        assert!(!lib.home_refresh().unwrap(), "nothing changed");
        play_y(&lib);
        assert!(lib.home_refresh().unwrap());
        assert_eq!(lib.home_taste().unwrap().songs.len(), 2);
    }
}
