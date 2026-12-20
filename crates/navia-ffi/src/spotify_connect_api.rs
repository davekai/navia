
use std::sync::{Arc, Mutex};

use navia_core::deezer::Deezer;
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::playlist_import::liked_sync::{self, LikedError, LikedMode, LikedReport, Pass};
use navia_core::playlist_import::live::{self, Dealer, LiveContext, LiveHandle, LiveSink};
use navia_core::playlist_import::spotify::{SPOTIFY_PARTNER, SPOTIFY_WEB};
use navia_core::playlist_import::spotify_library::{LibraryError, SpotifyLibrary};
use navia_core::playlist_import::spotify_sync::{self, Counts, SyncError};
use navia_core::playlist_import::sync::{self as sources, UpdateError, UpdateReport};
use navia_core::playlist_import::two_way::{self, BaseEntry, Row};
use navia_core::playlist_import::{Service, Spotify};
use navia_core::spotify_connect::{ACCOUNTS, ConnectError, REDIRECT_PORT, SpotifyAccount};

use crate::airplay_api::{KeychainSecrets, SecretStoreCallback};
use crate::core_api::NaviaCore;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ConnectFailure {
    #[error("{message}")]
    Refused { message: String },
    #[error("the sign-in didn't come back in time")]
    TimedOut,
    #[error("couldn't listen for the sign-in on port {port}")]
    Port { port: u16 },
    #[error("not signed in to Spotify")]
    SignedOut,
    #[error("Spotify is busy, try again in {seconds} s")]
    Busy { seconds: u64 },
    #[error("{message}")]
    Unavailable { message: String },
    #[error("the sign-in was canceled")]
    Canceled,
}

impl From<ConnectError> for ConnectFailure {
    fn from(e: ConnectError) -> Self {
        match e {
            ConnectError::Refused(message) => ConnectFailure::Refused { message },
            ConnectError::TimedOut => ConnectFailure::TimedOut,
            ConnectError::Port(port) => ConnectFailure::Port { port },
            ConnectError::SignedOut => ConnectFailure::SignedOut,
            ConnectError::Busy(seconds) => ConnectFailure::Busy { seconds },
            e => ConnectFailure::Unavailable { message: e.to_string() },
        }
    }
}

#[uniffi::export(callback_interface)]
pub trait LinkOpener: Send + Sync {
    fn open_link(&self, url: String);
}

#[derive(uniffi::Object)]
pub struct SpotifyConnection {
    pub(crate) core: Arc<NaviaCore>,
    pub(crate) account: Arc<SpotifyAccount>,
    pub(crate) library: Arc<SpotifyLibrary>,
    pub(crate) signing_in: Mutex<Option<tokio::task::AbortHandle>>,
    relay: Arc<Relay>,
}

/// a core's own Spotify connection, dropped with its account at `shutdown`.
pub(crate) struct SpotifyHere {
    account: Arc<SpotifyAccount>,
    library: Arc<SpotifyLibrary>,
    live: Option<LiveContext>,
    push: Option<LiveHandle>,
}

impl SpotifyHere {
    /// the reader on the account, while one is signed in.
    pub(crate) fn signed_in_library(&self) -> Option<Arc<SpotifyLibrary>> {
        self.account.signed_in().then(|| self.library.clone())
    }
}

/// with Liked Songs two-way, a favorite changed in `cx`'s library reaches Spotify a few seconds later.
pub(crate) fn favorite_changed(cx: Option<LiveContext>) {
    if let Some(cx) = cx {
        tokio::spawn(async move {
            live::after_favorite(&cx).await;
        });
    }
}

impl NaviaCore {
    pub(crate) fn live_context(&self) -> Option<LiveContext> {
        self.spotify.lock().unwrap().as_ref().and_then(|h| h.live.clone())
    }

    pub(crate) fn with_account(&self, spotify: Spotify) -> Spotify {
        match self.spotify.lock().unwrap().as_ref() {
            Some(h) if h.account.signed_in() => spotify.with_account(h.library.clone()),
            _ => spotify,
        }
    }

    /// the account is closing: its push stops and the engine no longer asks Spotify with it.
    pub(crate) fn release_spotify(&self) {
        let Some(here) = self.spotify.lock().unwrap().take() else { return };
        if let Some(push) = here.push {
            push.stop();
        }
        navia_core::playlist_import::public::forget();
    }
}

#[derive(Default)]
struct Relay(Mutex<Option<Arc<dyn LiveListener>>>);

