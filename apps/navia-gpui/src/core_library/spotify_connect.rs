//! signing in to Spotify (`navia_core::spotify_connect`): one account for the app's life, its
//! refresh token in the system keyring next to the server password.

use std::sync::{Arc, LazyLock, Mutex};

use navia_core::deezer::Deezer;
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::playlist_import::Spotify;
use navia_core::playlist_import::liked_sync::{self, LikedError, LikedMode, LikedReport, Pass};
use navia_core::playlist_import::live::{self, Dealer, LiveContext, LiveHandle, LiveSink};
use navia_core::playlist_import::spotify::{SPOTIFY_API, SPOTIFY_PARTNER, SPOTIFY_WEB};
use navia_core::playlist_import::spotify_library::{AccountLibrary, AccountProfile, LibraryError, SpotifyLibrary};
use navia_core::playlist_import::spotify_sync::SyncError;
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

static ACCOUNT: LazyLock<Arc<SpotifyAccount>> = LazyLock::new(|| Arc::new(SpotifyAccount::new(ACCOUNTS, Some(Arc::new(crate::account::KeyringSecrets)))));
/// the wait for the browser and the page it waits on.
static WAITING: Mutex<Option<(tokio::task::AbortHandle, String)>> = Mutex::new(None);
static FAILED: Mutex<Option<ConnectError>> = Mutex::new(None);
/// whether a refresh token is kept, read once: the keyring answers over D-Bus, too slow to ask each frame.
/// 0 not read yet, 1 signed out, 2 signed in.
static SIGNED_IN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub(super) fn signed_in() -> bool {
    use std::sync::atomic::Ordering;
    match SIGNED_IN.load(Ordering::Relaxed) {
        0 => {
            let on = ACCOUNT.signed_in();
            SIGNED_IN.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
        known => known == 2,
    }
}

fn note_signed_in(on: bool) {
    SIGNED_IN.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// a refused renewal signs out in the core, the cache follows.
fn note_library_error(e: &LibraryError) {
    if matches!(e, LibraryError::SignedOut) {
        note_signed_in(ACCOUNT.signed_in());
    }
}

/// what belonged to the library that was open: syncs under way and their results, problems.
fn reset_account_state() {
    let mut state = STATE.lock().unwrap();
    state.syncing.clear();
    state.last = None;
    state.problems.clear();
    state.liked_last = None;
    state.liked_problem = None;
}

/// the paced reader on the account, made for the open library (by its address) when it starts.
static LIBRARY: Mutex<Option<(usize, Arc<SpotifyLibrary>)>> = Mutex::new(None);
static STATE: Mutex<SpotifyState> = Mutex::new(SpotifyState { library: None, account: None, busy_until_ms: None, syncing: Vec::new(), last: None, problems: Vec::new(), liked_last: None, liked_problem: None });
/// what every sync of an imported playlist or Liked Songs runs with, and the live push.
static LIVE: Mutex<Option<(LiveContext, Option<LiveHandle>)>> = Mutex::new(None);
/// the key of Liked Songs' merge in `syncing` and `problems`.
pub const LIKED_KEY: &str = liked_sync::LOCK;

/// what the account views show, read with [`CoreLibrary::with_spotify`].
pub struct SpotifyState {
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
        if signed_in() { SpotifySignIn::SignedIn } else { SpotifySignIn::SignedOut }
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
        *FAILED.lock().unwrap() = None;
        let pending = ACCOUNT.begin_sign_in(REDIRECT_PORT)?;
        let link = pending.link.clone();
        let this = self.clone();
        let task = self.rt.spawn(async move {
            let done = ACCOUNT.finish_sign_in(pending).await;
            if done.is_ok() {
                // a new connection is used for recommendations until the listener says otherwise
                let _ = navia_core::engine::spotify_src::set_setting(&this.db, Some(true));
            }
            if let Err(ConnectError::Busy(secs)) = &done {
                STATE.lock().unwrap().busy_until_ms = Some(navia_core::engine::playlog::now_ms() + *secs as i64 * 1000);
            }
            let signed_in = done.is_ok();
            if signed_in {
                note_signed_in(true);
                if let Some((_, Some(handle))) = LIVE.lock().unwrap().as_ref() {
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
        if liked_sync::mode(&self.db) == LikedMode::TwoWay {
            let _ = liked_sync::set_mode(&self.db, LikedMode::Sync);
        }
        {
            let mut state = STATE.lock().unwrap();
            state.library = None;
            state.account = None;
            state.problems.clear();
        }
        let this = self.clone();
        note_signed_in(false);
        self.rt.spawn(async move {
            ACCOUNT.sign_out().await;
            this.send(CoreEvent::Refreshed);
        });
    }
}

impl CoreLibrary {
    /// lets the Navia engine ask Spotify with the account (it checks the sign-in and the switch),
    /// and starts the live push that keeps synced playlists and Liked Songs current while Navia runs.
    pub(crate) fn register_spotify_reader(&self) {
        if !external_allowed() {
            return;
        }
        // a library opened after another (an account switch) reads and writes its own data.
        self.stop_spotify_live();
        let library = self.new_spotify_library();
        *LIBRARY.lock().unwrap() = Some((self.key(), library.clone()));
        reset_account_state();
        navia_core::engine::spotify_src::set_reader(Some(library.clone()));
        let reader_lib = library.clone();
        let cx = LiveContext {
            db: self.db.clone(),
            syncer: Syncer::new(self.client.clone(), self.db.clone(), SyncOptions::default()),
            deezer: Deezer::shared(),
            lib: library,
            reader: Arc::new(move || Spotify::new(SPOTIFY_WEB, SPOTIFY_API, SPOTIFY_PARTNER, None).ok().map(|s| if signed_in() { s.with_account(reader_lib.clone()) } else { s })),
            form: self.form_post(),
            sink: Arc::new(Relay(self.events.clone())),
            dealer: Dealer::Resolve(live::APRESOLVE.into()),
        };
        let handle = live::spawn(self.rt.handle(), cx.clone());
        *LIVE.lock().unwrap() = Some((cx, Some(handle)));
    }

    /// stops the live push, at quit.
    pub(crate) fn stop_spotify_live(&self) {
        if let Some((_, Some(handle))) = LIVE.lock().unwrap().as_mut().map(|(cx, h)| (cx, h.take())) {
            handle.stop();
        }
    }

    /// the library is closing (sign-out or an account switch): nothing keeps reading or writing its data.
    pub(crate) fn release_spotify(&self) {
        self.stop_spotify_live();
        *LIVE.lock().unwrap() = None;
        let ours = LIBRARY.lock().unwrap().as_ref().is_some_and(|(key, _)| *key == self.key());
        if ours {
            *LIBRARY.lock().unwrap() = None;
            navia_core::engine::spotify_src::set_reader(None);
        }
        reset_account_state();
    }

    pub(crate) fn live_context(&self) -> Option<LiveContext> {
        self.live()
    }

    fn live(&self) -> Option<LiveContext> {
        LIVE.lock().unwrap().as_ref().map(|(cx, _)| cx.clone())
    }

    pub(super) fn spotify_library(&self) -> Arc<SpotifyLibrary> {
        match LIBRARY.lock().unwrap().as_ref() {
            Some((key, library)) if *key == self.key() => library.clone(),
            // a library that isn't the open one never shares the open one's reader.
            _ => self.new_spotify_library(),
        }
    }

    fn new_spotify_library(&self) -> Arc<SpotifyLibrary> {
        Arc::new(SpotifyLibrary::new(ACCOUNT.clone(), SPOTIFY_PARTNER, SPOTIFY_WEB, Some(self.db.clone())))
    }

    fn key(&self) -> usize {
        self as *const Self as usize
    }

    /// `spotify` reading through the signed-in account, when there is one: private playlists and
    /// Liked Songs too.
    pub(crate) fn with_spotify_account(&self, spotify: Spotify) -> Spotify {
        if signed_in() { spotify.with_account(self.spotify_library()) } else { spotify }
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
        let (this, library) = (self.clone(), self.spotify_library());
        self.rt.spawn(async move {
            let read = library.playlists().await;
            READING.store(false, Ordering::Release);
            let mut state = STATE.lock().unwrap();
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
        if !external_allowed() || !signed_in() {
            return;
        }
        let (this, library) = (self.clone(), self.spotify_library());
        self.rt.spawn(async move {
            match library.me().await {
                Ok(me) => STATE.lock().unwrap().account = Some(me),
                Err(e) => STATE.lock().unwrap().note_busy(&e),
            }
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
        let events = self.events.clone();
        self.rt.spawn(async move {
            let done = live::sync_playlist(&cx, &playlist_id).await;
            {
                let mut state = STATE.lock().unwrap();
                state.syncing.retain(|id| id != &playlist_id);
                state.last = Some((playlist_id, done));
            }
            send(&events, CoreEvent::RemoteReady);
        });
    }

    /// after an edit here: a two-way playlist syncs a few seconds after the last edit of a burst.
    pub(crate) fn after_playlist_edit(&self, playlist_id: String) {
        let Some(cx) = self.live().filter(|_| external_allowed() && signed_in()) else { return };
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
        let events = self.events.clone();
        self.rt.spawn(async move {
            let done = live::merge_liked(&cx, pass).await;
            {
                let mut state = STATE.lock().unwrap();
                state.syncing.retain(|id| id != LIKED_KEY);
                state.liked_last = Some(done);
            }
            send(&events, CoreEvent::RemoteReady);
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
    let Some(cx) = LIVE.lock().unwrap().as_ref().map(|(cx, _)| cx.clone()).filter(|_| external_allowed() && signed_in()) else { return };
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

/// what synced on its own: problems kept for Settings, views told to read again.
struct Relay(Events);

impl LiveSink for Relay {
    fn playlist_synced(&self, playlist_id: &str, result: &Result<UpdateReport, UpdateError>) {
        STATE.lock().unwrap().note_problem(playlist_id, result.as_ref().map(drop).map_err(Clone::clone));
        send(&self.0, CoreEvent::RemoteReady);
    }

    fn liked_merged(&self, result: &Result<LikedReport, LikedError>) {
        {
            let mut state = STATE.lock().unwrap();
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
