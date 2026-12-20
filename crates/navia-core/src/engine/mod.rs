//! Navia's own Autoplay engine. The "Server" mode lives in `crate::autoplay` instead.
//!
//! A context starts when the listener starts a song, list or radio. Nothing is offered until its
//! answers are in. then the plan is sealed and only walked, never reordered. when it runs low and the source has other
//! songs, they join its end.

pub mod deezer_src;
pub mod eval;
pub mod fatigue;
pub mod junk;
pub mod offers;
pub mod plan;
pub mod playlog;
pub mod sequence;
pub mod server_src;
pub mod spotify_src;
pub mod together;

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::client::Song;
use crate::library::Library;

/// Which Autoplay plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoplayMode {
    /// Navia's own engine. The default.
    #[default]
    Navia,
    /// The server's similar songs in its order, cleaned of repeats.
    Server,
}

impl AutoplayMode {
    pub fn as_str(self) -> &'static str {
        match self {
            AutoplayMode::Navia => "navia",
            AutoplayMode::Server => "server",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "navia" => Some(AutoplayMode::Navia),
            "server" => Some(AutoplayMode::Server),
            _ => None,
        }
    }
}

/// The mode's key in the library's `meta` table, "navia" or "server". Absent means Navia.
const MODE_KEY: &str = "autoplay_mode";

/// This account's Autoplay mode. Navia unless the listener chose Server.
pub fn mode(db: &Library) -> AutoplayMode {
    db.meta(MODE_KEY).ok().flatten().as_deref().and_then(AutoplayMode::parse).unwrap_or_default()
}

/// Saves this account's Autoplay mode.
pub fn set_mode(db: &Library, mode: AutoplayMode) -> crate::Result<()> {
    db.set_meta(MODE_KEY, Some(mode.as_str()))
}

/// The `meta` key recording which one-time mode migrations this library has had.
const MODE_MIGRATION_KEY: &str = "autoplay_mode_migration";
/// Migration 1 puts every account on the Navia mode once. Choosing Server later sticks.
const MODE_MIGRATION: &str = "1";

/// Runs the mode migration once per library. The mode and the mark are written together, so an
/// interrupted run repeats rather than half-applies.
pub(crate) fn migrate_mode(db: &Library) -> crate::Result<()> {
    if db.meta(MODE_MIGRATION_KEY)?.as_deref() == Some(MODE_MIGRATION) {
        return Ok(());
    }
    db.write_quiet(|tx| {
        crate::library::put_meta(tx, MODE_KEY, Some(AutoplayMode::Navia.as_str()))?;
        crate::library::put_meta(tx, MODE_MIGRATION_KEY, Some(MODE_MIGRATION))
    })
}

#[cfg(test)]
mod mode_tests {
    use super::*;
    use crate::library::LibraryConfig;

    #[test]
    fn the_update_puts_every_account_on_navia_once() {
        let dir = tempfile::tempdir().unwrap();
        let config = LibraryConfig { path: dir.path().join("lib.sqlite") };
        // An existing account that had chosen Server.
        {
            let lib = Library::open(&config).unwrap();
            set_mode(&lib, AutoplayMode::Server).unwrap();
            lib.set_meta(MODE_MIGRATION_KEY, None).unwrap();
        }
        let lib = Library::open(&config).unwrap();
        assert_eq!(mode(&lib), AutoplayMode::Navia);
        // Choosing Server afterwards sticks across launches.
        set_mode(&lib, AutoplayMode::Server).unwrap();
        drop(lib);
        let lib = Library::open(&config).unwrap();
        assert_eq!(mode(&lib), AutoplayMode::Server);
        drop(lib);
        // A new account starts on Navia and is marked, so its later choice sticks too.
        let fresh = LibraryConfig { path: dir.path().join("fresh.sqlite") };
        let lib = Library::open(&fresh).unwrap();
        assert_eq!(mode(&lib), AutoplayMode::Navia);
        assert_eq!(lib.meta(MODE_MIGRATION_KEY).unwrap().as_deref(), Some(MODE_MIGRATION));
    }
}

/// How long an offered song counts as Autoplay's pick if it starts playing.
const OFFER_KEEP: Duration = Duration::from_secs(6 * 3600);

