//! Autoplay, which picks what plays once the queue runs out.
//! The Server mode uses `getSimilarSongs2` seeded with recent choices, and the Navia mode uses [`crate::engine`].
//! Apps keep the queue, and this module decides what Autoplay offers and when it takes over.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::audio::player::Repeat;
use crate::client::{Client, Song};
use crate::engine::{self, AutoplayMode, spotify_src};
use crate::library::Library;
use crate::playlist_import::spotify_library::SpotifyLibrary;

/// How many of the listener's latest choices seed Autoplay.
pub const SEED_COUNT: usize = 3;
/// Similar songs asked per seed in the Server mode.
pub const PER_SEED: u32 = 40;
/// how many of the context's last songs anchor Autoplay. the Navia mode keeps as many of the listener's latest
/// choices to fill its seeds.
pub const ANCHORS: usize = 12;
/// Autoplay asks for its songs while the queue shows, or once this few of the listener's own songs are left.
const FETCH_WHEN_LEFT: usize = 2;
/// How many preceding songs decide which versions Autoplay may continue with.
const JUNK_CONTEXT: usize = 3;
/// how many Autoplay songs the queue shows; the plan goes on past them, so the next of it fills in
/// behind as songs play or are removed.
pub const SHOWN: usize = 25;

/// Why the queue's Autoplay section looks the way it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoplayState {
    /// Songs to show.
    On,
    /// Turned off in Settings.
    Off,
    /// Repeat is on, so the list never ends. Shows a note instead of songs.
    Repeat,
    /// A station is playing, so there's no section.
    Station,
    /// The list is over but the plan isn't ready. Shows the heading with placeholder rows.
    Finding,
    /// The plan is ready and has nothing to offer, so there's no section.
    Empty,
    /// The list still has songs after the current one. No section yet, but songs can be fetched meanwhile.
    Later,
}

/// The section's state. `list_left` counts the list's songs still to come, not songs the listener queued.
pub fn state(enabled: bool, repeat: Repeat, station: bool, has_songs: bool, list_left: usize, ready: bool) -> AutoplayState {
    if station {
        AutoplayState::Station
    } else if !enabled {
        AutoplayState::Off
    } else if repeat != Repeat::Off {
        AutoplayState::Repeat
    } else if list_left > 0 {
        AutoplayState::Later
    } else if !ready {
        AutoplayState::Finding
    } else if has_songs {
        AutoplayState::On
    } else {
        AutoplayState::Empty
    }
}

/// whether Autoplay may ask for songs: they could soon be needed, and nothing else is about to fill the queue.
pub fn wants_fetch(enabled: bool, repeat: Repeat, station: bool, radio_waiting: bool, queue_visible: bool, own_left: usize) -> bool {
    enabled && !station && repeat == Repeat::Off && !radio_waiting && (queue_visible || own_left <= FETCH_WHEN_LEFT)
}

/// whether Autoplay should hand the player its next song now.
/// true only when nothing the listener queued or started is left after the current song, no Autoplay song is in the
/// player yet, and no Song Radio is still loading.
pub fn starts_now(enabled: bool, repeat: Repeat, station: bool, left_after_current: usize, handed_over: usize, radio_waiting: bool) -> bool {
    enabled && !station && repeat == Repeat::Off && left_after_current == 0 && handed_over == 0 && !radio_waiting
}

/// a key shared by versions of a song: the title without its decorations, and the main artist, both as
/// [`crate::lanyard::matching::key`]. a joined credit counts as its first artist.
pub fn version_key(title: &str, artist: &str) -> String {
    use crate::lanyard::matching::{first_credited, key, title_key};
    format!("{}|{}", title_key(title), key(first_credited(artist)))
}

/// The main artist, the first credited one or else the display artist.
pub fn main_artist(song: &Song) -> &str {
    song.artists.first().map(|a| a.name.as_str()).or(song.display_artist.as_deref()).or(song.artist.as_deref()).unwrap_or("")
}

/// [`version_key`] for a song.
pub fn song_version(song: &Song) -> String {
    version_key(&song.title, main_artist(song))
}

/// A song Autoplay must not offer: its id and its [`version_key`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Taken {
    pub id: String,
    pub version: String,
}

impl Taken {
    pub fn of(song: &Song) -> Self {
        Self { id: song.id.clone(), version: song_version(song) }
    }
}

/// one ask for Autoplay's songs, from [`Autoplay::next_ask`], given back with [`Autoplay::finish_answers`].
#[derive(Clone, Debug, Default)]
pub struct Ask {
    /// newest first.
    pub seeds: Vec<String>,
    pub mode: AutoplayMode,
    /// how long the outside services wait first, so a song skipped within it sends nothing.
    pub wait: std::time::Duration,
    /// a plan stands and runs low, so its rows stay up meanwhile.
    pub more: bool,
    context: u64,
    /// library songs that can't be offered: played, waiting or removed in this queue, or in the standing plan.
    had: HashSet<String>,
    /// what Autoplay suggested before, by version, 0 the longest ago.
    earlier: HashMap<String, usize>,
    /// Spotify ids to leave out, the ones that matter most last.
    left_out: Vec<String>,
    /// the same without what was suggested before.
    left_out_here: Vec<String>,
}

impl Ask {
    pub fn of(seeds: &[String], mode: AutoplayMode, wait: std::time::Duration) -> Self {
        Self { seeds: seeds.to_vec(), mode, wait, ..Default::default() }
    }
}

/// what one queue went through, forgotten when the listener starts another.
#[derive(Debug, Default)]
struct ThisQueue {
    id: Option<u64>,
    /// played or removed, never offered again here.
    gone: HashSet<String>,
    gone_versions: HashSet<String>,
    /// what Autoplay suggested in it, each once at its newest place.
    suggested: Vec<String>,
    /// played or suggested in Private Mode, so never named to a service.
    kept_here: HashSet<String>,
    /// the Spotify ids its answers gave library songs.
    tracks: HashMap<String, String>,
    /// Spotify ids its answers named that the library doesn't have.
    lacking: Vec<String>,
    asks: u64,
}

impl ThisQueue {
    fn leave(&mut self, taken: Taken) {
        self.gone.insert(taken.id);
        self.gone_versions.insert(taken.version);
    }

}

/// the rows on show, kept so a relaunch doesn't change them (`meta` key [`OFFER_KEY`]).
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct KeptOffer {
    queue: u64,
    context: u64,
    seeds: Vec<String>,
    refreshed: bool,
    goes_on: bool,
    rows: Vec<String>,
}

const OFFER_KEY: &str = "autoplay_offer";

/// Autoplay for one listening session.
/// Apps attach the library, report plays and choices, fetch when [`Autoplay::wanted_fetch`] asks,
/// and show [`Autoplay::songs`].
#[derive(Debug, Default)]
pub struct Autoplay {
    /// The library, for the mode setting, the play log and song details.
    lib: Option<Attached>,
    /// The mode in use while attached.
    mode: AutoplayMode,
    navia: engine::Navia,
    /// The listener's latest choices, newest first.
    chosen: Vec<String>,
    /// The queue context the anchors were taken for.
    context_key: Option<u64>,
    /// The songs last offered.
    offer: Vec<String>,
    /// what this context suggested, already noted in the library.
    noted: HashSet<String>,
    kept_offer: Option<KeptOffer>,
    private: bool,
    /// every song heard this session, for Fewer Repeats. Autoplay itself looks at `here`.
    heard: HashSet<String>,
    here: ThisQueue,
    /// The seeds wanted now, newest choice first.
    seeds: Vec<String>,
    /// The seeds `answers` were asked for.
    answered: Option<Vec<String>>,
    /// The seeds being asked for now.
    asking: Option<Vec<String>>,
    /// The server's answers, one list per seed, in seed order.
    answers: Vec<Vec<Song>>,
    based: Option<Based>,
}

#[derive(Clone, Debug)]
struct Based {
    seeds: Vec<String>,
    since: i64,
    refreshed: bool,
    /// Re-anchored on what was heard when its first ask started.
    asked: bool,
    prefetched: bool,
}

/// The attached library, wrapped because it has no `Debug`.
#[derive(Clone)]
struct Attached(Library);

impl std::fmt::Debug for Attached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Attached").field(&self.0.path()).finish()
    }
}