impl Relay {
    fn listener(&self) -> Option<Arc<dyn LiveListener>> {
        self.0.lock().unwrap().clone()
    }
}

impl LiveSink for Relay {
    fn playlist_synced(&self, playlist_id: &str, result: &Result<UpdateReport, UpdateError>) {
        if let Some(l) = self.listener() {
            l.on_playlist_synced(synced_row(playlist_id, result));
        }
    }
    fn liked_merged(&self, result: &Result<LikedReport, LikedError>) {
        if let Some(l) = self.listener() {
            l.on_liked_merged(liked_row(result));
        }
    }
    fn connected(&self, on: bool) {
        if let Some(l) = self.listener() {
            l.on_live(on);
        }
    }
}

#[uniffi::export(callback_interface)]
pub trait LiveListener: Send + Sync {
    fn on_playlist_synced(&self, row: PlaylistSyncedRow);
    fn on_liked_merged(&self, row: LikedMergeRow);
    fn on_live(&self, connected: bool);
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct SourceSyncRow {
    pub done: u32,
    /// 0 until the source has been read.
    pub of: u32,
}

#[uniffi::export]
impl NaviaCore {
    /// how far the sync of a playlist, or of Liked Songs (`spotify:liked`), has come while it runs.
    pub fn source_sync_progress(&self, key: String) -> Option<SourceSyncRow> {
        navia_core::playlist_import::progress::of(&key).map(|c| SourceSyncRow { done: c.done as u32, of: c.of as u32 })
    }