/// In-memory state shared through the [`Library`] handle, so the play recorder and Autoplay agree
/// on who chose a song.
#[derive(Default)]
pub struct Shared {
    offered: Mutex<HashMap<String, (AutoplayMode, Instant)>>,
    /// the current context's anchors. a fetch for older ones asks nothing outside.
    current: Mutex<Vec<String>>,
    /// the server's cleaned similar songs per anchor for this session (`server_src`), oldest first.
    cleaned: Mutex<Vec<(String, Vec<Song>)>>,
    together: Mutex<Option<(together::Mark, std::sync::Arc<together::History>)>>,
    spread: Mutex<Option<(spotify_src::SpreadMark, std::sync::Arc<spotify_src::Spread>)>>,
    pub(crate) smart_recent: Mutex<std::collections::VecDeque<String>>,
}

impl Shared {
    pub fn set_current(&self, anchors: &[String]) {
        *self.current.lock().expect("current") = anchors.to_vec();
    }

    /// Whether these are still the Autoplay context's anchors.
    pub fn is_current(&self, anchors: &[String]) -> bool {
        *self.current.lock().expect("current") == anchors
    }

    /// the server's cleaned similar songs for this anchor, when known this session.
    pub fn cleaned(&self, anchor: &str) -> Option<Vec<Song>> {
        self.cleaned.lock().expect("cleaned").iter().find(|(a, _)| a == anchor).map(|(_, s)| s.clone())
    }

    /// keeps the server's cleaned similar songs for this anchor for the session.
    pub fn keep_cleaned(&self, anchor: &str, songs: Vec<Song>) {
        let mut kept = self.cleaned.lock().expect("cleaned");
        kept.retain(|(a, _)| a != anchor);
        kept.push((anchor.to_string(), songs));
        let over = kept.len().saturating_sub(server_src::KEEP_ANCHORS);
        kept.drain(..over);
    }

    pub(crate) fn together(&self, mark: together::Mark) -> Option<std::sync::Arc<together::History>> {
        self.together.lock().expect("together").as_ref().filter(|(m, _)| *m == mark).map(|(_, h)| h.clone())
    }

    pub(crate) fn take_together(&self) -> Option<(together::Mark, std::sync::Arc<together::History>)> {
        self.together.lock().expect("together").take()
    }

    pub(crate) fn keep_together(&self, mark: together::Mark, history: std::sync::Arc<together::History>) {
        *self.together.lock().expect("together") = Some((mark, history));
    }

    pub(crate) fn spread(&self, mark: spotify_src::SpreadMark) -> Option<std::sync::Arc<spotify_src::Spread>> {
        self.spread.lock().expect("spread").as_ref().filter(|(m, _)| *m == mark).map(|(_, s)| s.clone())
    }

    pub(crate) fn keep_spread(&self, mark: spotify_src::SpreadMark, spread: std::sync::Arc<spotify_src::Spread>) {
        *self.spread.lock().expect("spread") = Some((mark, spread));
    }

    /// Songs Autoplay is offering now, in `mode`.
    pub fn note_offered<'a>(&self, ids: impl Iterator<Item = &'a str>, mode: AutoplayMode) {
        let now = Instant::now();
        let mut offered = self.offered.lock().expect("offered");
        offered.retain(|_, (_, at)| now.duration_since(*at) < OFFER_KEEP);
        for id in ids {
            offered.insert(id.to_string(), (mode, now));
        }
    }

    /// whether Autoplay offered this song lately, without forgetting it.
    pub fn was_offered(&self, id: &str) -> bool {
        self.offered.lock().expect("offered").get(id).is_some_and(|(_, at)| at.elapsed() < OFFER_KEEP)
    }

    /// Whether a song that just started was Autoplay's, and in which mode. Forgets it after.
    pub fn take_offered(&self, id: &str) -> Option<AutoplayMode> {
        let mut offered = self.offered.lock().expect("offered");
        let (mode, at) = offered.remove(id)?;
        (at.elapsed() < OFFER_KEEP).then_some(mode)
    }
}