impl Autoplay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attaches the library. Attaching a different library starts over.
    pub fn attach(&mut self, db: Library) {
        if self.lib.as_ref().is_some_and(|a| a.0.path() != db.path()) {
            self.reset();
        }
        self.lib = Some(Attached(db));
        self.refresh_mode();
    }

    /// The account's mode once attached, else Server.
    pub fn mode(&self) -> AutoplayMode {
        if self.lib.is_some() { self.mode } else { AutoplayMode::Server }
    }

    /// Songs to ask the server for per seed.
    pub fn per_seed(&self) -> u32 {
        match self.mode() {
            AutoplayMode::Navia => engine::plan::SIMILAR_ASK,
            AutoplayMode::Server => PER_SEED,
        }
    }

    /// follows a change of the mode setting. answers are dropped, but what this queue had stays.
    fn refresh_mode(&mut self) {
        let Some(db) = self.lib.as_ref() else { return };
        let mode = engine::mode(&db.0);
        if mode != self.mode {
            self.mode = mode;
            self.answered = None;
            self.asking = None;
            self.answers.clear();
            self.navia.clear();
            // Ask about the context again in the new mode.
            self.context_key = None;
            self.chosen.clear();
        }
    }

    fn db(&self) -> Option<&Library> {
        self.lib.as_ref().map(|a| &a.0)
    }

    /// a song started playing, so it and its versions aren't offered again in this queue.
    pub fn heard(&mut self, song: &Song) {
        self.heard_taken(Taken::of(song));
    }

    /// Like [`Autoplay::heard`], for a song known only by id and version.
    pub fn heard_taken(&mut self, taken: Taken) {
        self.heard.insert(taken.id.clone());
        if self.private {
            self.here.kept_here.insert(taken.id.clone());
        }
        self.here.leave(taken);
    }

    /// the listener removed a song from Autoplay, or jumped past it to a later one, so it won't come back in this
    /// queue. Fewer Repeats counts it as a light skip.
    pub fn remove(&mut self, song: &Song) {
        self.remove_taken(Taken::of(song));
    }

    /// Like [`Autoplay::remove`], for a song known only by id and version.
    pub fn remove_taken(&mut self, taken: Taken) {
        if let Some(db) = self.db().filter(|db| db.engine_shared().was_offered(&taken.id)) {
            engine::offers::note_passed(db, std::slice::from_ref(&taken.id), engine::playlog::now_ms());
        }
        self.here.leave(taken);
    }

    /// Sets what the listener started. A new `key` makes the anchors the new seeds.
    /// The same key changes nothing, so a song Autoplay picked never starts a new context. `queue` is the queue's own
    /// id (`PlayQueue::id`), which stays while the same queue gets a new context.
    pub fn set_context<'a>(&mut self, queue: u64, key: u64, anchors: impl DoubleEndedIterator<Item = &'a str>) {
        self.refresh_mode();
        if self.context_key == Some(key) {
            return;
        }
        let latest = Self::latest(anchors);
        let (another, launched) = (self.here.id != Some(queue), self.here.id.is_none());
        if another {
            self.here = ThisQueue { id: Some(queue), ..Default::default() };
        }
        if launched && self.resume(queue, key) {
            return;
        }
        // The library doesn't have the songs yet, so ask again next time.
        if latest.is_empty() {
            return;
        }
        self.context_key = Some(key);
        self.start_context(latest, another);
    }

    /// takes up the rows that were on show when the app quit, if this is still their queue and context.
    fn resume(&mut self, queue: u64, key: u64) -> bool {
        if self.mode() != AutoplayMode::Navia {
            return false;
        }
        let Some(db) = self.db().cloned() else { return false };
        let kept: Option<KeptOffer> = db.meta(OFFER_KEY).ok().flatten().and_then(|v| serde_json::from_str(&v).ok());
        let Some(kept) = kept.filter(|k| (k.queue, k.context) == (queue, key) && !k.seeds.is_empty()) else { return false };
        let rows: Vec<Song> = kept.rows.iter().filter_map(|id| db.song(id).ok().flatten()).collect();
        if rows.is_empty() {
            return false;
        }
        self.context_key = Some(key);
        self.seeds = kept.seeds.iter().take(SEED_COUNT).cloned().collect();
        self.chosen = kept.seeds.clone();
        self.navia.resume(Some(&db), kept.seeds.clone(), rows, kept.goes_on);
        self.based = Some(Based { seeds: kept.seeds.clone(), since: engine::playlog::last_row(&db), refreshed: kept.refreshed, asked: true, prefetched: true });
        self.noted = kept.rows.iter().cloned().collect();
        self.here.suggested = kept.rows.clone();
        self.kept_offer = Some(kept);
        true
    }

    /// [`Autoplay::set_context`] without a queue, for tests and examples. It can only guess at new contexts.
    pub fn set_chosen<'a>(&mut self, chosen: impl DoubleEndedIterator<Item = &'a str>) {
        let latest = Self::latest(chosen);
        self.refresh_mode();
        if latest.first().is_some_and(|lead| !self.chosen.contains(lead)) {
            self.context_key = None;
            self.here = ThisQueue::default();
            self.start_context(latest, true);
        } else {
            self.seeds = latest.iter().take(SEED_COUNT).cloned().collect();
            self.chosen = latest;
        }
    }

    /// `over` starts anew even from the same songs, as another queue does.
    fn start_context(&mut self, latest: Vec<String>, over: bool) {
        self.seeds = latest.iter().take(SEED_COUNT).cloned().collect();
        let anchors: Vec<String> = latest.iter().take(engine::ANCHORS).cloned().collect();
        if self.mode() == AutoplayMode::Navia {
            let lib = self.lib.clone();
            let db = lib.as_ref().map(|a| &a.0);
            if over { self.navia.restart(db, anchors.clone()) } else { self.navia.set_context(db, anchors.clone()) };
        }
        self.based = Some(Based { seeds: anchors, since: self.db().map_or(0, engine::playlog::last_row), refreshed: false, asked: false, prefetched: false });
        self.offer.clear();
        self.noted.clear();
        self.chosen = latest;
    }

    pub fn refresh(&mut self, playing: Option<&str>) {
        self.refresh_mode();
        let seeds = match self.db() {
            Some(db) => engine::playlog::refresh_seeds(db, engine::playlog::now_ms(), playing, engine::ANCHORS),
            None => playing.filter(|p| !p.is_empty()).map(str::to_string).into_iter().collect(),
        };
        if seeds.is_empty() {
            return;
        }
        self.seeds = seeds.iter().take(SEED_COUNT).cloned().collect();
        self.answered = None;
        self.asking = None;
        self.answers.clear();
        if self.mode() == AutoplayMode::Navia {
            let lib = self.lib.clone();
            self.navia.restart(lib.as_ref().map(|a| &a.0), seeds.clone());
        }
        self.based = Some(Based { seeds: seeds.clone(), since: self.db().map_or(0, engine::playlog::last_row), refreshed: true, asked: true, prefetched: true });
        self.offer.clear();
        self.noted.clear();
        tracing::info!(context = self.context_id(), ?seeds, "autoplay refresh");
        self.chosen = seeds;
    }

    /// before a context's first ask, anchors it on the song playing and what was heard since the context began.
    pub fn anchor_on_heard(&mut self, playing: Option<&str>) {
        let Some(based) = self.based.as_mut().filter(|b| !b.asked) else { return };
        based.asked = true;
        let (since, own) = (based.since, based.seeds.clone());
        let seeds = match self.db() {
            Some(db) => {
                let mut events = engine::playlog::events_from_row(db, since).unwrap_or_default();
                // the row at the start is the context's own song only when it was logged first
                events.retain(|e| e.id > since || own.contains(&e.song_id));
                engine::playlog::refresh_seeds_from(&events, playing, engine::ANCHORS)
            }
            None => playing.filter(|p| !p.is_empty()).map(str::to_string).into_iter().collect(),
        };
        if seeds.is_empty() {
            return;
        }
        self.seeds = seeds.iter().take(SEED_COUNT).cloned().collect();
        self.noted.clear();
        if self.mode() == AutoplayMode::Navia {
            let lib = self.lib.clone();
            self.navia.set_context(lib.as_ref().map(|a| &a.0), seeds);
        }
    }

    pub fn stale(&self) -> bool {
        let (Some(db), Some(based)) = (self.db(), self.based.as_ref()) else { return false };
        let first = if based.refreshed { based.since + 1 } else { based.since };
        let events = engine::playlog::events_from_row(db, first).unwrap_or_default();
        stale_after(&events, &based.seeds, based.refreshed)
    }

    pub fn refreshed_from(&self) -> Option<&str> {
        self.based.as_ref().filter(|b| b.refreshed).and_then(|b| b.seeds.first()).map(String::as_str)
    }

    /// how long the outside services wait before they're asked, so a song skipped within it sends nothing. a refresh
    /// was asked for, so it doesn't wait.
    pub fn fetch_wait(&self) -> std::time::Duration {
        if self.based.as_ref().is_some_and(|b| b.refreshed) { std::time::Duration::ZERO } else { engine::SETTLE }
    }

    /// the anchors whose radios to fetch ahead, once per context, as a list starts. the answers are only kept, so the
    /// first offer is quick, and the plan still waits for what's heard.
    pub fn prefetch_wanted(&mut self) -> Option<Vec<String>> {
        if self.mode() != AutoplayMode::Navia {
            return None;
        }
        let based = self.based.as_mut().filter(|b| !b.prefetched && !b.asked)?;
        based.prefetched = true;
        Some(self.navia.anchors().to_vec()).filter(|a| !a.is_empty())
    }

    pub fn ready(&self) -> bool {
        match self.mode() {
            AutoplayMode::Navia => self.navia.anchors().is_empty() || self.navia.done(),
            AutoplayMode::Server => self.seeds.is_empty() || self.answered.as_ref().and_then(|a| a.first()) == self.seeds.first(),
        }
    }

    /// distinct ids from the end of `chosen`, newest first, up to [`ANCHORS`].
    fn latest<'a>(chosen: impl DoubleEndedIterator<Item = &'a str>) -> Vec<String> {
        let mut latest: Vec<String> = Vec::with_capacity(ANCHORS);
        for id in chosen.rev() {
            if latest.len() == ANCHORS {
                break;
            }
            if !id.is_empty() && !latest.iter().any(|s| s == id) {
                latest.push(id.to_string());
            }
        }
        latest
    }

    /// The Navia mode's context id, which changes whenever the listener starts something. 0 in the Server mode.
    pub fn context_id(&self) -> u64 {
        if self.mode() == AutoplayMode::Navia { self.navia.context_id() } else { 0 }
    }

    /// Whether `id` was offered for the current context. Apps hand a song over only then, so stale picks never play.
    pub fn offers(&self, id: &str) -> bool {
        self.offer.iter().any(|o| o == id)
    }

    /// The seeds in use, newest first.
    pub fn seeds(&self) -> &[String] {
        match self.mode() {
            AutoplayMode::Navia => self.navia.anchors(),
            AutoplayMode::Server => &self.seeds,
        }
    }

    /// Seeds to ask the server about, if the answers in hand are for other seeds and no ask is running.
    pub fn wanted_fetch(&self) -> Option<Vec<String>> {
        if self.mode() == AutoplayMode::Navia {
            return self.navia.wanted_fetch();
        }
        if self.seeds.is_empty() || self.answered.as_ref() == Some(&self.seeds) || self.asking.as_ref() == Some(&self.seeds) {
            return None;
        }
        Some(self.seeds.clone())
    }

    pub fn begin_fetch(&mut self, seeds: &[String]) {
        if self.mode() == AutoplayMode::Navia {
            return self.navia.begin_fetch(seeds);
        }
        self.asking = Some(seeds.to_vec());
    }

    /// the next ask to send, when one is wanted and none is under way: for a context's songs, or for more once its plan
    /// runs low. call it when songs may soon be needed ([`wants_fetch`]). `queue` is what the player holds.
    pub fn next_ask(&mut self, playing: Option<&str>, queue: &[Taken]) -> Option<Ask> {
        self.wanted_fetch()?;
        self.anchor_on_heard(playing);
        let seeds = self.wanted_fetch()?;
        self.begin_fetch(&seeds);
        self.here.asks += 1;
        let more = self.mode() == AutoplayMode::Navia && self.navia.sealed();
        let planned: Vec<&String> = self.navia.planned().map(|s| &s.id).collect();
        let had: HashSet<String> = queue.iter().map(|t| &t.id).chain(&self.here.gone).chain(planned.iter().copied()).cloned().collect();
        // the ones that matter most come last, since the oldest are dropped when it gets too long.
        let here: Vec<&String> = planned.into_iter().chain(&self.here.gone).chain(queue.iter().map(|t| &t.id)).collect();
        let before = self.db().map(engine::offers::suggested).unwrap_or_default();
        let named = |id: &String| self.track_of(id);
        let left_out_here = last_places(self.here.lacking.iter().cloned().chain(here.iter().filter_map(|id| named(id))));
        let sent = before.iter().filter_map(|s| if s.track.as_deref() == Some(engine::offers::KEEP_HERE) || self.here.kept_here.contains(&s.song_id) { None } else { s.track.clone().or_else(|| named(&s.song_id)) });
        let left_out = last_places(self.here.lacking.iter().cloned().chain(sent).chain(self.here.suggested.iter().filter_map(named)).chain(here.iter().filter_map(|id| named(id))));
        let wait = if more { std::time::Duration::ZERO } else { self.fetch_wait() };
        Some(Ask { seeds, mode: self.mode(), wait, more, context: self.context_id(), had, earlier: self.earlier(), left_out, left_out_here })
    }

    /// a song's Spotify id when it's known and may be named.
    fn track_of(&self, id: &String) -> Option<String> {
        if self.here.kept_here.contains(id) {
            return None;
        }
        self.here.tracks.get(id).cloned().or_else(|| spotify_src::kept_track_id(self.db()?, id).flatten())
    }

    /// what Autoplay suggested before, by version: the last ones from any queue, and everything from this one.
    fn earlier(&self) -> HashMap<String, usize> {
        let Some(db) = self.db() else { return HashMap::new() };
        let last: Vec<String> = engine::offers::suggested(db).into_iter().map(|s| s.song_id).collect();
        let known: HashSet<&String> = last.iter().collect();
        let older: Vec<&String> = self.here.suggested.iter().filter(|id| !known.contains(id)).collect();
        older.into_iter().chain(&last).enumerate().filter_map(|(i, id)| Some((song_version(&db.song(id).ok().flatten()?), i))).collect()
    }

    /// whether names of songs may leave this computer. what's played or suggested while they may not is never sent later.
    pub fn set_private(&mut self, private: bool) {
        self.private = private;
    }

    /// the rows last offered are on the screen, so they count as suggested.
    pub fn on_show(&mut self) {
        let offer = self.offer.clone();
        self.suggest(&offer);
        if self.mode() == AutoplayMode::Navia
            && let (Some(queue), Some(context), Some(db)) = (self.here.id, self.context_key, self.db())
        {
            let kept = KeptOffer { queue, context, seeds: self.navia.anchors().to_vec(), refreshed: self.refreshed_from().is_some(), goes_on: self.navia.goes_on(), rows: offer };
            if self.kept_offer.as_ref() != Some(&kept) {
                if let Err(e) = db.set_meta(OFFER_KEY, serde_json::to_string(&kept).ok().as_deref()) {
                    tracing::warn!("autoplay offer: {e}");
                }
                self.kept_offer = Some(kept);
            }
        }
    }

    /// an offered song went to the player, so it counts as suggested whether the queue is on the screen or not.
    pub fn handed_over(&mut self, id: &str) {
        self.suggest(&[id.to_string()]);
    }

    fn suggest(&mut self, ids: &[String]) {
        let Some(lead) = self.seeds().first().cloned() else { return };
        let new: Vec<String> = ids.iter().filter(|id| !self.noted.contains(*id)).cloned().collect();
        if new.is_empty() {
            return;
        }
        if self.private {
            self.here.kept_here.extend(new.iter().cloned());
        }
        let track = |id: &String| if self.private { Some(engine::offers::KEEP_HERE.to_string()) } else { self.track_of(id) };
        let songs: Vec<engine::offers::Suggested> = new.iter().map(|id| engine::offers::Suggested { song_id: id.clone(), track: track(id) }).collect();
        if let Some(db) = self.db() {
            engine::offers::note_shown(db, &lead, self.mode(), &songs, engine::playlog::now_ms());
        }
        self.here.suggested.retain(|id| !new.contains(id));
        self.here.suggested.extend(new.iter().cloned());
        self.noted.extend(new);
    }

    /// Stores the server's answers for `seeds`, one list per seed.
    /// Nothing is offered until the newest choice is answered.
    pub fn finish_fetch(&mut self, seeds: Vec<String>, answers: Vec<Vec<Song>>) {
        if self.mode() == AutoplayMode::Navia {
            return self.navia.finish(seeds, Answers { similar: answers, ..Default::default() });
        }
        if self.asking.as_ref() == Some(&seeds) {
            self.asking = None;
        }
        self.answered = Some(seeds);
        self.answers = answers;
    }

    pub fn fetching(&self) -> bool {
        self.asking.is_some() || self.navia.fetching()
    }

    /// takes what [`answer`] brought for `ask`, unless the listener moved on meanwhile.
    pub fn finish_answers(&mut self, ask: Ask, answers: Answers) {
        if self.mode() == AutoplayMode::Navia {
            if ask.context == self.context_id() {
                self.here.tracks.extend(answers.tracks.clone());
                self.here.lacking.extend(answers.lacking.iter().cloned());
                self.navia.finish(ask.seeds, answers);
            }
            return;
        }
        self.finish_fetch(ask.seeds, answers.similar);
    }

    /// Song ids heard this session, for Fewer Repeats (`queue_order::recency`).
    pub fn heard_ids(&self) -> &HashSet<String> {
        &self.heard
    }

    /// Forgets everything, for sign out or a server change. Stays attached.
    pub fn reset(&mut self) {
        let lib = self.lib.take();
        *self = Self::default();
        if let Some(lib) = lib {
            self.attach(lib.0);
        }
    }

    /// up to `limit` songs to offer after `queue`, skipping what's in it and what this queue played or lost, with their
    /// versions.
    pub fn songs(&mut self, queue: &[Taken], limit: usize) -> Vec<Song> {
        if self.mode() == AutoplayMode::Navia {
            let ids: HashSet<String> = queue.iter().map(|t| t.id.clone()).collect();
            let versions: HashSet<String> = queue.iter().map(|t| t.version.clone()).collect();
            let order: Vec<String> = queue.iter().map(|t| t.id.clone()).collect();
            let junk = self.junk_filter(&order);
            let mut navia = std::mem::take(&mut self.navia);
            let earlier = || self.earlier();
            let skip = engine::Skip { ids: vec![&self.here.gone, &ids], versions: vec![&self.here.gone_versions, &versions], junk, earlier: Some(&earlier), turn: self.here.id.unwrap_or(0).wrapping_add(self.here.asks) };
            let lib = self.lib.clone();
            let out = navia.songs(lib.as_ref().map(|a| &a.0), &order, &skip, limit);
            self.navia = navia;
            if let Some(db) = self.db() {
                db.engine_shared().note_offered(out.iter().map(|s| s.id.as_str()), AutoplayMode::Navia);
            }
            self.offer = out.iter().map(|s| s.id.clone()).collect();
            return out;
        }
        // Offer nothing until the newest choice is answered, never the last context's songs.
        if self.answered.as_ref().and_then(|a| a.first()) != self.seeds.first() {
            return Vec::new();
        }
        let order: Vec<String> = queue.iter().map(|t| t.id.clone()).collect();
        let junk = self.junk_filter(&order);
        let no = self.db().map(|db| db.not_recommended_filter()).unwrap_or_default();
        let out = self.server_songs(queue, limit, |s| no.blocks(s) || self.lib.is_some() && junk.leaves_out(s));
        if let Some(db) = self.db() {
            db.engine_shared().note_offered(out.iter().map(|s| s.id.as_str()), AutoplayMode::Server);
        }
        self.offer = out.iter().map(|s| s.id.clone()).collect();
        out
    }

    /// Leaves out short tracks and instrumental versions after `queue`, unless that kind was just playing.
    fn junk_filter(&self, queue: &[String]) -> engine::junk::Filter {
        self.db().map(|db| engine::junk::Filter::after(&engine::queue_tail(db, queue, JUNK_CONTEXT))).unwrap_or_default()
    }

    fn server_songs(&self, queue: &[Taken], limit: usize, leave_out: impl Fn(&Song) -> bool) -> Vec<Song> {
        let queued: HashSet<&str> = queue.iter().map(|t| t.id.as_str()).collect();
        let queued_versions: HashSet<&str> = queue.iter().map(|t| t.version.as_str()).collect();
        let mut picked_ids: HashSet<&str> = HashSet::new();
        let mut picked_versions: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        let longest = self.answers.iter().map(Vec::len).max().unwrap_or(0);
        'rounds: for k in 0..longest {
            for list in &self.answers {
                if out.len() >= limit {
                    break 'rounds;
                }
                let Some(song) = list.get(k) else { continue };
                let id = song.id.as_str();
                if leave_out(song) {
                    continue;
                }
                if self.here.gone.contains(id) || queued.contains(id) || picked_ids.contains(id) {
                    continue;
                }
                let version = song_version(song);
                if self.here.gone_versions.contains(&version) || queued_versions.contains(version.as_str()) || picked_versions.contains(&version) {
                    continue;
                }
                picked_ids.insert(id);
                picked_versions.insert(version);
                out.push(song.clone());
            }
        }
        out
    }
}

