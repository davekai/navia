//! signing in to Spotify (`navia_core::spotify_connect`): each server account has its own
//! connection, its refresh token in the system keyring next to the server password.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use navia_core::deezer::Deezer;
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::playlist_import::Spotify;
use navia_core::playlist_import::liked_sync::{self, LikedError, LikedMode, LikedReport, Pass};
use navia_core::playlist_import::live::{self, Dealer, LiveContext, LiveHandle, LiveSink};
use navia_core::playlist_import::spotify::{SPOTIFY_API, SPOTIFY_PARTNER, SPOTIFY_WEB};
use navia_core::playlist_import::spotify_library::{AccountLibrary, AccountProfile, LibraryError, SpotifyLibrary};
use navia_core::playlist_import::spotify_sync::{self, SyncError};
use navia_core::playlist_import::sync::{UpdateError, UpdateReport};
use navia_core::playlist_import::two_way::{self, Row};
use navia_core::spotify_connect::{ACCOUNTS, ConnectError, REDIRECT_PORT, SpotifyAccount};

use super::{CoreLibrary, external_allowed};
use crate::core_player::CoreEvent;

/// where the sign-in is, for Settings and the import dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum SpotifySignIn {
    SignedOut,
    /// the browser is open on Spotify's page.
    Waiting,
    SignedIn,
    Failed(ConnectError),
}

/// the wait for the browser and the page it waits on.
static WAITING: Mutex<Option<(tokio::task::AbortHandle, String)>> = Mutex::new(None);
static FAILED: Mutex<Option<ConnectError>> = Mutex::new(None);

/// the open library's own connection, from its open to its close.
static OPEN: Mutex<Option<Arc<Open>>> = Mutex::new(None);

struct Open {
    /// `CoreLibrary::key` of the library it belongs to.
    lib: usize,
    account: Arc<SpotifyAccount>,
    /// the paced reader on the account.
    library: Arc<SpotifyLibrary>,
    /// whether a refresh token is kept, read once: the keyring answers over D-Bus, too slow to ask each frame.
    /// 0 not read yet, 1 signed out, 2 signed in.
    signed_in: AtomicU8,
    /// what every sync of an imported playlist or Liked Songs runs with, and the live push.
    live: Mutex<Option<(LiveContext, Option<LiveHandle>)>>,
}

impl Open {
    fn signed_in(&self) -> bool {
        match self.signed_in.load(Ordering::Relaxed) {
            0 => {
                let on = self.account.signed_in();
                self.note_signed_in(on);
                on
            }
            known => known == 2,
        }
    }

    fn note_signed_in(&self, on: bool) {
        self.signed_in.store(if on { 2 } else { 1 }, Ordering::Relaxed);
    }

    fn live(&self) -> Option<LiveContext> {
        self.live.lock().unwrap().as_ref().map(|(cx, _)| cx.clone())
    }

    fn stop_live(&self) {
        if let Some(handle) = self.live.lock().unwrap().as_mut().and_then(|(_, h)| h.take()) {
            handle.stop();
        }
    }
}

fn open() -> Option<Arc<Open>> {
    OPEN.lock().unwrap().clone()
}

pub(super) fn signed_in() -> bool {
    open().is_some_and(|o| o.signed_in())
}

/// a refused renewal signs out in the core, the cache follows.
fn note_library_error(e: &LibraryError) {
    if matches!(e, LibraryError::SignedOut)
        && let Some(open) = open()
    {
        open.note_signed_in(open.account.signed_in());
    }
}

/// what belonged to the library that was open: syncs under way and their results, problems.
fn reset_account_state() {
    let mut state = STATE.lock().unwrap();
    state.generation += 1;
    state.busy_until_ms = None;
    state.syncing.clear();
    state.last = None;
    state.problems.clear();
    state.liked_last = None;
    state.liked_problem = None;
    state.visibility.clear();
}

static STATE: Mutex<SpotifyState> = Mutex::new(SpotifyState { generation: 0, library: None, account: None, busy_until_ms: None, syncing: Vec::new(), last: None, problems: Vec::new(), liked_last: None, liked_problem: None, visibility: Vec::new() });
/// the key of Liked Songs' merge in `syncing` and `problems`.
pub const LIKED_KEY: &str = liked_sync::LOCK;

/// the state of the account open now, for a task to write its result into. none once another
/// account opened, so a late result never shows there.
fn state_of(generation: u64) -> Option<std::sync::MutexGuard<'static, SpotifyState>> {
    Some(STATE.lock().unwrap()).filter(|s| s.generation == generation)
}