/// Spotify and Deezer are asked only once a song has played this long, so quick skips ask nothing.
pub const SETTLE: Duration = Duration::from_secs(2);
/// how long the neighbor artists may take before the plan is sealed with what came.
pub const EXTERNAL_TIMEOUT: Duration = Duration::from_secs(6);
/// how long the server's similar songs may take. some servers look each one up on other services first.
pub const SERVER_TIMEOUT: Duration = Duration::from_secs(5);
/// A started list's last songs that anchor its context.
pub const ANCHORS: usize = 3;

/// A song's genre tag, or "".
pub fn genre_of(song: &Song) -> &str {
    song.genre.as_deref().filter(|g| !g.is_empty()).or_else(|| song.genres.first().map(|g| g.name.as_str())).unwrap_or("")
}

/// The Navia mode's state for one listening session, kept inside [`crate::autoplay::Autoplay`].
#[derive(Debug, Default)]
pub struct Navia {
    /// Increments with every new context. Picks carry it.
    context: u64,
    /// The context's anchors, newest first.
    anchors: Vec<String>,
    /// The server's similar songs per anchor, kept for the session.
    similar: HashMap<String, Vec<Song>>,
    /// the outside services' answer once the ask finished. `Some(None)` when they're off.
    neighbors: Option<Option<plan::Neighbors>>,
    spotify: Vec<Song>,
    previous: Vec<Song>,
    outside: bool,
    asking: Option<Vec<String>>,
    plan: Option<Vec<Row>>,
    /// rows before this place were offered and never move.
    offered_upto: usize,
    /// whether asking again brings other songs.
    goes_on: bool,
    /// the last ask read all it may and still found too few.
    spent: bool,
    /// the last offer came up short of what was wanted.
    low: bool,
    /// ...or not all of it was new songs that fit.
    thin: bool,
    /// an answer that came while the plan stood, its songs not added yet.
    more: bool,
    /// asking again brought nothing new.
    dry: bool,
    /// what's known holds no further songs.
    all_in: bool,
    /// the plan came back from an earlier launch, so nothing around its anchors is known yet.
    resumed: bool,
}

#[derive(Clone, Debug)]
struct Row {
    song: Song,
    /// it fits and wasn't suggested before.
    new: bool,
}

/// What Autoplay must not offer: songs heard, removed or queued, by id or version, and junk.
pub struct Skip<'a> {
    pub ids: Vec<&'a HashSet<String>>,
    pub versions: Vec<&'a HashSet<String>>,
    pub junk: junk::Filter,
    /// what Autoplay suggested before (`plan::Inputs::earlier`), asked only when a plan is worked out.
    pub earlier: Option<&'a dyn Fn() -> HashMap<String, usize>>,
    /// breaks ties in a new plan (`plan::Inputs::turn`).
    pub turn: u64,
}

impl Skip<'_> {
    fn skips(&self, song: &Song, version: &str) -> bool {
        self.ids.iter().any(|s| s.contains(&song.id)) || self.versions.iter().any(|s| s.contains(version)) || self.junk.leaves_out(song)
    }
}

impl Navia {
    /// Starts a context with these anchors unless it's the current one, dropping the old plan and
    /// any pending ask. Returns the context's id.
    pub fn set_context(&mut self, db: Option<&Library>, anchors: Vec<String>) -> u64 {
        if anchors.is_empty() || (anchors == self.anchors && self.context > 0) {
            return self.context;
        }
        self.context += 1;
        self.anchors = anchors;
        self.neighbors = None;
        self.spotify.clear();
        self.previous.clear();
        self.outside = false;
        self.asking = None;
        self.plan = None;
        self.offered_upto = 0;
        self.goes_on = false;
        self.spent = false;
        self.low = false;
        self.thin = false;
        self.more = false;
        self.dry = false;
        self.all_in = false;
        self.resumed = false;
        if let Some(db) = db {
            db.engine_shared().set_current(&self.anchors);
        }
        self.context
    }

    pub fn restart(&mut self, db: Option<&Library>, anchors: Vec<String>) -> u64 {
        if anchors.is_empty() {
            return self.context;
        }
        self.anchors.clear();
        self.set_context(db, anchors)
    }

    /// a context with the rows it offered when the app quit, in their places.
    pub fn resume(&mut self, db: Option<&Library>, anchors: Vec<String>, rows: Vec<Song>, goes_on: bool) {
        self.restart(db, anchors);
        self.similar.extend(self.anchors.iter().map(|a| (a.clone(), Vec::new())));
        self.neighbors = Some(None);
        self.offered_upto = rows.len();
        self.plan = Some(rows.into_iter().map(|song| Row { song, new: true }).collect());
        (self.goes_on, self.resumed) = (goes_on, true);
    }