/// each id once, at its last place.
fn last_places(ids: impl DoubleEndedIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out: Vec<String> = ids.rev().filter(|id| seen.insert(id.clone())).collect();
    out.reverse();
    out
}

pub fn stale_after(events: &[engine::playlog::PlayEvent], seeds: &[String], refreshed: bool) -> bool {
    use engine::playlog::Origin;
    let from = if refreshed {
        0
    } else {
        let Some(lead) = seeds.first() else { return false };
        match events.iter().rposition(|e| e.song_id == *lead) {
            Some(i) => i + 1,
            None => return false,
        }
    };
    events[from..].iter().any(|e| e.origin == Origin::User && e.heard() && !seeds.contains(&e.song_id))
}

#[derive(Clone, Debug, Default)]
pub struct Answers {
    /// the server's similar songs per seed, asked only when the outside services are off or gave nothing.
    pub similar: Vec<Vec<Song>>,
    pub neighbors: Option<engine::plan::Neighbors>,
    /// what Spotify names after the lead, as library songs: the connected account's Autoplay, else the song radio.
    pub spotify: Vec<Song>,
    /// the same for the anchor before the lead: a radio kept, or asked when the lead's songs came up short.
    pub previous: Vec<Song>,
    /// whether the outside services were on for this ask, so neighbors come from Spotify and not the server.
    pub outside: bool,
    /// the connected account's Autoplay answered, so asking again brings other songs.
    pub goes_on: bool,
    /// it read all it may and still found too few new songs.
    pub spent: bool,
    /// the Spotify ids of the library songs it named.
    pub tracks: HashMap<String, String>,
    /// the Spotify ids it named that the library doesn't have.
    pub lacking: Vec<String>,
}

#[derive(Clone)]
pub struct Externals<'a> {
    pub deezer: &'a crate::deezer::Deezer,
    pub spotify: Option<Arc<SpotifyLibrary>>,
}

impl Externals<'static> {
    pub fn shared() -> Self {
        Self { deezer: crate::deezer::Deezer::shared(), spotify: spotify_src::anonymous() }
    }
}

/// the answers for `seeds` with given outside services and no wait before them, never through an account (the radios,
/// the app's own lists). read-only on the server. needs a Tokio runtime.
pub async fn fetch_answers_with(client: &Client, db: &Library, ext: Externals<'_>, seeds: &[String], mode: AutoplayMode) -> Answers {
    answer(client, db, ext, None, &Ask::of(seeds, mode, std::time::Duration::ZERO)).await
}

/// whether recommendations may ask Spotify and Deezer now.
fn outside_on(client: &Client, db: &Library) -> bool {
    spotify_src::on(db, client.is_offline())
}

/// what Autoplay asked for. the outside services wait first and are then asked only if the ask's seeds are still the
/// context's. in the Navia mode: Spotify's similar artists, and for the lead the connected `account`'s own Autoplay,
/// else the song radio. when that leaves the list short, the same for the previous anchor. the server's similar songs
/// only when the outside services are off or none gave anything, and only for so long.
pub async fn answer(client: &Client, db: &Library, ext: Externals<'_>, account: Option<Arc<SpotifyLibrary>>, ask: &Ask) -> Answers {
    let seeds = &ask.seeds;
    if ask.mode == AutoplayMode::Server {
        return Answers { similar: fetch_count(client, seeds, PER_SEED).await, ..Default::default() };
    }
    if !outside_on(client, db) {
        return Answers { similar: server_similar(client, db, seeds).await, ..Default::default() };
    }
    if !ask.wait.is_zero() {
        tokio::time::sleep(ask.wait).await;
        if !db.engine_shared().is_current(seeds) {
            return Answers { similar: vec![Vec::new(); seeds.len()], outside: true, ..Default::default() };
        }
    }
    let seed_songs: Vec<Song> = seeds.iter().filter_map(|id| db.song(id).ok().flatten()).collect();
    let (owned, asked_for) = (seeds.to_vec(), ask.wait.is_zero());
    let wanted: Wanted = Arc::new(move |db: &Library| asked_for || db.engine_shared().is_current(&owned));
    let lead = async {
        if let (Some(reader), Some(lead)) = (&account, seed_songs.first())
            && let Some(found) = account_songs(db, reader, &seed_songs, lead, ask, || wanted(db)).await
        {
            return (found, true);
        }
        let songs = spotify_answer(db, ext.spotify.clone(), seed_songs.first().cloned(), wanted.clone()).await;
        (spotify_src::Station { songs, ..Default::default() }, false)
    };
    let ((mut station, goes_on), neighbors) = tokio::join!(lead, neighbor_answer(db, &ext, &seed_songs, wanted.clone()));
    let mut previous = Vec::new();
    if let Some(song) = seed_songs.get(1) {
        let short = || short_of_songs(db, &seed_songs, &station.songs, &neighbors, ask, true);
        if !goes_on {
            previous = previous_radio(db, &ext, song, short, wanted).await;
        } else if let Some(reader) = account.as_ref().filter(|_| short()) {
            let left_out: Vec<String> = ask.left_out.iter().chain(station.named()).cloned().collect();
            if let Some(more) = spotify_src::station(db, reader, song, &left_out, 1, tokio::time::Instant::now() + spotify_src::TIMEOUT, |_| false).await {
                previous = more.songs.clone();
                station.lacking.extend(more.lacking);
                station.tracks.extend(more.tracks);
            }
        }
    }
    let gave = !station.songs.is_empty() || !neighbors.related.is_empty();
    let similar = if gave { vec![Vec::new(); seeds.len()] } else { server_similar(client, db, seeds).await };
    Answers { similar, neighbors: Some(neighbors), spotify: station.songs, previous, outside: true, goes_on, spent: station.spent, tracks: station.tracks, lacking: station.lacking }
}