    pub fn spotify_connection(self: Arc<Self>, secrets: Box<dyn SecretStoreCallback>) -> Arc<SpotifyConnection> {
        let account = Arc::new(SpotifyAccount::new(ACCOUNTS, Some(Arc::new(KeychainSecrets(secrets))), &self.account_key).with_offline(self.client.offline_switch()));
        let library = Arc::new(SpotifyLibrary::new(account.clone(), SPOTIFY_PARTNER, SPOTIFY_WEB, Some(self.db.clone())));
        let relay = Arc::new(Relay::default());
        self.release_spotify();
        let live = self.external_allowed().then(|| {
            let core = Arc::downgrade(&self);
            LiveContext {
                db: self.db.clone(),
                syncer: Syncer::new(self.writer.clone(), self.db.clone(), SyncOptions::default()),
                deezer: Deezer::shared(),
                lib: library.clone(),
                reader: Arc::new(move || core.upgrade().filter(|c| !c.client.is_offline())?.spotify_reader().ok()),
                form: self.form_post(),
                sink: relay.clone(),
                dealer: Dealer::Resolve(live::APRESOLVE.into()),
            }
        });
        // public playlist searches kept for the account before are dropped.
        navia_core::playlist_import::public::forget();
        *self.spotify.lock().unwrap() = Some(SpotifyHere { account: account.clone(), library: library.clone(), live, push: None });
        Arc::new(SpotifyConnection { core: self, account, library, signing_in: Mutex::new(None), relay })
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl SpotifyConnection {
    pub async fn sign_in(&self, opener: Box<dyn LinkOpener>) -> Result<Vec<String>, ConnectFailure> {
        if !self.core.external_allowed() {
            return Err(ConnectFailure::Unavailable { message: "Test runs don't reach Spotify.".into() });
        }
        let account = self.account.clone();
        let task = self.core.spawn(async move { account.sign_in(REDIRECT_PORT, |link| opener.open_link(link.to_string())).await });
        let id = task.id();
        if let Some(older) = self.signing_in.lock().unwrap().replace(task.abort_handle()) {
            older.abort();
        }
        let done = task.await;
        let mut waiting = self.signing_in.lock().unwrap();
        if waiting.as_ref().is_some_and(|t| t.id() == id) {
            waiting.take();
        }
        drop(waiting);
        match done {
            Ok(result) => {
                let granted = result?;
                if let Some(push) = self.core.spotify.lock().unwrap().as_ref().and_then(|h| h.push.as_ref()) {
                    push.wake.notify_one();
                }
                Ok(granted)
            }
            Err(e) if e.is_cancelled() => Err(ConnectFailure::Canceled),
            Err(e) => Err(ConnectFailure::Unavailable { message: e.to_string() }),
        }
    }

    pub async fn account(&self) -> Result<SpotifyAccountRow, SyncFailure> {
        self.refuse_test_runs()?;
        let library = self.library.clone();
        let me = self.core.on_runtime(async move { library.me().await }).await??;
        Ok(SpotifyAccountRow { id: me.id, name: me.name, picture: me.picture })
    }

    pub async fn sign_out(&self) {
        let account = self.account.clone();
        let _ = self.core.spawn(async move { account.sign_out().await }).await;
        for info in sources::imported(&self.core.db) {
            if two_way::pair_state(&self.core.db, &info.playlist_id).is_some_and(|p| p.two_way) {
                let _ = two_way::set_two_way(&self.core.db, &info.playlist_id, false);
            }
        }
        if liked_sync::chosen_mode(&self.core.db) == LikedMode::TwoWay {
            let _ = liked_sync::set_mode(&self.core.db, LikedMode::Sync);
        }
    }
}

#[uniffi::export]
impl SpotifyConnection {
    pub fn signed_in(&self) -> bool {
        self.account.signed_in()
    }

    pub fn cancel_sign_in(&self) {
        if let Some(task) = self.signing_in.lock().unwrap().take() {
            task.abort();
        }
    }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct SpotifyAccountRow {
    pub id: String,
    pub name: String,
    pub picture: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct AccountPlaylistRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub owner_id: String,
    pub owner_name: String,
    pub owner_picture: Option<String>,
    pub picture: Option<String>,
    pub editable: bool,
    pub imported_as: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct AccountLibraryRow {
    pub playlists: Vec<AccountPlaylistRow>,
    pub liked_songs: Option<u32>,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum SyncFailure {
    #[error("this playlist isn't synced both ways with Spotify")]
    NotPaired,
    #[error("only the owner and collaborators can change this Spotify playlist")]
    ReadOnly,
    #[error("Spotify gave only part of the playlist")]
    Partial,
    #[error("the playlist changed meanwhile")]
    Changed,
    #[error("not signed in to Spotify")]
    SignedOut,
    #[error("Spotify is busy")]
    Busy { retry_at_ms: i64 },
    #[error("{message}")]
    Unavailable { message: String },
}

impl From<LibraryError> for SyncFailure {
    fn from(e: LibraryError) -> Self {
        match e {
            LibraryError::SignedOut => SyncFailure::SignedOut,
            LibraryError::Busy { retry_at_ms } => SyncFailure::Busy { retry_at_ms },
            e => SyncFailure::Unavailable { message: e.to_string() },
        }
    }
}

impl From<SyncError> for SyncFailure {
    fn from(e: SyncError) -> Self {
        match e {
            SyncError::NotPaired => SyncFailure::NotPaired,
            SyncError::ReadOnly => SyncFailure::ReadOnly,
            SyncError::Partial => SyncFailure::Partial,
            SyncError::Changed => SyncFailure::Changed,
            SyncError::Spotify(e) => e.into(),
            e => SyncFailure::Unavailable { message: e.to_string() },
        }
    }
}

impl From<&UpdateError> for SyncFailure {
    fn from(e: &UpdateError) -> Self {
        match e {
            UpdateError::SignedOut => SyncFailure::SignedOut,
            UpdateError::TwoWay(e) => e.clone().into(),
            e => SyncFailure::Unavailable { message: e.to_string() },
        }
    }
}

impl From<&LikedError> for SyncFailure {
    fn from(e: &LikedError) -> Self {
        match e {
            LikedError::Spotify(e) => e.clone().into(),
            e => SyncFailure::Unavailable { message: e.to_string() },
        }
    }
}

impl From<crate::NaviaError> for SyncFailure {
    fn from(e: crate::NaviaError) -> Self {
        SyncFailure::Unavailable { message: e.to_string() }
    }
}

#[derive(uniffi::Record, Clone, Copy, Debug, Default)]
pub struct ChangeCounts {
    pub added: u32,
    pub removed: u32,
    pub moved: u32,
}

fn counts(c: Counts) -> ChangeCounts {
    ChangeCounts { added: c.added as u32, removed: c.removed as u32, moved: c.moved as u32 }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MissingSongRow {
    pub remote_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_seconds: Option<u32>,
}

fn missing_row(e: &BaseEntry) -> MissingSongRow {
    MissingSongRow { remote_id: e.remote_id.clone().unwrap_or_default(), title: e.title.clone(), artists: e.artists.clone(), album: e.album.clone(), duration_seconds: e.duration_ms.map(|ms| ms / 1000) }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct SyncDoneRow {
    pub to_spotify: ChangeCounts,
    pub to_navia: ChangeCounts,
    pub not_in_library: u32,
    pub changes_nothing: bool,
}

fn done_row(r: &UpdateReport) -> SyncDoneRow {
    let to_navia = if r.received.is_empty() { Counts { added: r.added, ..Default::default() } } else { r.received };
    SyncDoneRow { to_spotify: counts(r.sent), to_navia: counts(to_navia), not_in_library: r.not_in_library as u32, changes_nothing: r.sent.is_empty() && to_navia.is_empty() }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct SyncProblemRow {
    pub message: String,
    pub signed_out: bool,
    pub busy_until_ms: Option<i64>,
}

fn problem_row(f: SyncFailure) -> SyncProblemRow {
    SyncProblemRow {
        signed_out: matches!(f, SyncFailure::SignedOut),
        busy_until_ms: if let SyncFailure::Busy { retry_at_ms } = f { Some(retry_at_ms) } else { None },
        message: f.to_string(),
    }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct PlaylistSyncedRow {
    pub playlist_id: String,
    pub done: Option<SyncDoneRow>,
    pub problem: Option<SyncProblemRow>,
}

fn synced_row(playlist_id: &str, result: &Result<UpdateReport, UpdateError>) -> PlaylistSyncedRow {
    match result {
        Ok(r) => PlaylistSyncedRow { playlist_id: playlist_id.to_string(), done: Some(done_row(r)), problem: None },
        Err(e) => PlaylistSyncedRow { playlist_id: playlist_id.to_string(), done: None, problem: Some(problem_row(e.into())) },
    }
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LikedModeRow {
    Off,
    Sync,
    TwoWay,
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct LikedMergeRow {
    pub starred: u32,
    pub unstarred: u32,
    pub liked: u32,
    pub unliked: u32,
    pub not_in_library: u32,
    pub problem: Option<SyncProblemRow>,
}

fn liked_row(result: &Result<LikedReport, LikedError>) -> LikedMergeRow {
    match result {
        Ok(r) => LikedMergeRow { starred: r.starred as u32, unstarred: r.unstarred as u32, liked: r.liked as u32, unliked: r.unliked as u32, not_in_library: r.not_in_library as u32, problem: None },
        Err(e) => LikedMergeRow { problem: Some(problem_row(e.into())), ..Default::default() },
    }
}

#[derive(uniffi::Enum, Clone, Debug)]
pub enum TwoWayRow {
    Song { song_id: String },
    Missing { song: MissingSongRow },
}

impl SpotifyConnection {
    fn refuse_test_runs(&self) -> Result<(), SyncFailure> {
        if self.core.external_allowed() { Ok(()) } else { Err(SyncFailure::Unavailable { message: "Test runs don't reach Spotify.".into() }) }
    }

    fn context(&self) -> Result<LiveContext, SyncFailure> {
        self.refuse_test_runs()?;
        self.core.live_context().ok_or(SyncFailure::Unavailable { message: "Spotify isn't connected here.".into() })
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl SpotifyConnection {
    pub async fn library(&self) -> Result<AccountLibraryRow, SyncFailure> {
        self.refuse_test_runs()?;
        let (library, db) = (self.library.clone(), self.core.db.clone());
        let all = self.core.on_runtime(async move { library.playlists().await }).await??;
        let playlists = all
            .playlists
            .into_iter()
            .map(|p| {
                let imported_as = sources::imported_from(&db, Service::Spotify, &p.id).map(|i| i.playlist_id);
                AccountPlaylistRow { id: p.id, name: p.name, description: p.description, owner_id: p.owner_id, owner_name: p.owner_name, owner_picture: p.owner_picture, picture: p.picture, editable: p.editable, imported_as }
            })
            .collect();
        Ok(AccountLibraryRow { playlists, liked_songs: all.liked_songs })
    }

    pub async fn sync_now(&self, playlist_id: String) -> Result<SyncDoneRow, SyncFailure> {
        let cx = self.context()?;
        let done = self.core.on_runtime(async move { live::sync_playlist(&cx, &playlist_id).await }).await?;
        done.as_ref().map(done_row).map_err(SyncFailure::from)
    }

    pub async fn sync_after_edit(&self, playlist_id: String) -> Result<Option<SyncDoneRow>, SyncFailure> {
        let Ok(cx) = self.context() else { return Ok(None) };
        let done = self.core.on_runtime(async move { live::after_edit(&cx, &playlist_id).await }).await?;
        done.map(|d| d.as_ref().map(done_row).map_err(SyncFailure::from)).transpose()
    }

    pub async fn set_liked_mode(&self, mode: LikedModeRow, once: bool) -> Result<LikedMergeRow, SyncFailure> {
        let cx = self.context()?;
        let next = match mode {
            LikedModeRow::Off => LikedMode::Off,
            LikedModeRow::Sync => LikedMode::Sync,
            LikedModeRow::TwoWay => LikedMode::TwoWay,
        };
        if !once {
            liked_sync::set_mode(&cx.db, next).map_err(|e| SyncFailure::Unavailable { message: e.to_string() })?;
            if next == LikedMode::Off {
                return Ok(LikedMergeRow::default());
            }
        }
        let pass = if once { Pass::Once } else { Pass::Full };
        let done = self.core.on_runtime(async move { live::merge_liked(&cx, pass).await }).await?;
        done.as_ref().map_err(SyncFailure::from)?;
        Ok(liked_row(&done))
    }

    /// whether the Spotify playlist a two-way playlist syncs with is public, `None` unless this account owns it.
    pub async fn public_on_spotify(&self, playlist_id: String) -> Result<Option<bool>, SyncFailure> {
        self.refuse_test_runs()?;
        let (library, db) = (self.library.clone(), self.core.db.clone());
        Ok(self.core.on_runtime(async move { spotify_sync::public_on_spotify(&db, &library, &playlist_id).await }).await??)
    }

    pub async fn set_public_on_spotify(&self, playlist_id: String, make_public: bool) -> Result<(), SyncFailure> {
        self.refuse_test_runs()?;
        let (library, db) = (self.library.clone(), self.core.db.clone());
        Ok(self.core.on_runtime(async move { spotify_sync::set_public_on_spotify(&db, &library, &playlist_id, make_public).await }).await??)
    }

    pub async fn merge_liked_now(&self) -> Result<LikedMergeRow, SyncFailure> {
        let cx = self.context()?;
        let done = self.core.on_runtime(async move { live::merge_liked(&cx, Pass::Full).await }).await?;
        done.as_ref().map_err(SyncFailure::from)?;
        Ok(liked_row(&done))
    }
}

#[uniffi::export]
impl SpotifyConnection {
    pub fn start_live(&self, listener: Box<dyn LiveListener>) {
        *self.relay.0.lock().unwrap() = Some(Arc::from(listener));
        let mut here = self.core.spotify.lock().unwrap();
        let Some(here) = here.as_mut().filter(|h| Arc::ptr_eq(&h.account, &self.account)) else { return };
        if let (Some(cx), None) = (here.live.clone(), here.push.as_ref()) {
            here.push = Some(live::spawn(&self.core.runtime_handle(), cx));
        }
    }

    pub fn stop_live(&self) {
        if let Some(push) = self.core.spotify.lock().unwrap().as_mut().filter(|h| Arc::ptr_eq(&h.account, &self.account)).and_then(|h| h.push.take()) {
            push.stop();
        }
    }

    pub fn liked_mode(&self) -> LikedModeRow {
        match liked_sync::mode(&self.core.db) {
            LikedMode::Off => LikedModeRow::Off,
            LikedMode::Sync => LikedModeRow::Sync,
            LikedMode::TwoWay => LikedModeRow::TwoWay,
        }
    }

    pub fn set_two_way(&self, playlist_id: String, on: bool) -> Result<(), crate::NaviaError> {
        two_way::set_two_way(&self.core.db, &playlist_id, on).map_err(|e| crate::NaviaError::Failed { message: e.to_string() })
    }

    pub fn is_two_way(&self, playlist_id: String) -> bool {
        two_way::pair_state(&self.core.db, &playlist_id).is_some_and(|p| p.two_way)
    }

    pub fn rows(&self, playlist_id: String) -> Vec<TwoWayRow> {
        let songs: Vec<String> = self.core.db.playlist(&playlist_id).ok().flatten().map(|p| p.entry.into_iter().map(|s| s.id).collect()).unwrap_or_default();
        two_way::rows(&two_way::base(&self.core.db, &playlist_id), &songs)
            .into_iter()
            .map(|r| match r {
                Row::Song(song_id) => TwoWayRow::Song { song_id },
                Row::Missing(e) => TwoWayRow::Missing { song: missing_row(&e) },
            })
            .collect()
    }

    pub fn remove_missing(&self, playlist_id: String, remote_id: String) -> Result<(), crate::NaviaError> {
        two_way::hide_placeholder(&self.core.db, &playlist_id, &remote_id).map_err(|e| crate::NaviaError::Failed { message: e.to_string() })
    }
}