    pub fn goes_on(&self) -> bool {
        self.goes_on
    }

    pub fn context_id(&self) -> u64 {
        self.context
    }

    /// The anchors, newest first.
    pub fn anchors(&self) -> &[String] {
        &self.anchors
    }

    /// the anchors to ask about when answers are missing or the plan runs low, and no ask is pending.
    pub fn wanted_fetch(&self) -> Option<Vec<String>> {
        if self.anchors.is_empty() || self.asking.as_ref() == Some(&self.anchors) || self.done() && !self.runs_low() {
            return None;
        }
        Some(self.anchors.clone())
    }

    fn runs_low(&self) -> bool {
        !self.more && !self.dry && (self.low && (self.goes_on || self.resumed) || self.thin && self.goes_on && !self.spent)
    }

    /// whether the context's answers are in.
    pub fn done(&self) -> bool {
        self.neighbors.is_some() && self.anchors.iter().all(|a| self.similar.contains_key(a))
    }

    pub fn begin_fetch(&mut self, seeds: &[String]) {
        self.asking = Some(seeds.to_vec());
    }

    /// What an ask for `seeds` brought. The server's answers are kept for later contexts; for
    /// this context's anchors it completes the context, so the next [`Navia::songs`] seals the
    /// plan, or adds to it when it stands. answers for an older context only fill the cache.
    pub fn finish(&mut self, seeds: Vec<String>, answers: crate::autoplay::Answers) {
        if self.asking.as_ref() == Some(&seeds) {
            self.asking = None;
        }
        for (seed, songs) in seeds.iter().zip(answers.similar) {
            self.similar.insert(seed.clone(), songs);
        }
        if seeds != self.anchors || self.neighbors.is_some() && !self.runs_low() {
            return;
        }
        self.more = self.plan.is_some();
        self.neighbors = Some(answers.neighbors);
        // what was named before stays known behind the new songs.
        for (known, fresh) in [(&mut self.spotify, answers.spotify), (&mut self.previous, answers.previous)] {
            let ids: HashSet<String> = fresh.iter().map(|s| s.id.clone()).collect();
            known.retain(|s| !ids.contains(&s.id));
            known.splice(0..0, fresh);
        }
        self.outside = answers.outside;
        (self.goes_on, self.spent, self.resumed) = (answers.goes_on, answers.spent, false);
    }

    pub fn fetching(&self) -> bool {
        self.asking.is_some()
    }

    /// The plan as it stands.
    pub fn planned(&self) -> impl Iterator<Item = &Song> {
        self.plan.iter().flatten().map(|r| &r.song)
    }

    /// Whether the plan is sealed.
    pub fn sealed(&self) -> bool {
        self.plan.is_some()
    }

    /// Up to `limit` songs to offer after `queue`, skipping what `skip` or the queue holds. None
    /// before the answers are in.
    pub fn songs(&mut self, db: Option<&Library>, queue: &[String], skip: &Skip, limit: usize) -> Vec<Song> {
        if self.anchors.is_empty() || !self.done() {
            return Vec::new();
        }
        let mut plan = match self.plan.take() {
            None => self.build(db, queue, skip, &[]),
            Some(mut plan) if std::mem::take(&mut self.more) => {
                // the new songs go before what wasn't offered yet, unless that's new too.
                let waiting = plan.split_off(self.offered_upto.min(plan.len()));
                plan.extend(waiting.into_iter().filter(|r| r.new));
                let added = self.build(db, queue, skip, &plan);
                self.dry = !added.iter().any(|r| r.new);
                self.all_in = false;
                plan.extend(added);
                plan
            }
            Some(plan) => plan,
        };
        let no = db.map(|db| db.not_recommended_filter()).unwrap_or_default();
        let free = |r: &Row| !skip.skips(&r.song, &crate::autoplay::song_version(&r.song)) && !queue.contains(&r.song.id) && !no.blocks(&r.song);
        let walk = |plan: &[Row]| -> Vec<usize> { (0..plan.len()).filter(|i| free(&plan[*i])).take(limit).collect() };
        let mut at = walk(&plan);
        self.low = at.len() < limit;
        self.thin = plan.iter().filter(|r| r.new && free(r)).take(limit).count() < limit;
        // nothing to ask for that would fill it, so what's known does.
        if skip.earlier.is_some() && self.low && !self.all_in && self.asking.is_none() && !self.runs_low() {
            let added = self.build(db, queue, skip, &plan);
            self.all_in = added.is_empty();
            plan.extend(added);
            at = walk(&plan);
            self.low = at.len() < limit;
        }
        self.offered_upto = self.offered_upto.max(at.last().map_or(0, |i| i + 1));
        let out = at.into_iter().map(|i| plan[i].song.clone()).collect();
        self.plan = Some(plan);
        out
    }