/// the account's Autoplay after `lead`: songs not suggested before, and when too few of them fit, the earlier ones that
/// do, which it named once and leaves out since.
async fn account_songs(db: &Library, reader: &SpotifyLibrary, seed_songs: &[Song], lead: &Song, ask: &Ask, wanted: impl Fn() -> bool) -> Option<spotify_src::Station> {
    let _turn = reader.take_turn(wanted).await?;
    let deadline = tokio::time::Instant::now() + spotify_src::TIMEOUT;
    let near = || kept_neighbors(db, seed_songs);
    let mut found = spotify_src::station(db, reader, lead, &ask.left_out, spotify_src::STATION_PAGES, deadline, |songs| short_of_songs(db, seed_songs, songs, &near(), ask, false)).await?;
    found.spent = short_of_songs(db, seed_songs, &found.songs, &near(), ask, false);
    if found.spent && !ask.earlier.is_empty() {
        let left_out: Vec<String> = ask.left_out_here.iter().chain(found.named()).cloned().collect();
        let short = |songs: &[Song]| short_of_songs(db, seed_songs, &[&found.songs, songs].concat(), &near(), ask, true);
        if let Some(before) = spotify_src::station(db, reader, lead, &left_out, spotify_src::EARLIER_PAGES, deadline, short).await {
            found.songs.extend(before.songs);
            found.tracks.extend(before.tracks);
            found.lacking.extend(before.lacking);
        }
    }
    Some(found)
}

/// whether `songs` for the lead and the listener's own sources are too few for a list, counting the ones suggested before
/// only `with_earlier`.
fn short_of_songs(db: &Library, seed_songs: &[Song], songs: &[Song], neighbors: &engine::plan::Neighbors, ask: &Ask, with_earlier: bool) -> bool {
    let inputs = engine::plan::Inputs { anchors: seed_songs, similar: &[], neighbors: Some(neighbors), spotify: songs, previous: &[], outside: true, turn: 0, earlier: Some(&ask.earlier) };
    engine::plan::short_of_fitting(db, &inputs, &|s, v| ask.had.contains(&s.id) || !with_earlier && ask.earlier.contains_key(v))
}

/// the seeds' similar artists as far as they're kept, so counting songs waits for nothing.
fn kept_neighbors(db: &Library, seed_songs: &[Song]) -> engine::plan::Neighbors {
    let related = seed_songs.iter().map(|s| (crate::recommend::artist_key(s), spotify_src::kept_near(db, main_artist(s)))).filter(|(_, near)| !near.is_empty()).collect();
    engine::plan::Neighbors { related, ..Default::default() }
}

/// the song radio of the anchor before the lead: kept, else asked only when the list is `short`. the plan uses it only
/// while short.
async fn previous_radio(db: &Library, ext: &Externals<'_>, previous: &Song, short: impl Fn() -> bool, wanted: Wanted) -> Vec<Song> {
    if let Some(ids) = spotify_src::kept(db, &previous.id) {
        return ids.iter().filter_map(|id| db.song(id).ok().flatten()).collect();
    }
    if !short() {
        return Vec::new();
    }
    spotify_answer(db, ext.spotify.clone(), Some(previous.clone()), wanted).await
}

/// the server's cleaned similar songs, each seed's empty once [`engine::SERVER_TIMEOUT`] passes.
async fn server_similar(client: &Client, db: &Library, seeds: &[String]) -> Vec<Vec<Song>> {
    tokio::time::timeout(engine::SERVER_TIMEOUT, engine::server_src::similar(client, db, seeds, engine::plan::SIMILAR_ASK)).await.unwrap_or_else(|_| vec![Vec::new(); seeds.len()])
}

/// whether an outside answer is still wanted, asked before each request waits for its turn.
pub type Wanted = Arc<dyn Fn(&Library) -> bool + Send + Sync>;

/// Spotify's similar artists for the seeds' artists, with Deezer's popular order of the seeds' and the closest
/// neighbors' songs.
pub async fn neighbor_answer(db: &Library, ext: &Externals<'_>, seed_songs: &[Song], wanted: Wanted) -> engine::plan::Neighbors {
    let deadline = tokio::time::Instant::now() + engine::EXTERNAL_TIMEOUT;
    let mut artists: Vec<(String, String)> = Vec::new();
    for s in seed_songs {
        let (artist, name) = (crate::recommend::artist_key(s), main_artist(s).to_string());
        if !artist.is_empty() && !name.trim().is_empty() && !artists.iter().any(|(a, _)| *a == artist) {
            artists.push((artist, name));
        }
    }
    let lists = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (owned_db, reader, asked, into) = (db.clone(), ext.spotify.clone(), artists.clone(), lists.clone());
    // spawned, so an ask that started finishes and is kept even after the context moved on. the artists answered by the
    // deadline count.
    let task = tokio::spawn(async move {
        for (artist, name) in asked {
            let similar = spotify_src::similar_to(&owned_db, reader.as_deref(), &name, || wanted(&owned_db)).await;
            into.lock().unwrap().push((artist, similar));
        }
    });
    let _ = tokio::time::timeout_at(deadline, task).await;
    let lists = std::mem::take(&mut *lists.lock().unwrap());
    let mut found = engine::plan::Neighbors::default();
    for (artist, list) in lists {
        let near: Vec<String> = spotify_src::in_library(db, &list);
        if !near.is_empty() {
            found.related.insert(artist, near);
        }
    }
    let near = engine::plan::neighbors(Some(db), seed_songs, Some(&found), true);
    let mut names: Vec<String> = artists.into_iter().map(|(_, name)| name).collect();
    for (artist, _) in near.into_iter().take(engine::deezer_src::TOP_ARTISTS) {
        if let Some(a) = db.artist(&artist).ok().flatten() {
            names.push(a.name);
        }
    }
    found.popular = engine::deezer_src::top_places(db, ext.deezer, &names, deadline).await;
    found
}

async fn spotify_answer(db: &Library, reader: Option<Arc<SpotifyLibrary>>, lead: Option<Song>, wanted: Wanted) -> Vec<Song> {
    let (Some(reader), Some(lead)) = (reader, lead) else { return Vec::new() };
    let db = db.clone();
    // spawned, so an ask that started finishes and is kept even after the context moved on
    let task = tokio::spawn(async move { spotify_src::radio(&db, &reader, &lead, || wanted(&db)).await });
    tokio::time::timeout(spotify_src::TIMEOUT, task).await.ok().and_then(Result::ok).unwrap_or_default()
}

/// fetches the anchors' radios, Spotify's similar artists and Deezer's popular order ahead into the library's cache,
/// newest first, after [`engine::SETTLE`], while they're still the context's. nothing is planned. with an `account` its
/// Autoplay takes the radios' place and isn't kept, so only the songs' Spotify ids are.
pub async fn prefetch(client: &Client, db: &Library, ext: Externals<'_>, account: bool, seeds: &[String]) {
    if !outside_on(client, db) {
        return;
    }
    tokio::time::sleep(engine::SETTLE).await;
    if !db.engine_shared().is_current(seeds) {
        return;
    }
    let seed_songs: Vec<Song> = seeds.iter().filter_map(|id| db.song(id).ok().flatten()).collect();
    let owned = seeds.to_vec();
    let wanted: Wanted = Arc::new(move |db: &Library| db.engine_shared().is_current(&owned));
    let neighbors = neighbor_answer(db, &ext, &seed_songs, wanted.clone());
    let radios = async {
        for seed in &seed_songs {
            if account {
                if let Some(reader) = ext.spotify.as_deref().filter(|_| wanted(db)) {
                    spotify_src::track_id(db, reader, seed).await;
                }
                continue;
            }
            spotify_answer(db, ext.spotify.clone(), Some(seed.clone()), wanted.clone()).await;
        }
    };
    let _ = tokio::join!(neighbors, radios);
}

/// The BPM of an untagged song from Deezer, when the gate is open. Kept for good.
pub async fn look_up_bpm(db: &Library, song_id: &str) -> Option<u32> {
    let song = db.song(song_id).ok().flatten()?;
    if song.bpm.is_some_and(|b| b > 0) || !crate::deezer::gate(db).is_open() {
        return None;
    }
    engine::deezer_src::bpm(db, crate::deezer::Deezer::shared(), &song).await
}

/// Asks the server for songs similar to each seed, all at once.
/// A seed the server can't answer gets an empty list.
pub async fn fetch(client: &Client, seeds: &[String]) -> Vec<Vec<Song>> {
    fetch_count(client, seeds, PER_SEED).await
}

/// [`fetch`] with `count` songs asked for per seed.
pub async fn fetch_count(client: &Client, seeds: &[String], count: u32) -> Vec<Vec<Song>> {
    let mut set = tokio::task::JoinSet::new();
    for (i, seed) in seeds.iter().enumerate() {
        let (client, seed) = (client.clone(), seed.clone());
        set.spawn(async move { (i, client.similar_songs2(&seed, count).await.unwrap_or_default()) });
    }
    let mut answers = vec![Vec::new(); seeds.len()];
    while let Some(done) = set.join_next().await {
        if let Ok((i, songs)) = done {
            answers[i] = songs;
        }
    }
    answers
}

/// How many songs a radio from one song queues in the Navia mode.
pub const RADIO_LEN: usize = 50;

/// A radio from one song, queued after it by Start Song Radio.
/// Follows the Autoplay mode, and falls back to the same artists' songs when the server has no similar songs.
pub async fn radio(client: &Client, db: &Library, song_id: &str) -> Vec<Song> {
    radio_with(client, db, Externals::shared(), song_id).await
}

/// [`radio`] with given outside services (tests use fakes).
pub async fn radio_with(client: &Client, db: &Library, ext: Externals<'_>, song_id: &str) -> Vec<Song> {
    let seed = db.song(song_id).ok().flatten().unwrap_or_else(|| Song { id: song_id.to_string(), ..Default::default() });
    let mode = engine::mode(db);
    if mode == AutoplayMode::Navia {
        let mut answers = fetch_answers_with(client, db, ext, std::slice::from_ref(&seed.id), mode).await;
        let songs = navia_radio_songs(db, &seed, answers.clone());
        if answers.outside || !only_near_the_seed(&seed, &songs) || !widen(client, db, &seed, &mut answers).await {
            return songs;
        }
        return navia_radio_songs(db, &seed, answers);
    }
    let answers = fetch(client, std::slice::from_ref(&seed.id)).await;
    let no = db.not_recommended_filter();
    let similar: Vec<Song> = radio_songs(&seed, &answers).into_iter().filter(|s| !no.blocks(s)).collect();
    if !similar.is_empty() {
        return similar;
    }
    radio_songs(&seed, &[shuffled_same_artist_songs(db, &seed)]).into_iter().filter(|s| !no.blocks(s)).collect()
}

fn only_near_the_seed(seed: &Song, songs: &[Song]) -> bool {
    let own = crate::recommend::artist_key(seed);
    songs.iter().filter(|s| crate::recommend::artist_key(s) != own).count() < engine::plan::QUALIFY_MIN
}