fn generation() -> u64 {
    STATE.lock().unwrap().generation
}

/// what the account views show, read with [`CoreLibrary::with_spotify`].
pub struct SpotifyState {
    /// bumped when another account opens.
    generation: u64,
    /// the account's playlists and Liked Songs, once read (`load_spotify_library`).
    pub library: Option<Result<AccountLibrary, LibraryError>>,
    /// the signed-in account's name and picture (`load_spotify_account`).
    pub account: Option<AccountProfile>,
    /// Spotify asked to wait until then (Unix ms): signing in and reads are off till then.
    pub busy_until_ms: Option<i64>,
    /// the playlists (and `LIKED_KEY`) being synced now at the listener's ask.
    pub syncing: Vec<String>,
    /// the last sync that was asked for, by playlist, until the view takes it.
    pub last: Option<(String, Result<UpdateReport, UpdateError>)>,
    /// why the last sync that ran on its own failed, by playlist, cleared when one works.
    pub problems: Vec<(String, UpdateError)>,
    /// the last merge of Liked Songs that was asked for, until the view takes it.
    pub liked_last: Option<Result<LikedReport, LikedError>>,
    /// why the last merge of Liked Songs that ran on its own failed, cleared when one works.
    pub liked_problem: Option<LikedError>,
    /// two-way playlists read or being read: whether their Spotify playlist is public, `None` until
    /// known or when this account doesn't own it.
    visibility: Vec<(String, Option<bool>)>,
}

impl SpotifyState {
    /// the account's playlists it may change, once the library was read.
    pub fn editable(&self) -> Option<std::collections::HashSet<String>> {
        match self.library.as_ref()? {
            Ok(library) => Some(library.playlists.iter().filter(|p| p.editable).map(|p| p.id.clone()).collect()),
            Err(_) => None,
        }
    }

    pub fn problem(&self, playlist_id: &str) -> Option<&UpdateError> {
        self.problems.iter().find(|(id, _)| id == playlist_id).map(|(_, e)| e)
    }

    fn note_problem(&mut self, key: &str, result: Result<(), UpdateError>) {
        self.problems.retain(|(id, _)| id != key);
        match result {
            Err(UpdateError::TwoWay(SyncError::Changed)) | Ok(()) => {}
            Err(e) => {
                if let UpdateError::TwoWay(SyncError::Spotify(l)) = &e {
                    self.note_busy(l);
                }
                self.problems.push((key.to_string(), e));
            }
        }
    }

    /// the wait Spotify asked for, while it lasts.
    pub fn busy_until(&self) -> Option<i64> {
        self.busy_until_ms.filter(|at| *at > navia_core::engine::playlog::now_ms())
    }

    fn note_visibility(&mut self, playlist_id: &str, public: Option<bool>) {
        match self.visibility.iter_mut().find(|(id, _)| id == playlist_id) {
            Some(entry) => entry.1 = public,
            None => self.visibility.push((playlist_id.to_string(), public)),
        }
    }

    fn note_busy(&mut self, e: &LibraryError) {
        note_library_error(e);
        if let LibraryError::Busy { retry_at_ms } = e {
            self.busy_until_ms = Some(*retry_at_ms);
        }
    }
}

impl CoreLibrary {
    pub fn spotify_sign_in_state(&self) -> SpotifySignIn {
        if WAITING.lock().unwrap().is_some() {
            return SpotifySignIn::Waiting;
        }
        if let Some(e) = FAILED.lock().unwrap().clone() {
            return SpotifySignIn::Failed(e);
        }
        if self.spotify_signed_in() { SpotifySignIn::SignedIn } else { SpotifySignIn::SignedOut }
    }