    /// the songs for a new plan, or the ones to add after `standing`.
    fn build(&self, db: Option<&Library>, queue: &[String], skip: &Skip, standing: &[Row]) -> Vec<Row> {
        let anchors: Vec<Song> = self.anchors.iter().map(|id| db.and_then(|db| db.song(id).ok().flatten()).unwrap_or_else(|| Song { id: id.clone(), ..Default::default() })).collect();
        let similar: Vec<Vec<Song>> = self.anchors.iter().filter_map(|a| self.similar.get(a).cloned()).collect();
        let earlier = skip.earlier.map(|earlier| earlier());
        let inputs = plan::Inputs { anchors: &anchors, similar: &similar, neighbors: self.neighbors.as_ref().and_then(Option::as_ref), spotify: &self.spotify, previous: &self.previous, outside: self.outside, turn: skip.turn, earlier: earlier.as_ref() };
        let history = if standing.is_empty() { history(db, queue) } else { standing[standing.len().saturating_sub(sequence::SPREAD_WINDOW)..].iter().map(|r| sequence::Item::of(&r.song)).collect() };
        let have: HashSet<&str> = standing.iter().map(|r| r.song.id.as_str()).chain(queue.iter().map(String::as_str)).collect();
        let versions: HashSet<String> = standing.iter().map(|r| crate::autoplay::song_version(&r.song)).collect();
        let picks = plan::build(db, &inputs, &|s, v| skip.skips(s, v) || have.contains(s.id.as_str()) || versions.contains(v), &history);
        picks.into_iter().map(|p| Row { new: matches!(p.step, sequence::Step::Fits | sequence::Step::Overplayed), song: p.song }).collect()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// A list built around `anchors`, such as a For You mix, using the Navia plan without the
/// anchors themselves. unlike Autoplay's plan it isn't noted as an offer.
pub fn list_from(db: Option<&Library>, anchors: &[Song], answers: crate::autoplay::Answers, limit: usize) -> Vec<Song> {
    if anchors.is_empty() {
        return Vec::new();
    }
    // the app's own lists keep their order through the day they're made for.
    let turn = playlog::now_ms().div_euclid(86_400_000) as u64;
    let inputs = plan::Inputs { anchors, similar: &answers.similar, neighbors: answers.neighbors.as_ref(), spotify: &answers.spotify, previous: &answers.previous, outside: answers.outside, turn, earlier: None };
    let ids: HashSet<&str> = anchors.iter().map(|a| a.id.as_str()).collect();
    let versions: HashSet<String> = anchors.iter().map(crate::autoplay::song_version).collect();
    let junk = junk::Filter::after(anchors);
    let skip = |s: &Song, v: &str| ids.contains(s.id.as_str()) || versions.contains(v) || junk.leaves_out(s);
    plan::build(db, &inputs, &skip, &[]).into_iter().take(limit).map(|p| p.song).collect()
}

/// The last `n` songs of `queue`, oldest first, from the library.
pub fn queue_tail(db: &Library, queue: &[String], n: usize) -> Vec<Song> {
    queue[queue.len().saturating_sub(n)..].iter().filter_map(|id| db.song(id).ok().flatten()).collect()
}

/// What spacing counts before the plan, the end of the queue.
fn history(db: Option<&Library>, queue: &[String]) -> Vec<sequence::Item> {
    let Some(db) = db else { return Vec::new() };
    queue_tail(db, queue, sequence::SPREAD_WINDOW).iter().map(sequence::Item::of).collect()
}

#[cfg(test)]
mod tests {
    use super::playlog::{Ended, Origin, now_ms, record_end, record_start};
    use super::*;
    use crate::client::ArtistRef;

    fn song(id: &str, artist: &str) -> Song {
        Song { id: id.into(), title: id.into(), artist: Some(artist.into()), artists: vec![ArtistRef { id: format!("ar-{artist}"), name: artist.into() }], album_id: Some(format!("al-{id}")), ..Default::default() }
    }

    fn library() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&crate::library::LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        (dir, lib)
    }

    /// The server's answer for the anchor: 60 songs over 12 artists, best first.
    fn answer() -> Vec<Song> {
        (0..60).map(|i| song(&format!("s{i}"), &format!("A{}", i % 12))).collect()
    }

    #[test]
    fn an_app_list_ranks_the_plan_without_the_anchor_its_versions_or_junk() {
        let (_dir, db) = library();
        let anchor = song("a", "Lead");
        let mut similar = answer();
        let mut short = song("short", "A1");
        short.duration = Some(30);
        let mut karaoke = song("k", "A2");
        karaoke.title = "Hit (Karaoke Version)".into();
        let mut again = song("a2", "Lead");
        again.title = "a (Live)".into();
        similar.splice(0..0, [short, karaoke, again]);
        let answers = crate::autoplay::Answers { similar: vec![similar], ..Default::default() };
        let list = list_from(Some(&db), std::slice::from_ref(&anchor), answers, 20);
        assert_eq!(list.len(), 20);
        assert!(list.iter().all(|s| !["a", "a2", "short", "k"].contains(&s.id.as_str())), "{:?}", list.iter().map(|s| &s.id).collect::<Vec<_>>());
        assert!(list_from(Some(&db), &[], crate::autoplay::Answers::default(), 20).is_empty());
    }

    fn sealed(db: &Library, anchor: &str) -> Navia {
        let mut n = Navia::default();
        n.set_context(Some(db), vec![anchor.to_string()]);
        let seeds = n.wanted_fetch().unwrap();
        n.begin_fetch(&seeds);
        n.finish(seeds, crate::autoplay::Answers { similar: vec![answer()], ..Default::default() });
        n
    }

    fn nothing() -> Skip<'static> {
        Skip { ids: Vec::new(), versions: Vec::new(), junk: junk::Filter::default(), earlier: None, turn: 0 }
    }