async fn widen(client: &Client, db: &Library, seed: &Song, answers: &mut Answers) -> bool {
    let day = crate::library::taste::local_day(crate::library::taste::now_unix());
    let mut artists: Vec<&str> = seed.artists.iter().map(|a| a.id.as_str()).chain(seed.artist_id.as_deref()).filter(|id| !id.is_empty()).collect();
    artists.dedup();
    let mut found = false;
    for id in artists {
        if db.similar_for_day(id, day).ok().flatten().is_none() {
            found |= crate::similar_artists::artist_page_info(client, db, id).await.is_some_and(|info| !info.similar_artist.is_empty());
        }
    }
    if answers.similar.first().is_some_and(Vec::is_empty) {
        let (first, second) = tokio::join!(client.similar_songs2(&seed.id, engine::plan::SIMILAR_ASK), client.similar_songs2(&seed.id, engine::plan::SIMILAR_ASK));
        if let (Ok(first), Ok(second)) = (first, second) {
            let head = engine::server_src::stable_head(&first, &second);
            if !head.is_empty() {
                db.engine_shared().keep_cleaned(&seed.id, head.clone());
                answers.similar[0] = head;
                found = true;
            }
        }
    }
    found
}

pub fn navia_radio_songs(db: &Library, seed: &Song, answers: Answers) -> Vec<Song> {
    let seeds = vec![seed.id.clone()];
    let mut navia = engine::Navia::default();
    navia.set_context(None, seeds.clone());
    navia.finish(seeds.clone(), answers);
    let ids: HashSet<String> = HashSet::from([seed.id.clone()]);
    let versions: HashSet<String> = HashSet::from([song_version(seed)]);
    let junk = engine::junk::Filter::after(std::slice::from_ref(seed));
    let skip = engine::Skip { ids: vec![&ids], versions: vec![&versions], junk, earlier: None, turn: crate::queue_order::random_seed() };
    navia.songs(Some(db), &seeds, &skip, RADIO_LEN)
}

fn shuffled_same_artist_songs(db: &Library, seed: &Song) -> Vec<Song> {
    let own = same_artist_songs(db, seed);
    crate::queue_order::apply_order(&own, &crate::queue_order::shuffled_order(own.len(), None, crate::queue_order::random_seed()))
}

/// Up to [`PER_SEED`] radio songs from the server's answers, without `seed`, its versions or repeats.
pub fn radio_songs(seed: &Song, answers: &[Vec<Song>]) -> Vec<Song> {
    let mut picker = Autoplay::new();
    picker.heard(seed);
    picker.answers = answers.to_vec();
    picker.songs(&[], PER_SEED as usize)
}