    /// starts signing in and returns the page for the view to open with `cx.open_url`, while one
    /// is waiting, its page again. the wait runs in the background (five minutes at most) and
    /// sends `CoreEvent::Refreshed` when done.
    pub fn begin_spotify_sign_in(self: &Arc<Self>) -> Result<String, ConnectError> {
        if !external_allowed() {
            return Err(ConnectError::Connection("test runs don't reach Spotify".into()));
        }
        // held across the spawn, so the task can't clear it before the handle is in.
        let mut waiting = WAITING.lock().unwrap();
        if let Some((_, link)) = waiting.as_ref() {
            return Ok(link.clone());
        }
        let Some(open) = self.open_spotify() else { return Err(ConnectError::SignedOut) };
        *FAILED.lock().unwrap() = None;
        let pending = open.account.begin_sign_in(REDIRECT_PORT)?;
        let link = pending.link.clone();
        let (this, generation) = (self.clone(), generation());
        let task = self.rt.spawn(async move {
            let done = open.account.finish_sign_in(pending).await;
            if let Err(ConnectError::Busy(secs)) = &done
                && let Some(mut state) = state_of(generation)
            {
                state.busy_until_ms = Some(navia_core::engine::playlog::now_ms() + *secs as i64 * 1000);
            }
            let signed_in = done.is_ok();
            if signed_in {
                open.note_signed_in(true);
                if let Some((_, Some(handle))) = open.live.lock().unwrap().as_ref() {
                    handle.wake.notify_one();
                }
            }
            *WAITING.lock().unwrap() = None;
            *FAILED.lock().unwrap() = done.err().filter(|e| !matches!(e, ConnectError::Busy(_)));
            this.send(CoreEvent::Refreshed);
            if signed_in {
                this.load_spotify_account();
            }
        });
        *waiting = Some((task.abort_handle(), link.clone()));
        Ok(link)
    }

    /// stops waiting for the browser.
    pub fn cancel_spotify_sign_in(&self) {
        if let Some((task, _)) = WAITING.lock().unwrap().take() {
            task.abort();
        }
    }

    /// forgets the sign-in on this device, imported playlists stay, two-way ones (and a two-way
    /// Liked Songs merge) go back to one way.
    pub fn sign_out_spotify(self: &Arc<Self>) {
        self.cancel_spotify_sign_in();
        *FAILED.lock().unwrap() = None;
        for info in navia_core::playlist_import::sync::imported(&self.db) {
            if two_way::pair_state(&self.db, &info.playlist_id).is_some_and(|p| p.two_way) {
                let _ = two_way::set_two_way(&self.db, &info.playlist_id, false);
            }
        }
        if liked_sync::chosen_mode(&self.db) == LikedMode::TwoWay {
            let _ = liked_sync::set_mode(&self.db, LikedMode::Sync);
        }
        {
            let mut state = STATE.lock().unwrap();
            state.library = None;
            state.account = None;
            state.problems.clear();
        }
        let this = self.clone();
        let account = match self.open_spotify() {
            Some(open) => {
                open.note_signed_in(false);
                open.account.clone()
            }
            None => self.new_spotify_account(),
        };
        self.rt.spawn(async move {
            account.sign_out().await;
            this.send(CoreEvent::Refreshed);
        });
    }
}

impl CoreLibrary {
    /// makes this library's account the one everything Spotify uses: its own connection, or none.
    /// whatever the library open before left (a sign-in under way, its problems, its reader) goes.
    pub(crate) fn use_spotify_account(&self) {
        let account = self.new_spotify_account();
        let library = Arc::new(SpotifyLibrary::new(account.clone(), SPOTIFY_PARTNER, SPOTIFY_WEB, Some(self.db.clone())));
        let before = OPEN.lock().unwrap().replace(Arc::new(Open { lib: self.key(), account, library, signed_in: AtomicU8::new(0), live: Mutex::new(None) }));
        if let Some(before) = before {
            before.stop_live();
            navia_core::playlist_import::public::forget();
        }
        self.cancel_spotify_sign_in();
        *FAILED.lock().unwrap() = None;
        reset_account_state();
    }

    /// starts the live push that keeps synced playlists and Liked Songs current while Navia runs.
    pub(crate) fn register_spotify_reader(&self) {
        let Some(open) = self.open_spotify().filter(|_| external_allowed()) else { return };
        open.stop_live();
        let library = open.library.clone();
        navia_core::playlist_import::public::forget();
        let reader_open = open.clone();
        let cx = LiveContext {
            db: self.db.clone(),
            syncer: Syncer::new(self.client.clone(), self.db.clone(), SyncOptions::default()),
            deezer: Deezer::shared(),
            lib: library,
            reader: Arc::new(move || Spotify::new(SPOTIFY_WEB, SPOTIFY_API, SPOTIFY_PARTNER, None).ok().filter(|_| !reader_open.account.offline()).map(|s| if reader_open.signed_in() { s.with_account(reader_open.library.clone()) } else { s })),
            form: self.form_post(),
            sink: Arc::new(Relay(self.events.clone(), generation())),
            dealer: Dealer::Resolve(live::APRESOLVE.into()),
        };
        let handle = live::spawn(self.rt.handle(), cx.clone());
        *open.live.lock().unwrap() = Some((cx, Some(handle)));
    }