    fn ids(songs: &[Song]) -> Vec<String> {
        songs.iter().map(|s| s.id.clone()).collect()
    }

    #[test]
    fn a_song_heard_skipped_or_shown_keeps_its_place_in_the_next_plan() {
        let (_d, db) = library();
        let before = ids(&sealed(&db, "anchor").songs(Some(&db), &[], &nothing(), 60));
        let now = now_ms();
        for (i, id) in before.iter().take(6).enumerate() {
            let at = now - 600_000 + i as i64 * 10_000;
            let row = record_start(&db, id, Some(200_000), if i % 2 == 0 { Origin::User } else { Origin::Autoplay(AutoplayMode::Navia) }, at).unwrap();
            let (heard, ended) = if i < 3 { (200_000, Ended::Finished) } else { (4_000, Ended::Skipped) };
            record_end(&db, row, heard, ended, false, at + 9_000).unwrap();
        }
        let shown: Vec<offers::Suggested> = before.iter().map(|id| offers::Suggested { song_id: id.clone(), track: None }).collect();
        offers::note_shown(&db, "anchor", AutoplayMode::Navia, &shown, now);
        offers::note_passed(&db, &before[..10], now);
        assert_eq!(ids(&sealed(&db, "anchor").songs(Some(&db), &[], &nothing(), 60)), before);
    }

    /// what was suggested before, the longest ago first.
    fn before(songs: &[&str]) -> HashMap<String, usize> {
        songs.iter().enumerate().map(|(i, id)| (crate::autoplay::song_version(&song(id, &format!("A{}", id[1..].parse::<usize>().unwrap() % 12))), i)).collect()
    }