/// Songs on the albums of the seed's artists, from the library.
fn same_artist_songs(db: &Library, seed: &Song) -> Vec<Song> {
    let mut artists: Vec<&str> = seed.artists.iter().map(|a| a.id.as_str()).chain(seed.artist_id.as_deref()).filter(|id| !id.is_empty()).collect();
    artists.dedup();
    let mut rows: Vec<u32> = Vec::new();
    for id in artists {
        for row in db.artist_album_rowids(id).unwrap_or_default() {
            if !rows.contains(&row) {
                rows.push(row);
            }
        }
    }
    db.songs_by_rowid(&rows).unwrap_or_default().into_iter().map(|(_, s)| s).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ArtistRef;

    fn song(id: &str, title: &str, artist: &str) -> Song {
        Song { id: id.into(), title: title.into(), artist: Some(artist.into()), artists: vec![ArtistRef { id: format!("ar-{artist}"), name: artist.into() }], ..Default::default() }
    }

    fn ids(songs: &[Song]) -> Vec<&str> {
        songs.iter().map(|s| s.id.as_str()).collect()
    }

    fn answered(answers: Vec<Vec<Song>>) -> Autoplay {
        let mut a = Autoplay::new();
        a.set_chosen(["s1", "s2", "s3"].into_iter());
        let seeds = a.wanted_fetch().unwrap();
        a.begin_fetch(&seeds);
        a.finish_fetch(seeds, answers);
        a
    }

    #[test]
    fn seeds_are_the_last_three_choices_newest_first() {
        let mut a = Autoplay::new();
        a.set_chosen(["a", "b", "c", "d", "d"].into_iter());
        assert_eq!(a.seeds(), ["d", "c", "b"]);
        a.set_chosen(["a"].into_iter());
        assert_eq!(a.seeds(), ["a"]);
    }

    #[test]
    fn asks_once_per_set_of_seeds() {
        let mut a = Autoplay::new();
        assert_eq!(a.wanted_fetch(), None, "nothing chosen, nothing to ask");
        a.set_chosen(["a", "b"].into_iter());
        let seeds = a.wanted_fetch().unwrap();
        assert_eq!(seeds, ["b", "a"]);
        a.begin_fetch(&seeds);
        assert!(a.fetching());
        assert_eq!(a.wanted_fetch(), None, "already asking");
        a.finish_fetch(seeds, vec![vec![], vec![]]);
        assert!(!a.fetching());
        assert_eq!(a.wanted_fetch(), None, "answered");
        a.set_chosen(["a", "b", "c"].into_iter());
        assert_eq!(a.wanted_fetch().unwrap(), ["c", "b", "a"]);
    }

    #[test]
    fn takes_turns_between_seeds_in_the_servers_order() {
        let mut a = answered(vec![
            vec![song("x1", "One", "X"), song("x2", "Two", "X")],
            vec![song("y1", "Uno", "Y")],
            vec![song("z1", "Eins", "Z"), song("z2", "Zwei", "Z"), song("z3", "Drei", "Z")],
        ]);
        assert_eq!(ids(&a.songs(&[], 10)), ["x1", "y1", "z1", "x2", "z2", "z3"]);
        assert_eq!(ids(&a.songs(&[], 2)), ["x1", "y1"]);
    }

    #[test]
    fn skips_heard_queued_removed_and_their_other_versions() {
        let mut a = answered(vec![vec![
            song("1", "Heard", "A"),
            song("2", "Heard (Live)", "A"),
            song("3", "Queued", "A"),
            song("4", "Queued - Radio Edit", "A"),
            song("5", "Removed", "A"),
            song("6", "removed  [2011 Remaster]", "A"),
            song("7", "Keep", "A"),
            song("8", "Keep", "A"),
            song("9", "Keep", "B"),
        ]]);
        a.heard(&song("h", "Heard", "A"));
        a.remove(&song("5", "Removed", "A"));
        let queue = [Taken::of(&song("q", "Queued", "A"))];
        // "Keep" by A twice is one song, but by B it's another.
        assert_eq!(ids(&a.songs(&queue, 10)), ["7", "9"]);
    }

    #[test]
    fn a_song_that_played_drops_out_and_the_next_comes_in() {
        const TEN: usize = 10;
        let mut a = answered(vec![(1..=12).map(|i| song(&format!("s{i}"), &format!("Song {i}"), "A")).collect()]);
        assert_eq!(a.songs(&[], TEN).len(), TEN);
        let first = a.songs(&[], 1).remove(0);
        a.heard(&first);
        let shown = a.songs(&[], TEN);
        assert_eq!(shown[0].id, "s2");
        assert_eq!(shown.last().unwrap().id, "s11");
    }

    #[test]
    fn radio_skips_the_song_and_its_versions_in_the_servers_order() {
        let seed = song("seed", "Dreams", "Fleetwood Mac");
        let answer = vec![
            song("seed", "Dreams", "Fleetwood Mac"),
            song("a", "Landslide", "Fleetwood Mac"),
            song("live", "Dreams (Live)", "Fleetwood Mac"),
            song("b", "Linger", "The Cranberries"),
            song("a", "Landslide", "Fleetwood Mac"),
            song("c", "Dreams", "The Cranberries"),
        ];
        assert_eq!(ids(&radio_songs(&seed, &[answer])), ["a", "b", "c"]);
    }

    #[test]
    fn radio_is_capped_and_empty_without_an_answer() {
        let seed = song("seed", "Seed", "A");
        let many: Vec<Song> = (0..100).map(|i| song(&format!("s{i}"), &format!("Song {i}"), "B")).collect();
        let picked = radio_songs(&seed, &[many]);
        assert_eq!(picked.len(), PER_SEED as usize);
        assert_eq!(picked[0].id, "s0");
        assert!(radio_songs(&seed, &[vec![]]).is_empty());
        assert!(radio_songs(&seed, &[vec![seed.clone()]]).is_empty(), "only the song itself is no radio");
    }

    #[test]
    fn radio_falls_back_to_the_same_artists_songs() {
        use crate::client::{Album, MusicFolder};
        use crate::library::LibraryConfig;
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cur = lib.begin_sync("1", None, false).unwrap();
        let album = |id: &str, artist: &str| Album { id: id.into(), name: id.into(), artist: Some(artist.into()), artist_id: Some(format!("ar-{artist}")), ..Default::default() };
        lib.apply_albums("1", &cur, 3, &[album("al1", "A"), album("al2", "A"), album("al3", "B")]).unwrap();
        let on = |mut s: Song, album: &str| {
            s.album_id = Some(album.into());
            s
        };
        lib.apply_songs("1", &cur, 5, &[
            on(song("seed", "Seed", "A"), "al1"),
            on(song("a1", "One", "A"), "al1"),
            on(song("v", "Seed (Live)", "A"), "al2"),
            on(song("a2", "Two", "A"), "al2"),
            on(song("b1", "Other", "B"), "al3"),
        ]).unwrap();
        let seed = lib.song("seed").unwrap().unwrap();
        let mut got: Vec<String> = radio_songs(&seed, &[same_artist_songs(&lib, &seed)]).into_iter().map(|s| s.id).collect();
        got.sort();
        assert_eq!(got, ["a1", "a2"], "the artist's other songs, not the song, its live version or another artist");
    }

    fn attached(mode: Option<AutoplayMode>) -> (tempfile::TempDir, Library, Autoplay) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&crate::library::LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        if let Some(mode) = mode {
            engine::set_mode(&lib, mode).unwrap();
        }
        let mut a = Autoplay::new();
        a.attach(lib.clone());
        (dir, lib, a)
    }

    fn fetched(a: &mut Autoplay, answer: impl Fn(&str) -> Vec<Song>) {
        let seeds = a.wanted_fetch().expect("seeds to ask about");
        a.begin_fetch(&seeds);
        assert_eq!(a.wanted_fetch(), None, "already asking");
        let answers = seeds.iter().map(|s| answer(s)).collect();
        a.finish_fetch(seeds, answers);
    }

    #[test]
    fn navia_is_the_default_and_server_mode_is_unchanged() {
        let (_d, _lib, a) = attached(None);
        assert_eq!(a.mode(), AutoplayMode::Navia);
        assert_eq!(a.per_seed(), engine::plan::SIMILAR_ASK);
        assert_eq!(Autoplay::new().mode(), AutoplayMode::Server, "without a library there's no engine");
        let (_d, _lib, mut a) = attached(Some(AutoplayMode::Server));
        assert_eq!(a.per_seed(), PER_SEED);
        a.set_chosen(["s1", "s2", "s3"].into_iter());
        fetched(&mut a, |seed| match seed {
            "s3" => vec![song("x1", "One", "X"), song("x2", "Two", "X")],
            "s2" => vec![song("y1", "Uno", "Y")],
            _ => vec![song("z1", "Eins", "Z"), song("z2", "Zwei", "Z"), song("z3", "Drei", "Z")],
        });
        assert_eq!(ids(&a.songs(&[], 10)), ["x1", "y1", "z1", "x2", "z2", "z3"], "the server's order, taking turns");
    }

    #[test]
    fn switching_modes_drops_the_other_modes_answers() {
        let (_d, lib, mut a) = attached(None);
        a.set_chosen(["s1"].into_iter());
        fetched(&mut a, |_| vec![song("x1", "One", "X")]);
        assert_eq!(ids(&a.songs(&[], 10)), ["x1"]);
        engine::set_mode(&lib, AutoplayMode::Server).unwrap();
        a.set_chosen(["s1"].into_iter());
        assert_eq!(a.wanted_fetch().unwrap(), ["s1"], "asked again, for the Server mode");
        assert!(a.songs(&[], 10).is_empty());
    }

    #[test]
    fn navia_plans_once_sealed_and_only_walks_it() {
        const TEN: usize = 10;
        let (_d, _lib, mut a) = attached(None);
        a.set_chosen(["s1", "s2"].into_iter());
        assert_eq!(a.seeds(), ["s2", "s1"], "the last songs of the started list anchor it");
        let context = a.context_id();
        // Both anchors name "both" late, and one artist fills the top of s2's answer.
        fetched(&mut a, |seed| {
            let mut answer: Vec<Song> = Vec::new();
            if seed == "s2" {
                answer.extend((0..8).map(|i| song(&format!("m{i}"), &format!("Many {i}"), "M")));
            }
            answer.extend((0..40).map(|i| song(&format!("{seed}-{i}"), &format!("{seed} song {i}"), &format!("{seed}-artist{i}"))));
            answer.insert(30, song("both", "Both", "B"));
            answer
        });
        let shown = a.songs(&[], TEN);
        assert_eq!(shown.len(), TEN);
        assert!(a.navia.sealed());
        let artists: Vec<&str> = shown.iter().map(main_artist).collect();
        for (i, artist) in artists.iter().enumerate() {
            assert!(!artists[i.saturating_sub(engine::sequence::ARTIST_GAP)..i].contains(artist), "{artists:?}");
        }
        assert!(artists.iter().filter(|a| **a == "M").count() <= 2, "{artists:?}");
        // The offer stays while it shows. Heard songs move the rest up and removed ones leave no gap.
        assert_eq!(ids(&a.songs(&[], TEN)), ids(&shown));
        a.heard(&shown[0]);
        a.remove(&shown[1]);
        let after = a.songs(&[], TEN);
        assert_eq!(ids(&after)[..TEN - 2], ids(&shown)[2..]);
        let plan: Vec<String> = a.navia.planned().map(|s| s.id.clone()).collect();
        assert_eq!(ids(&after)[TEN - 2..], plan.iter().filter(|id| !ids(&shown).contains(&id.as_str())).take(2).map(String::as_str).collect::<Vec<_>>());
        // Agreement lifts a late song, and the same choices keep the context.
        let both = plan.iter().position(|id| id == "both").unwrap();
        let tail = plan.iter().position(|id| id == "s1-29").unwrap();
        assert!(both < tail, "{plan:?}");
        a.set_chosen(["s1", "s2"].into_iter());
        assert_eq!(a.context_id(), context);
        assert!(a.offers(&after[0].id));
    }

    #[test]
    fn plays_never_seed_and_a_session_before_changes_nothing() {
        use engine::playlog::{Ended, Origin, now_ms, record_end, record_start};
        let answer = |seed: &str| (0..30).map(|i| song(&format!("{seed}-{i}"), &format!("{seed} {i}"), &format!("{seed}-artist{i}"))).collect::<Vec<_>>();
        let (_d, _lib, mut alone) = attached(None);
        alone.set_chosen(["new"].into_iter());
        fetched(&mut alone, answer);
        let first = ids(&alone.songs(&[], 50)).into_iter().map(str::to_string).collect::<Vec<_>>();
        // The same song after an unrelated session of finished songs.
        let (_d2, lib, mut after) = attached(None);
        for (i, id) in ["u1", "u2", "u3", "u4", "u5"].into_iter().enumerate() {
            let row = record_start(&lib, id, Some(200_000), Origin::User, now_ms() - 900_000 + i as i64 * 1000).unwrap();
            record_end(&lib, row, 200_000, Ended::Finished, false, now_ms() - 800_000 + i as i64 * 1000).unwrap();
        }
        after.set_chosen(["u1", "u2", "u3", "u4", "u5"].into_iter());
        after.set_chosen(["new"].into_iter());
        assert_eq!(after.seeds(), ["new"]);
        fetched(&mut after, answer);
        assert_eq!(ids(&after.songs(&[], 50)), first.iter().map(String::as_str).collect::<Vec<_>>());
    }

    #[test]
    fn starting_something_new_drops_the_last_contexts_offer_in_both_modes() {
        const TEN: usize = 10;
        use engine::playlog::{Ended, Origin, now_ms, record_end, record_start};
        for mode in [AutoplayMode::Navia, AutoplayMode::Server] {
            let (_d, lib, mut a) = attached(Some(mode));
            // A plays alone and is listened through, then Autoplay offers X with "Woman Like Me" in it.
            let row = record_start(&lib, "a", Some(200_000), Origin::User, now_ms() - 250_000).unwrap();
            a.set_chosen(["a"].into_iter());
            let answer = |seed: &str| -> Vec<Song> {
                let mut list: Vec<Song> = (0..20).map(|i| song(&format!("{seed}-{i}"), &format!("{seed} {i}"), &format!("{seed}-artist{i}"))).collect();
                if seed == "a" {
                    list.insert(0, song("wlm", "Woman Like Me", "Adele"));
                }
                list
            };
            fetched(&mut a, answer);
            let x = a.songs(&[], 50);
            assert!(x.iter().any(|s| s.id == "wlm"), "{mode:?}");
            record_end(&lib, row, 200_000, Ended::Finished, false, now_ms() - 50_000).unwrap();
            // The listener starts B, and nothing of A's offer shows while B is asked about...
            a.set_chosen(["b"].into_iter());
            assert!(a.songs(&[], TEN).is_empty(), "{mode:?}: the old offer stays up");
            // ...and only B's once answered, since A no longer seeds.
            if mode == AutoplayMode::Navia {
                assert_eq!(a.seeds(), ["b"], "B anchors it; A is gone");
                assert!(!a.offers("wlm"), "a pick of A's is never handed over now");
            }
            fetched(&mut a, answer);
            let offer = a.songs(&[], TEN);
            assert_eq!(offer.len(), TEN, "{mode:?}");
            assert!(offer.iter().all(|s| s.id.starts_with("b-")), "{mode:?}: {:?}", ids(&offer));
        }
    }

    #[test]
    fn both_modes_leave_out_short_tracks_and_instrumentals() {
        let answer = |_: &str| {
            let mut short = song("short", "Intro", "S");
            short.duration = Some(20);
            let mut out = vec![song("inst", "Hit (Instrumental)", "I"), short, song("kar", "Hit [Karaoke Version]", "K")];
            out.extend((0..5).map(|i| song(&format!("ok{i}"), &format!("Song {i}"), &format!("A{i}"))));
            out
        };
        for mode in [AutoplayMode::Server, AutoplayMode::Navia] {
            let (_d, _lib, mut a) = attached(Some(mode));
            a.set_chosen(["s1"].into_iter());
            fetched(&mut a, answer);
            let mut got = ids(&a.songs(&[], 10)).into_iter().map(str::to_string).collect::<Vec<_>>();
            got.sort();
            assert_eq!(got, ["ok0", "ok1", "ok2", "ok3", "ok4"], "{mode:?}");
        }
        // Song radio without a library is unchanged.
        let seed = song("seed", "Seed", "Z");
        assert_eq!(radio_songs(&seed, &[answer("")]).len(), 8);
    }

    /// What an app does with the queue model, setting the context's key and anchors.
    fn context_from(a: &mut Autoplay, q: &crate::play_queue::PlayQueue<String>) {
        let anchors = q.anchor_tail(ANCHORS);
        a.set_context(q.id(), q.context(), anchors.iter().map(String::as_str));
    }

    fn taken_of(q: &crate::play_queue::PlayQueue<String>) -> Vec<Taken> {
        q.songs().into_iter().map(|id| Taken { version: format!("v-{id}"), id }).collect()
    }

    fn plan_answer(seed: &str) -> Vec<Song> {
        (0..80).map(|i| song(&format!("{seed}-{i}"), &format!("{seed} song {i}"), &format!("{seed}-artist{i}"))).collect()
    }

    #[test]
    fn an_autoplay_song_that_plays_never_starts_a_context() {
        use crate::play_queue::PlayQueue;
        for mode in [AutoplayMode::Navia, AutoplayMode::Server] {
            let (_d, _lib, mut a) = attached(Some(mode));
            let mut q: PlayQueue<String> = PlayQueue::new();
            q.start(vec!["own".to_string()], 0, false);
            context_from(&mut a, &q);
            assert!(!a.ready(), "{mode:?}: asked first");
            fetched(&mut a, plan_answer);
            assert!(a.ready(), "{mode:?}");
            let context = a.context_id();
            let plan = a.songs(&taken_of(&q), SHOWN);
            assert_eq!(plan.len(), SHOWN, "{mode:?}");
            // Autoplay's first song is handed over, then starts by a skip or the song's end.
            q.hand_over(plan[0].id.clone());
            q.track_changed(1, None);
            a.heard(&plan[0]);
            context_from(&mut a, &q);
            assert_eq!(q.anchor_tail(ANCHORS), ["own"], "{mode:?}: Autoplay's song is no anchor");
            assert_eq!(a.context_id(), context, "{mode:?}");
            assert_eq!(a.wanted_fetch(), None, "{mode:?}: nothing asked again");
            assert!(a.ready(), "{mode:?}");
            let after = a.songs(&taken_of(&q), SHOWN);
            assert_eq!(ids(&after)[..SHOWN - 1], ids(&plan)[1..], "{mode:?}: the plan walked, whole");
            assert_eq!(after.len(), SHOWN, "{mode:?}: the next of the plan comes in at the end");
            // A song picked from further down plays on its own and the ones above it are dropped.
            let pick = after[3].clone();
            for above in &after[..3] {
                a.remove(above);
            }
            q.play_other(pick.id.clone());
            q.track_changed(2, None);
            a.heard(&pick);
            context_from(&mut a, &q);
            assert_eq!(a.context_id(), context, "{mode:?}: a direct pick keeps the context");
            let rest = a.songs(&taken_of(&q), SHOWN);
            assert_eq!(ids(&rest)[..SHOWN - 4], ids(&after)[4..], "{mode:?}: the plan goes on from the pick");
            // A song queued meanwhile is no new context either.
            q.insert(vec!["queued".to_string()], 0, true);
            context_from(&mut a, &q);
            assert_eq!(a.context_id(), context, "{mode:?}");
            assert_eq!(ids(&a.songs(&taken_of(&q), SHOWN)), ids(&rest), "{mode:?}");
            // Starting something makes a new context with nothing of the old offer.
            q.start(vec!["other".to_string()], 0, false);
            context_from(&mut a, &q);
            assert!(!a.ready(), "{mode:?}");
            assert!(!a.offers(&rest[0].id), "{mode:?}");
            if mode == AutoplayMode::Navia {
                assert_ne!(a.context_id(), context);
            }
            assert_eq!(a.seeds(), ["other"], "{mode:?}");
        }
    }

    fn event(id: i64, song: &str, heard_ms: Option<u64>, ended: Option<engine::playlog::Ended>, origin: engine::playlog::Origin) -> engine::playlog::PlayEvent {
        engine::playlog::PlayEvent { id, song_id: song.into(), artist_id: None, session: 1, started_ms: id * 1000, ended_ms: None, heard_ms, duration_ms: Some(200_000), ended, origin }
    }

    #[test]
    fn stale_once_a_song_the_list_wasnt_based_on_was_heard() {
        use engine::playlog::{Ended::*, Origin};
        let seeds: Vec<String> = ["l12", "l11", "l10"].map(String::from).to_vec();
        let pick = Origin::Autoplay(AutoplayMode::Navia);
        let heard = |id, song| event(id, song, Some(200_000), Some(Finished), Origin::User);
        let lead_in = vec![heard(1, "l1"), heard(2, "l2"), heard(3, "l10"), heard(4, "l11")];
        assert!(!stale_after(&lead_in, &seeds, false));
        let mut events = lead_in.clone();
        events.push(event(5, "l12", None, None, Origin::User));
        assert!(!stale_after(&events, &seeds, false), "the last song still playing");
        events.push(event(6, "p1", Some(200_000), Some(Finished), pick));
        events.push(event(7, "queued", Some(10_000), Some(Skipped), Origin::User));
        events.push(event(8, "queued2", Some(10_000), Some(Replaced), Origin::User));
        events.push(event(9, "along", Some(200_000), Some(Finished), Origin::Along));
        assert!(!stale_after(&events, &seeds, false));
        let mut late = events.clone();
        late.push(event(10, "queued3", Some(40_000), Some(Skipped), Origin::User));
        assert!(stale_after(&late, &seeds, false));
        events.push(heard(10, "queued3"));
        assert!(stale_after(&events, &seeds, false));
        assert!(!stale_after(&[heard(1, "l12"), heard(2, "l11")], &seeds, false));
        assert!(stale_after(&[heard(1, "x")], &seeds, true));
        assert!(!stale_after(&[heard(1, "l11"), event(2, "p", Some(200_000), Some(Finished), pick)], &seeds, true));
        assert!(!stale_after(&[], &[], false));
    }

    #[test]
    fn refresh_seeds_are_the_song_playing_and_the_last_ones_heard() {
        use engine::playlog::{Ended::*, Origin, refresh_seeds_from};
        let pick = Origin::Autoplay(AutoplayMode::Server);
        let events = vec![
            event(1, "old", Some(200_000), Some(Finished), Origin::User),
            event(2, "p1", Some(200_000), Some(Finished), pick),
            event(3, "skipped", Some(5_000), Some(Skipped), Origin::User),
            event(4, "along", Some(200_000), Some(Finished), Origin::Along),
            event(5, "late", Some(60_000), Some(Replaced), Origin::User),
            event(6, "now", None, None, Origin::User),
        ];
        assert_eq!(refresh_seeds_from(&events, Some("now"), engine::ANCHORS), ["now", "late", "old"], "Autoplay's own picks never seed it");
        assert_eq!(refresh_seeds_from(&events, None, engine::ANCHORS), ["late", "old"]);
        assert_eq!(refresh_seeds_from(&events, Some("late"), 2), ["late", "old"], "no repeats");
        assert!(refresh_seeds_from(&[], None, 3).is_empty());
    }

    #[test]
    fn refresh_starts_a_new_list_from_what_plays_now_in_both_modes() {
        use crate::play_queue::PlayQueue;
        use engine::playlog::{Ended, Origin, record_end, record_start};
        for mode in [AutoplayMode::Navia, AutoplayMode::Server] {
            let (_d, lib, mut a) = attached(Some(mode));
            let mut q: PlayQueue<String> = PlayQueue::new();
            q.start(vec!["own".to_string()], 0, false);
            context_from(&mut a, &q);
            fetched(&mut a, plan_answer);
            let plan = a.songs(&taken_of(&q), SHOWN);
            assert_eq!(a.refreshed_from(), None, "{mode:?}");
            assert_eq!(a.fetch_wait(), engine::SETTLE, "{mode:?}");
            let gone = plan[1].clone();
            a.remove(&gone);
            let t = engine::playlog::now_ms() - 600_000;
            let own = record_start(&lib, "own", Some(200_000), Origin::User, t).unwrap();
            record_end(&lib, own, 200_000, Ended::Finished, false, t + 200_000).unwrap();
            assert!(!a.stale(), "{mode:?}: the list's own song");
            let p0 = record_start(&lib, &plan[0].id, Some(200_000), Origin::Autoplay(mode), t + 200_000).unwrap();
            record_end(&lib, p0, 200_000, Ended::Finished, false, t + 400_000).unwrap();
            assert!(!a.stale(), "{mode:?}: a pick is the list going on");
            let queued = record_start(&lib, "queued", Some(200_000), Origin::User, t + 400_000).unwrap();
            record_end(&lib, queued, 190_000, Ended::Finished, false, t + 590_000).unwrap();
            assert!(a.stale(), "{mode:?}: a song the list wasn't based on");
            record_start(&lib, &plan[2].id, Some(200_000), Origin::Autoplay(mode), t + 590_000).unwrap();

            a.refresh(Some(&plan[2].id));
            assert_eq!(a.seeds()[0], plan[2].id, "{mode:?}");
            let seeds = a.seeds().to_vec();
            assert_eq!(seeds, [plan[2].id.clone(), "queued".into(), "own".into()], "{mode:?}: the pick playing, then the listener's own songs");
            assert_eq!(a.refreshed_from(), Some(plan[2].id.as_str()), "{mode:?}");
            assert_eq!(a.fetch_wait(), std::time::Duration::ZERO, "{mode:?}");
            assert!(!a.stale(), "{mode:?}");
            assert!(!a.ready(), "{mode:?}: asked anew");
            assert!(!a.offers(&plan[3].id), "{mode:?}: nothing of the old offer");
            context_from(&mut a, &q);
            assert_eq!(a.seeds(), seeds.as_slice(), "{mode:?}");
            a.heard(&plan[0]);
            fetched(&mut a, |seed| [vec![gone.clone(), plan[0].clone()], plan_answer(seed)].concat());
            assert!(a.ready(), "{mode:?}");
            let fresh = a.songs(&taken_of(&q), SHOWN);
            assert!(!fresh.is_empty(), "{mode:?}");
            assert!(fresh.iter().all(|s| s.id != gone.id && s.id != plan[0].id), "{mode:?}: removed and heard songs stay out");
            assert!(fresh.iter().any(|s| s.id.starts_with("queued-")), "{mode:?}: from the new seeds");
            a.refresh(Some(&plan[2].id));
            assert!(!a.ready() && a.wanted_fetch().is_some(), "{mode:?}");
            q.start(vec!["other".to_string()], 0, false);
            context_from(&mut a, &q);
            assert_eq!(a.seeds(), ["other"], "{mode:?}");
            assert_eq!(a.refreshed_from(), None, "{mode:?}");
        }
    }

    #[test]
    fn the_first_ask_anchors_on_the_song_playing_and_what_was_heard() {
        use crate::play_queue::PlayQueue;
        use engine::playlog::{Ended, Origin, record_end, record_start};
        for mode in [AutoplayMode::Navia, AutoplayMode::Server] {
            let (_d, lib, mut a) = attached(Some(mode));
            let mut q: PlayQueue<String> = PlayQueue::new();
            q.start(["l1", "l2", "l3", "l4"].map(String::from).to_vec(), 0, false);
            context_from(&mut a, &q);
            assert_eq!(a.seeds()[0], "l4", "{mode:?}: the list's end until the ask");
            let t = engine::playlog::now_ms() - 300_000;
            let heard = record_start(&lib, "l1", Some(200_000), Origin::User, t).unwrap();
            record_end(&lib, heard, 200_000, Ended::Finished, false, t + 200_000).unwrap();
            record_start(&lib, "l2", Some(200_000), Origin::User, t + 200_000).unwrap();
            a.anchor_on_heard(Some("l2"));
            assert_eq!(a.seeds(), ["l2", "l1"], "{mode:?}");
            assert_eq!(a.wanted_fetch(), Some(vec!["l2".to_string(), "l1".to_string()]), "{mode:?}");
            a.anchor_on_heard(Some("l3"));
            assert_eq!(a.seeds(), ["l2", "l1"], "{mode:?}: once per context");
            assert!(!a.stale(), "{mode:?}: still the list's own songs");
        }
    }

    #[test]
    fn a_new_contexts_first_ask_ignores_plays_from_before_it() {
        use crate::play_queue::PlayQueue;
        use engine::playlog::{Ended, Origin, record_end, record_start};
        for mode in [AutoplayMode::Navia, AutoplayMode::Server] {
            let (_d, lib, mut a) = attached(Some(mode));
            let t = engine::playlog::now_ms() - 300_000;
            let heard = record_start(&lib, "earlier", Some(200_000), Origin::User, t).unwrap();
            record_end(&lib, heard, 200_000, Ended::Finished, false, t + 200_000).unwrap();
            let replaced = record_start(&lib, "replaced", Some(200_000), Origin::User, t + 200_000).unwrap();
            record_end(&lib, replaced, 150_000, Ended::Replaced, false, t + 350_000).unwrap();
            let mut q: PlayQueue<String> = PlayQueue::new();
            q.start(vec!["started".to_string()], 0, false);
            context_from(&mut a, &q);
            record_start(&lib, "started", Some(200_000), Origin::User, t + 350_000).unwrap();
            a.anchor_on_heard(Some("started"));
            assert_eq!(a.wanted_fetch(), Some(vec!["started".to_string()]), "{mode:?}");
        }
    }

    #[test]
    fn refresh_without_a_library_seeds_from_the_song_playing() {
        let mut a = Autoplay::new();
        a.set_chosen(["s1", "s2"].into_iter());
        a.refresh(Some("now"));
        assert_eq!(a.seeds(), ["now"]);
        assert!(!a.stale());
        a.refresh(None);
        assert_eq!(a.seeds(), ["now"], "nothing to seed from changes nothing");
    }

    #[test]
    fn random_sessions_keep_the_plan_whole() {
        use crate::play_queue::{Kind, PlayQueue};
        let sessions = std::env::var("NAVIA_AUTOPLAY_FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(40u64);
        for session in 0..sessions {
            let mut rng = session.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5eed;
            let mut next = move |n: u64| {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                rng % n
            };
            let (_d, _lib, mut a) = attached(Some(if session % 4 == 3 { AutoplayMode::Server } else { AutoplayMode::Navia }));
            let mut q: PlayQueue<String> = PlayQueue::new();
            let mut starts = 0;
            let mut fresh = 0;
            // The sealed plan of the context in use, and what left it.
            let mut plan: Vec<String> = Vec::new();
            let mut gone: HashSet<String> = HashSet::new();
            let mut log: Vec<String> = Vec::new();
            for step in 0..120 {
                let started = step == 0 || next(12) == 0;
                if started {
                    starts += 1;
                    let list: Vec<String> = (0..1 + next(3)).map(|i| format!("list{starts}x{i}")).collect();
                    let at = next(list.len() as u64) as usize;
                    q.start(list, at, false);
                    log.push(format!("start {starts} at {at}"));
                } else {
                    let after = q.entries().len() - q.pos() - 1;
                    let tail = q.other_tail();
                    let offer = a.songs(&taken_of(&q), SHOWN);
                    match next(7) {
                        // The next song starts, by a skip or the song's end.
                        0 | 1 if after > 0 => {
                            let left = q.current().is_some_and(|e| e.kind == Kind::Queued).then(|| q.pos());
                            let to = if left.is_some() { q.pos() } else { q.pos() + 1 };
                            q.track_changed(to, left);
                            log.push("next".into());
                        }
                        // A song picked from the offer drops the ones above it.
                        2 if !offer.is_empty() => {
                            let k = next(offer.len().min(6) as u64) as usize;
                            for above in &offer[..k] {
                                a.remove(above);
                                gone.insert(above.id.clone());
                            }
                            q.drop_other_tail();
                            q.play_other(offer[k].id.clone());
                            q.track_changed(q.pos() + 1, None);
                            log.push(format!("pick {k}"));
                        }
                        // One removed from the offer.
                        3 if !offer.is_empty() => {
                            let k = next(offer.len().min(8) as u64) as usize;
                            a.remove(&offer[k]);
                            gone.insert(offer[k].id.clone());
                            log.push(format!("remove {k}"));
                        }
                        // A song queued, or one of the offer dragged into Next in Queue.
                        4 => {
                            fresh += 1;
                            q.insert(vec![format!("queued{fresh}")], 0, true);
                            log.push("queue".into());
                        }
                        5 if tail > 0 => {
                            let edits = q.remove(&[after - 1]);
                            assert!(!edits.is_empty());
                            let id = offer.first().map(|s| s.id.clone());
                            log.push(format!("remove the handed-over song, next {id:?}"));
                        }
                        _ => {}
                    }
                }
                // What the apps do after every change.
                if let Some(cur) = q.current() {
                    let id = cur.song.clone();
                    a.heard_taken(Taken { version: format!("v-{id}"), id: id.clone() });
                    gone.insert(id);
                }
                let before = a.context_id();
                let (was_key, was_ready) = (a.context_key, a.ready());
                context_from(&mut a, &q);
                let ctx = || format!("session {session}, step {step}: {log:?}");
                if started {
                    assert_ne!(a.context_key, was_key, "a start is a new context, {}", ctx());
                    assert!(q.entries()[q.pos() + 1..].iter().all(|e| e.kind != Kind::Other), "no pick of the last context waits, {}", ctx());
                    assert!(!a.ready() || a.wanted_fetch().is_none(), "{}", ctx());
                    fetched(&mut a, plan_answer);
                    plan = a.songs(&[], usize::MAX).into_iter().map(|s| s.id).collect();
                    gone.clear();
                    gone.extend(q.current().map(|e| e.song.clone()));
                } else {
                    assert_eq!(a.context_key, was_key, "only a start is a new context, {}", ctx());
                    assert_eq!(a.context_id(), before, "{}", ctx());
                    assert!(was_ready && a.ready() && a.wanted_fetch().is_none(), "the plan stays sealed, {}", ctx());
                }
                assert!(q.anchor_tail(ANCHORS).iter().all(|s| s.starts_with("list") || s.starts_with("queued")), "Autoplay's songs never anchor, {}", ctx());
                // The offer is the plan in order, minus heard, removed and queued songs.
                let in_queue: HashSet<String> = q.songs().into_iter().collect();
                let want: Vec<&String> = plan.iter().filter(|id| !gone.contains(*id) && !in_queue.contains(*id)).take(SHOWN).collect();
                let offer = a.songs(&taken_of(&q), SHOWN);
                assert_eq!(offer.iter().map(|s| &s.id).collect::<Vec<_>>(), want, "the remaining plan, intact, {}", ctx());
                assert_eq!(offer.len(), SHOWN.min(plan.iter().filter(|id| !gone.contains(*id) && !in_queue.contains(*id)).count()), "{}", ctx());
                // Nothing of the listener's is left, so the first of the offer is handed over.
                if q.entries().len() == q.pos() + 1 && let Some(first) = offer.first() {
                    assert!(a.offers(&first.id));
                    q.hand_over(first.id.clone());
                }
            }
        }
    }

    /// a library holding the songs of `plan_answer(seed)`.
    fn stocked(seed: &str) -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&crate::library::LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[crate::client::MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cursor = lib.begin_sync("1", None, false).unwrap();
        let songs = plan_answer(seed);
        lib.apply_songs("1", &cursor, songs.len() as u32, &songs).unwrap();
        (dir, lib)
    }

    fn started(lib: &Library, queue: u64, seed: &str) -> Autoplay {
        let mut a = Autoplay::new();
        a.attach(lib.clone());
        a.set_context(queue, queue, [seed].into_iter());
        fetched(&mut a, plan_answer);
        a
    }

    #[test]
    fn only_what_was_on_show_or_handed_over_counts_as_suggested_and_the_listeners_plays_never_do() {
        let (_d, lib) = stocked("own");
        let suggested = || engine::offers::suggested(&lib).into_iter().map(|s| s.song_id).collect::<Vec<_>>();
        let mut a = started(&lib, 1, "own");
        let rows = a.songs(&[], SHOWN);
        assert!(suggested().is_empty(), "worked out, never on the screen");
        a.handed_over(&rows[0].id);
        assert_eq!(suggested(), [rows[0].id.clone()]);
        a.on_show();
        a.on_show();
        assert_eq!(suggested(), ids(&rows));
        a.heard(&song("own-70", "own song 70", "own-artist70"));
        assert_eq!(suggested().len(), SHOWN, "the listener's own choice");
        // started again, other songs, and after a relaunch too
        let mut again = started(&lib, 2, "own");
        let next = again.songs(&[], SHOWN);
        assert!(next.len() == SHOWN && next.iter().all(|s| !ids(&rows).contains(&s.id.as_str())), "{:?}", ids(&next));
    }

    #[test]
    fn the_rows_on_show_are_the_same_after_a_relaunch_and_only_in_their_own_queue() {
        let (_d, lib) = stocked("own");
        let mut a = started(&lib, 1, "own");
        let rows = a.songs(&[], SHOWN);
        a.on_show();
        let mut b = Autoplay::new();
        b.attach(lib.clone());
        b.set_context(1, 1, ["own"].into_iter());
        assert!(b.ready() && b.wanted_fetch().is_none(), "nothing asked");
        assert_eq!(ids(&b.songs(&[], SHOWN)), ids(&rows));
        b.heard(&rows[0]);
        assert_eq!(ids(&b.songs(&[], SHOWN)), ids(&rows)[1..]);
        assert!(b.wanted_fetch().is_some(), "more to fill up with");
        fetched(&mut b, plan_answer);
        let filled = b.songs(&[], SHOWN);
        assert_eq!((&ids(&filled)[..SHOWN - 1], filled.len()), (&ids(&rows)[1..], SHOWN));
        let mut c = Autoplay::new();
        c.attach(lib.clone());
        c.set_context(2, 2, ["own"].into_iter());
        assert!(!c.ready(), "another queue asks anew");
    }

    #[test]
    fn the_list_holds_the_last_200_and_a_song_suggested_again_is_the_newest() {
        use engine::offers::{SUGGESTED_MAX, Suggested, note_shown, suggested};
        let (_d, lib, _) = attached(None);
        let batch = |ids: std::ops::Range<usize>| ids.map(|i| Suggested { song_id: format!("s{i}"), track: Some(format!("t{i}")) }).collect::<Vec<_>>();
        note_shown(&lib, "a", AutoplayMode::Navia, &batch(0..150), 1);
        note_shown(&lib, "b", AutoplayMode::Navia, &batch(140..145), 1);
        note_shown(&lib, "c", AutoplayMode::Navia, &batch(150..260), 1);
        let kept = suggested(&lib);
        assert_eq!(kept.len(), SUGGESTED_MAX);
        assert_eq!((kept[0].song_id.as_str(), kept[199].song_id.as_str()), ("s60", "s259"));
        assert_eq!(kept.iter().position(|s| s.song_id == "s144"), Some(89), "right before the 110 that followed");
    }

    #[test]
    fn what_private_mode_played_or_suggested_is_never_named_later() {
        let (_d, lib) = stocked("own");
        let mut a = started(&lib, 1, "own");
        for (i, s) in plan_answer("own").iter().enumerate() {
            crate::deezer::store(&lib, &format!("spotify_track_id:{}", s.id), &format!("t{i}"), engine::playlog::now_ms());
        }
        a.songs(&[], 3);
        a.on_show();
        a.set_private(true);
        a.heard(&song("own-79", "own song 79", "own-artist79"));
        let hidden = a.songs(&[], 6).split_off(3);
        a.on_show();
        a.set_private(false);
        a.refresh(Some("own"));
        let ask = a.next_ask(Some("own"), &[]).unwrap();
        let track = |id: &str| format!("t{}", id.trim_start_matches("own-"));
        assert_eq!(ask.left_out.len(), 3, "{:?}", ask.left_out);
        assert!(hidden.iter().all(|s| !ask.left_out.contains(&track(&s.id))) && !ask.left_out.contains(&"t79".to_string()));
        assert!(hidden.iter().all(|s| ask.earlier.contains_key(&song_version(s))), "but they count here");
    }

    #[test]
    fn version_keys_fold_editions() {
        let k = version_key("Dreams", "Fleetwood Mac");
        assert_eq!(version_key("Dreams (2004 Remaster)", "Fleetwood Mac"), k);
        assert_eq!(version_key("DREAMS  - Live", "fleetwood mac"), k);
        assert_eq!(version_key("Dreams [Take 2]", "Fleetwood Mac"), k);
        assert_ne!(version_key("Dreams", "The Cranberries"), k);
        assert_ne!(version_key("Dreamer", "Fleetwood Mac"), k);
        // A title that starts with a bracket keeps it.
        assert_eq!(version_key("(What's the Story)", "Oasis"), "whats the story|oasis");
        assert_eq!(version_key("Get Lucky featuring Pharrell", "Daft Punk feat. Pharrell"), version_key("Get Lucky", "Daft Punk"));
        assert_eq!(version_key("Halo", "Beyoncé"), version_key("Halo", "BEYONCE"));
        assert_eq!(version_key("Song", "The Band & Friends"), version_key("Song", "Band"));
    }

    #[test]
    fn never_starts_under_repeat_or_a_station_or_when_off() {
        assert!(starts_now(true, Repeat::Off, false, 0, 0, false));
        assert!(!starts_now(true, Repeat::All, false, 0, 0, false));
        assert!(!starts_now(true, Repeat::One, false, 0, 0, false));
        assert!(!starts_now(false, Repeat::Off, false, 0, 0, false));
        assert!(!starts_now(true, Repeat::Off, true, 0, 0, false));
        // Anything of the listener's left, shuffled or not, plays first.
        assert!(!starts_now(true, Repeat::Off, false, 1, 0, false));
        assert!(!starts_now(true, Repeat::Off, false, 0, 1, false), "an Autoplay song is already in the player");
        assert!(!starts_now(true, Repeat::Off, false, 0, 0, true), "a Song Radio is loading");
        assert!(wants_fetch(true, Repeat::Off, false, false, false, 2));
        assert!(!wants_fetch(true, Repeat::Off, false, false, false, 3));
        assert!(wants_fetch(true, Repeat::Off, false, false, true, 30));
        assert!(!wants_fetch(true, Repeat::All, false, false, true, 0), "repeat never ends the list");
        assert!(!wants_fetch(true, Repeat::Off, false, true, true, 0));
    }

    #[test]
    fn section_states() {
        assert_eq!(state(true, Repeat::Off, false, true, 0, true), AutoplayState::On, "the list's last song, or a song on its own");
        assert_eq!(state(true, Repeat::Off, false, false, 0, true), AutoplayState::Empty);
        assert_eq!(state(true, Repeat::All, false, true, 0, true), AutoplayState::Repeat);
        assert_eq!(state(false, Repeat::All, false, true, 0, true), AutoplayState::Off);
        assert_eq!(state(true, Repeat::Off, true, true, 0, true), AutoplayState::Station, "a station hides it");
        assert_eq!(state(false, Repeat::Off, true, true, 0, true), AutoplayState::Station);
        // While the list has songs to come, it's not time yet, ready or not.
        assert_eq!(state(true, Repeat::Off, false, true, 1, true), AutoplayState::Later);
        assert_eq!(state(true, Repeat::Off, false, false, 40, true), AutoplayState::Later);
        // The Repeat note stays wherever the list is.
        assert_eq!(state(true, Repeat::One, false, true, 5, true), AutoplayState::Repeat);
        assert_eq!(state(false, Repeat::Off, false, true, 5, true), AutoplayState::Off);
        // Finding only when the list is over and the plan isn't ready,
        // never while the list has songs, Repeat is on or Autoplay is off.
        assert_eq!(state(true, Repeat::Off, false, false, 0, false), AutoplayState::Finding);
        assert_eq!(state(true, Repeat::Off, false, true, 0, false), AutoplayState::Finding);
        assert_eq!(state(true, Repeat::Off, false, false, 3, false), AutoplayState::Later);
        assert_eq!(state(true, Repeat::All, false, false, 0, false), AutoplayState::Repeat);
        assert_eq!(state(false, Repeat::Off, false, false, 0, false), AutoplayState::Off);
    }
}