    /// stops the live push, at quit.
    pub(crate) fn stop_spotify_live(&self) {
        if let Some(open) = self.open_spotify() {
            open.stop_live();
        }
    }

    /// the library is closing (sign-out or an account switch): nothing keeps reading or writing its data.
    pub(crate) fn release_spotify(&self) {
        let mut held = OPEN.lock().unwrap();
        let Some(open) = held.take_if(|o| o.lib == self.key()) else { return };
        drop(held);
        open.stop_live();
        *open.live.lock().unwrap() = None;
        navia_core::playlist_import::public::forget();
        self.cancel_spotify_sign_in();
        *FAILED.lock().unwrap() = None;
        reset_account_state();
    }

    /// this library's connection while it's the open one.
    fn open_spotify(&self) -> Option<Arc<Open>> {
        open().filter(|o| o.lib == self.key())
    }

    fn new_spotify_account(&self) -> Arc<SpotifyAccount> {
        Arc::new(SpotifyAccount::new(ACCOUNTS, Some(crate::account::copy_secrets("spotify-secrets.json").unwrap_or_else(|| Arc::new(crate::account::KeyringSecrets))), &self.account).with_offline(self.client.offline_switch()))
    }

    fn spotify_signed_in(&self) -> bool {
        match self.open_spotify() {
            Some(open) => open.signed_in(),
            None => self.new_spotify_account().signed_in(),
        }
    }

    pub(crate) fn live_context(&self) -> Option<LiveContext> {
        self.live()
    }

    fn live(&self) -> Option<LiveContext> {
        self.open_spotify()?.live()
    }

    pub(super) fn spotify_library(&self) -> Arc<SpotifyLibrary> {
        match self.open_spotify() {
            Some(open) => open.library.clone(),
            // a library that isn't the open one never shares the open one's reader.
            None => Arc::new(SpotifyLibrary::new(self.new_spotify_account(), SPOTIFY_PARTNER, SPOTIFY_WEB, Some(self.db.clone()))),
        }
    }

    /// the connected account's reader for Autoplay, while one is signed in.
    pub(super) fn spotify_autoplay(&self) -> Option<Arc<SpotifyLibrary>> {
        let open = self.open_spotify().filter(|o| external_allowed() && o.signed_in())?;
        Some(open.library.clone())
    }

    fn key(&self) -> usize {
        self as *const Self as usize
    }

    /// `spotify` reading through the signed-in account, when there is one: private playlists and
    /// Liked Songs too.
    pub(crate) fn with_spotify_account(&self, spotify: Spotify) -> Spotify {
        if self.spotify_signed_in() { spotify.with_account(self.spotify_library()) } else { spotify }
    }

    pub fn with_spotify<T>(&self, f: impl FnOnce(&SpotifyState) -> T) -> T {
        f(&STATE.lock().unwrap())
    }

    /// reads the account's playlists and Liked Songs count, unless a read is under way, sends `CoreEvent::Refreshed`.
    pub fn load_spotify_library(self: &Arc<Self>) {
        use std::sync::atomic::Ordering;
        static READING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !external_allowed() || READING.swap(true, Ordering::AcqRel) {
            return;
        }
        let (this, library, generation) = (self.clone(), self.spotify_library(), generation());
        self.rt.spawn(async move {
            let read = library.playlists().await;
            READING.store(false, Ordering::Release);
            let Some(mut state) = state_of(generation) else { return };
            if let Err(e) = &read {
                state.note_busy(e);
            }
            state.library = Some(read);
            drop(state);
            this.send(CoreEvent::Refreshed);
        });
    }

    /// reads the account's name and picture, sends `CoreEvent::Refreshed`.
    pub fn load_spotify_account(self: &Arc<Self>) {
        if !external_allowed() || !self.spotify_signed_in() {
            return;
        }
        let (this, library, generation) = (self.clone(), self.spotify_library(), generation());
        self.rt.spawn(async move {
            let me = library.me().await;
            let Some(mut state) = state_of(generation) else { return };
            match me {
                Ok(me) => state.account = Some(me),
                Err(e) => state.note_busy(&e),
            }
            drop(state);
            this.send(CoreEvent::Refreshed);
        });
    }