    #[test]
    fn what_wasnt_suggested_comes_first_then_the_earlier_ones_longest_ago_first() {
        let (_d, db) = library();
        let offer = |earlier: HashMap<String, usize>| ids(&sealed(&db, "anchor").songs(Some(&db), &[], &Skip { earlier: Some(&|| earlier.clone()), ..nothing() }, 25));
        // the 60 songs of the answer fit. with 35 suggested, the 25 others fill the list
        let most: Vec<String> = (0..35).map(|i| format!("s{i}")).collect();
        let list = offer(before(&most.iter().map(String::as_str).collect::<Vec<_>>()));
        assert!(list.len() == 25 && list.iter().all(|id| !most.contains(id)), "{list:?}");
        // with 55 suggested the other 5 lead, and the rest come back in the order they were suggested
        let nearly: Vec<String> = (0..55).rev().map(|i| format!("s{i}")).collect();
        let list = offer(before(&nearly.iter().map(String::as_str).collect::<Vec<_>>()));
        assert_eq!(list.len(), 25);
        assert!(list[..5].iter().all(|id| !nearly.contains(id)) && list[5..].iter().all(|id| nearly.contains(id)), "{list:?}");
        assert_eq!(list[5..17], nearly[..12], "the longest ago first");
        // all suggested: still a whole list at once
        let all: Vec<String> = (0..60).map(|i| format!("s{i}")).collect();
        let list = offer(before(&all.iter().map(String::as_str).collect::<Vec<_>>()));
        assert_eq!(list[..12], all[..12]);
        assert_eq!(list.len(), 25);
    }

    #[test]
    fn a_plan_that_runs_low_is_carried_on_and_never_reordered() {
        let (_d, db) = library();
        let mut n = Navia::default();
        n.set_context(Some(&db), vec!["anchor".into()]);
        let ask = |n: &mut Navia, songs: Vec<Song>| {
            let seeds = n.wanted_fetch().expect("an ask");
            n.begin_fetch(&seeds);
            assert_eq!(n.wanted_fetch(), None, "one ask at a time");
            n.finish(seeds, crate::autoplay::Answers { similar: vec![songs], goes_on: true, ..Default::default() });
        };
        let batch = |from: usize, to: usize| (from..to).map(|i| song(&format!("s{i}"), &format!("A{i}"))).collect::<Vec<_>>();
        ask(&mut n, batch(0, 30));
        let first = ids(&n.songs(Some(&db), &[], &nothing(), 25));
        assert_eq!((first.len(), n.wanted_fetch()), (25, None), "enough left, nothing asked");
        let heard: HashSet<String> = first[..10].iter().cloned().collect();
        let walked = Skip { ids: vec![&heard], ..nothing() };
        let left = ids(&n.songs(Some(&db), &[], &walked, 25));
        assert_eq!(left.len(), 20);
        assert!(n.done(), "the rows stay up while more is asked");
        ask(&mut n, batch(20, 60));
        let longer = ids(&n.songs(Some(&db), &[], &walked, 25));
        assert_eq!((&longer[..20], longer.len()), (&left[..], 25), "the new songs join the end");
        assert_eq!(longer.iter().collect::<HashSet<_>>().len(), 25);
        // an ask that brings nothing new isn't repeated
        let heard: HashSet<String> = n.planned().take(50).map(|s| s.id.clone()).collect();
        let walked = Skip { ids: vec![&heard], ..nothing() };
        n.songs(Some(&db), &[], &walked, 25);
        ask(&mut n, batch(0, 60));
        n.songs(Some(&db), &[], &walked, 25);
        assert_eq!(n.wanted_fetch(), None);
    }

    #[test]
    fn fewer_repeats_plays_a_song_skipped_lately_a_little_later() {
        let (_d, db) = library();
        let now = now_ms();
        let before = record_start(&db, "prev", Some(200_000), Origin::User, now - 400_000).unwrap();
        record_end(&db, before, 200_000, Ended::Finished, false, now - 200_000).unwrap();
        let row = record_start(&db, "tired", Some(200_000), Origin::User, now - 200_000).unwrap();
        record_end(&db, row, 3_000, Ended::Skipped, false, now - 197_000).unwrap();
        let r = db.recency_by_id(&["tired".to_string(), "fresh".to_string()], &HashSet::new(), now as u64).unwrap();
        assert!(r[0] > 0.0 && r[0] <= fatigue::RECENCY_MAX && r[1] == 0.0, "{r:?}");
    }
}