    /// the last sync of this playlist that was asked for, once it's done.
    pub fn take_two_way_outcome(&self, playlist_id: &str) -> Option<Result<UpdateReport, UpdateError>> {
        let mut state = STATE.lock().unwrap();
        if state.last.as_ref().is_some_and(|(id, _)| id == playlist_id) { state.last.take().map(|(_, r)| r) } else { None }
    }

    /// the last merge of Liked Songs that was asked for, once it's done.
    pub fn take_liked_outcome(&self) -> Option<Result<LikedReport, LikedError>> {
        STATE.lock().unwrap().liked_last.take()
    }

    /// turns two-way sync on or off for an imported playlist. on, the next sync takes Spotify's
    /// whole list (songs removed here while one way come back) and sends songs only here to Spotify.
    pub fn set_two_way(&self, playlist_id: &str, on: bool) -> navia_core::Result<()> {
        two_way::set_two_way(&self.db, playlist_id, on)
    }

    pub fn two_way(&self, playlist_id: &str) -> bool {
        two_way::pair_state(&self.db, playlist_id).is_some_and(|p| p.two_way)
    }

    /// a two-way playlist's rows, with Spotify's songs the library lacks in place.
    pub fn two_way_rows(&self, playlist_id: &str) -> Vec<Row> {
        let songs: Vec<String> = self.db.playlist(playlist_id).ok().flatten().map(|p| p.entry.into_iter().map(|s| s.id).collect()).unwrap_or_default();
        two_way::rows(&two_way::base(&self.db, playlist_id), &songs)
    }

    /// removes a dimmed row here, Spotify loses it at the sync a few seconds later.
    pub fn remove_missing(&self, playlist_id: &str, remote_id: &str) -> navia_core::Result<()> {
        two_way::hide_placeholder(&self.db, playlist_id, remote_id)?;
        self.after_playlist_edit(playlist_id.to_string());
        Ok(())
    }

    /// syncs an imported playlist now, one way or both, the outcome waits in `last`.
    pub fn sync_two_way(self: &Arc<Self>, playlist_id: String) {
        let Some(cx) = self.live().filter(|_| external_allowed()) else { return };
        STATE.lock().unwrap().syncing.push(playlist_id.clone());
        let (events, generation) = (self.events.clone(), generation());
        self.rt.spawn(async move {
            let done = live::sync_playlist(&cx, &playlist_id).await;
            if let Some(mut state) = state_of(generation) {
                state.syncing.retain(|id| id != &playlist_id);
                state.last = Some((playlist_id, done));
            }
            send(&events, CoreEvent::RemoteReady);
        });
    }

    /// after an edit here: a two-way playlist syncs a few seconds after the last edit of a burst.
    pub(crate) fn after_playlist_edit(&self, playlist_id: String) {
        let Some(cx) = self.live().filter(|_| external_allowed() && self.spotify_signed_in()) else { return };
        self.rt.spawn(async move {
            live::after_edit(&cx, &playlist_id).await;
        });
    }

    /// synced playlists with no live push (Deezer, or Spotify while signed out): at launch and when
    /// the window comes to the front, the core skips any read in the last few minutes.
    pub fn refresh_linked_playlists(&self) {
        let Some(cx) = self.live() else { return };
        self.rt.spawn(async move { live::refresh_linked(&cx).await });
    }

    pub fn liked_mode(&self) -> LikedMode {
        liked_sync::mode(&self.db)
    }

    /// how Liked Songs merges with the favorites: `once` merges now and keeps nothing, a kept mode
    /// that merges runs its first merge now. the favorites change only from here, once chosen.
    pub fn set_liked_mode(self: &Arc<Self>, mode: LikedMode, once: bool) {
        let Some(cx) = self.live().filter(|_| external_allowed()) else { return };
        if !once {
            let _ = liked_sync::set_mode(&self.db, mode);
            if mode == LikedMode::Off {
                return;
            }
        }
        self.merge_liked(cx, if once { Pass::Once } else { Pass::Full });
    }

    /// merges Liked Songs with the favorites now, in the kept mode.
    pub fn merge_liked_now(self: &Arc<Self>) {
        if let Some(cx) = self.live().filter(|_| external_allowed()) {
            self.merge_liked(cx, Pass::Full);
        }
    }

    fn merge_liked(&self, cx: LiveContext, pass: Pass) {
        STATE.lock().unwrap().syncing.push(LIKED_KEY.to_string());
        let (events, generation) = (self.events.clone(), generation());
        self.rt.spawn(async move {
            let done = live::merge_liked(&cx, pass).await;
            if let Some(mut state) = state_of(generation) {
                state.syncing.retain(|id| id != LIKED_KEY);
                state.liked_last = Some(done);
            }
            send(&events, CoreEvent::RemoteReady);
        });
    }

    /// whether the Spotify playlist a two-way playlist syncs with is public, once read. `None` unless
    /// this account owns it.
    pub fn spotify_public(&self, playlist_id: &str) -> Option<bool> {
        STATE.lock().unwrap().visibility.iter().find(|(id, _)| id == playlist_id).and_then(|(_, public)| *public)
    }

    /// reads `spotify_public` for a two-way playlist, unless it was read before and `again` is off.
    /// sends `CoreEvent::Refreshed`.
    pub fn read_spotify_public(self: &Arc<Self>, playlist_id: &str, again: bool) {
        if !external_allowed() || !self.two_way(playlist_id) || !self.spotify_signed_in() {
            return;
        }
        {
            let mut state = STATE.lock().unwrap();
            let known = state.visibility.iter().any(|(id, _)| id == playlist_id);
            if known && !again {
                return;
            }
            if !known {
                state.visibility.push((playlist_id.to_string(), None));
            }
        }
        let (this, library, id, generation) = (self.clone(), self.spotify_library(), playlist_id.to_string(), generation());
        self.rt.spawn(async move {
            let read = spotify_sync::public_on_spotify(&this.db, &library, &id).await;
            let Some(mut state) = state_of(generation) else { return };
            match read {
                Ok(public) => state.note_visibility(&id, public),
                Err(e) => state.note_busy(&e),
            }
            drop(state);
            this.send(CoreEvent::Refreshed);
        });
    }

    /// makes the Spotify playlist a two-way playlist syncs with public or private, sends
    /// `CoreEvent::SpotifyPublicSaved`.
    pub fn set_spotify_public(self: &Arc<Self>, playlist_id: String, public: bool) {
        let (this, library, generation) = (self.clone(), self.spotify_library(), generation());
        self.rt.spawn(async move {
            let result = spotify_sync::set_public_on_spotify(&this.db, &library, &playlist_id, public).await;
            if let Some(mut state) = state_of(generation) {
                match &result {
                    Ok(()) => state.note_visibility(&playlist_id, Some(public)),
                    Err(SyncError::Spotify(e)) => state.note_busy(e),
                    Err(_) => {}
                }
            }
            this.send(CoreEvent::SpotifyPublicSaved { id: playlist_id, result });
        });
    }

    /// the playlist (or `LIKED_KEY`) being synced at the listener's ask now.
    pub fn two_way_busy(&self, key: &str) -> bool {
        STATE.lock().unwrap().syncing.iter().any(|id| id == key)
    }
}

/// after a favorite changed here (on the runtime): with Liked Songs two-way, it reaches Spotify a
/// few seconds later.
pub(crate) fn favorite_changed() {
    let Some(cx) = open().filter(|o| external_allowed() && o.signed_in()).and_then(|o| o.live()) else { return };
    tokio::spawn(async move {
        live::after_favorite(&cx).await;
    });
}

type Events = Arc<Mutex<Option<futures::channel::mpsc::UnboundedSender<CoreEvent>>>>;

fn send(events: &Events, event: CoreEvent) {
    if let Some(tx) = events.lock().unwrap().as_ref() {
        let _ = tx.unbounded_send(event);
    }
}

/// what synced on its own: problems kept for Settings, views told to read again. the generation
/// of the account it syncs for.
struct Relay(Events, u64);

impl LiveSink for Relay {
    fn playlist_synced(&self, playlist_id: &str, result: &Result<UpdateReport, UpdateError>) {
        let Some(mut state) = state_of(self.1) else { return };
        state.note_problem(playlist_id, result.as_ref().map(drop).map_err(Clone::clone));
        drop(state);
        send(&self.0, CoreEvent::RemoteReady);
    }

    fn liked_merged(&self, result: &Result<LikedReport, LikedError>) {
        {
            let Some(mut state) = state_of(self.1) else { return };
            if let Err(LikedError::Spotify(e)) = result {
                state.note_busy(e);
            }
            state.liked_problem = result.as_ref().err().cloned();
        }
        if result.as_ref().is_ok_and(|r| r.starred + r.unstarred > 0) {
            send(&self.0, CoreEvent::Refreshed);
        }
        send(&self.0, CoreEvent::RemoteReady);
    }

    fn connected(&self, _: bool) {}
}
