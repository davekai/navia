
use std::sync::{Arc, Mutex};

use navia_core::deezer::{Deezer, UserAction};
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::playlist_import::spotify::{SPOTIFY_API, SPOTIFY_PARTNER, SPOTIFY_WEB};
use navia_core::playlist_import::live;
use navia_core::playlist_import::sync::{self, SourceInfo, UpdateError, UpdateReport};
use navia_core::playlist_import::{self, Candidate, Confidence, Cover, ImportError, Progress, Reason, Resolved, Service, SourcePlaylist, Spotify, TrackMatch};
use tokio::task::AbortHandle;

use crate::core_api::NaviaCore;
use crate::{NaviaError, SongRow, song_row};

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ImportFailure {
    #[error("this isn't a link to a Deezer or Spotify playlist")]
    BadLink,
    #[error("this playlist is private or no longer exists")]
    NotFound,
    #[error("can't read this playlist: {message}")]
    Unreadable { message: String },
    #[error("{message}")]
    Unavailable { message: String },
    #[error("the import was stopped")]
    Canceled,
}

impl From<ImportError> for ImportFailure {
    fn from(e: ImportError) -> Self {
        match e {
            ImportError::BadLink => ImportFailure::BadLink,
            ImportError::NotFound => ImportFailure::NotFound,
            ImportError::Unreadable(message) => ImportFailure::Unreadable { message },
            e => ImportFailure::Unavailable { message: e.to_string() },
        }
    }
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportService {
    Deezer,
    Spotify,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct ImportTrackRow {
    pub index: u32,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_seconds: Option<u32>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct ImportPlaylistRow {
    pub service: ImportService,
    pub title: String,
    pub creator: String,
    pub description: String,
    pub total: u32,
    pub picture_url: Option<String>,
    pub truncated: bool,
    pub shortfall: Option<ImportShortfall>,
    pub tracks: Vec<ImportTrackRow>,
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportShortfall {
    Limited { retry_at_ms: Option<i64> },
    Unavailable,
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchConfidence {
    Exact,
    Likely,
    Unsure,
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchReason {
    Isrc,
    IsrcLengthDiffers,
    SameAlbum,
    TitleArtistLength,
    AlbumContext,
    LooseTitle,
    OtherArtist,
    LengthDiffers,
    GuestDiffers,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MatchCandidateRow {
    pub song: SongRow,
    pub confidence: MatchConfidence,
    pub reason: MatchReason,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct ImportMatchRow {
    pub index: u32,
    pub found: Option<MatchCandidateRow>,
    pub candidates: Vec<MatchCandidateRow>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct LookupRow {
    pub asked: u32,
    pub found: u32,
    pub not_needed: u32,
    pub left_out: u32,
    pub stopped: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct ImportMatchResult {
    pub rows: Vec<ImportMatchRow>,
    pub lookups: LookupRow,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct ImportPlanRow {
    pub name: String,
    pub description: String,
    pub public: bool,
    pub song_ids: Vec<String>,
    pub exact: u32,
    pub likely: u32,
    pub unsure: u32,
    pub missing: u32,
}

#[uniffi::export(callback_interface)]
pub trait ImportListener: Send + Sync {
    fn on_lookup(&self, done: u32, total: u32);
    fn on_match(&self, row: ImportMatchRow);
}

fn confidence(c: Confidence) -> MatchConfidence {
    match c {
        Confidence::Exact => MatchConfidence::Exact,
        Confidence::Likely => MatchConfidence::Likely,
        Confidence::Unsure => MatchConfidence::Unsure,
    }
}

fn reason(r: Reason) -> MatchReason {
    match r {
        Reason::Isrc => MatchReason::Isrc,
        Reason::IsrcLengthDiffers => MatchReason::IsrcLengthDiffers,
        Reason::SameAlbum => MatchReason::SameAlbum,
        Reason::TitleArtistLength => MatchReason::TitleArtistLength,
        Reason::AlbumContext => MatchReason::AlbumContext,
        Reason::LooseTitle => MatchReason::LooseTitle,
        Reason::OtherArtist => MatchReason::OtherArtist,
        Reason::LengthDiffers => MatchReason::LengthDiffers,
        Reason::GuestDiffers => MatchReason::GuestDiffers,
    }
}

fn candidate_row(c: &Candidate) -> MatchCandidateRow {
    MatchCandidateRow { song: song_row(Some(c.rowid), c.song.clone()), confidence: confidence(c.confidence), reason: reason(c.reason) }
}

fn match_row(index: usize, m: &TrackMatch) -> ImportMatchRow {
    ImportMatchRow { index: index as u32, found: m.found.as_ref().map(candidate_row), candidates: m.candidates.iter().map(candidate_row).collect() }
}

fn playlist_row(p: &SourcePlaylist) -> ImportPlaylistRow {
    ImportPlaylistRow {
        service: match p.service {
            playlist_import::Service::Deezer => ImportService::Deezer,
            playlist_import::Service::Spotify => ImportService::Spotify,
        },
        title: p.title.clone(),
        creator: p.creator.clone(),
        description: p.description.clone(),
        total: p.total,
        picture_url: p.picture.clone(),
        truncated: p.truncated,
        shortfall: p.shortfall.map(|s| match s {
            playlist_import::Shortfall::Limited { retry_at_ms } => ImportShortfall::Limited { retry_at_ms },
            playlist_import::Shortfall::Unavailable => ImportShortfall::Unavailable,
        }),
        tracks: p
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| ImportTrackRow { index: i as u32, title: t.title.clone(), artists: t.artists.clone(), album: t.album.clone(), duration_seconds: t.duration_s })
            .collect(),
    }
}

#[derive(Default)]
struct Held {
    playlist: Option<SourcePlaylist>,
    matches: Vec<TrackMatch>,
    running: Option<AbortHandle>,
}

#[derive(uniffi::Object)]
pub struct PlaylistImport {
    core: Arc<NaviaCore>,
    held: Arc<Mutex<Held>>,
}

#[uniffi::export]
impl NaviaCore {
    pub fn playlist_import(self: Arc<Self>) -> Arc<PlaylistImport> {
        Arc::new(PlaylistImport { core: self, held: Arc::default() })
    }
}

impl PlaylistImport {
    async fn run<T: Send + 'static>(&self, f: impl std::future::Future<Output = T> + Send + 'static) -> Result<T, ImportFailure> {
        let task = self.core.spawn(f);
        self.held.lock().unwrap().running = Some(task.abort_handle());
        let out = task.await;
        self.held.lock().unwrap().running = None;
        out.map_err(|e| if e.is_cancelled() { ImportFailure::Canceled } else { ImportFailure::Unavailable { message: e.to_string() } })
    }

    fn plan_for(&self, name: &str, description: &str, public: bool, take_unsure: &[u32]) -> playlist_import::ImportPlan {
        let take: Vec<usize> = take_unsure.iter().map(|i| *i as usize).collect();
        playlist_import::plan(name, description, public, &self.held.lock().unwrap().matches, &take)
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl PlaylistImport {
    pub async fn read(&self, link: String) -> Result<ImportPlaylistRow, ImportFailure> {
        if !self.core.external_allowed() {
            return Err(ImportFailure::Unavailable { message: "Test runs don't reach Deezer or Spotify.".into() });
        }
        let db = self.core.db.clone();
        let spotify = Spotify::new(SPOTIFY_WEB, SPOTIFY_API, SPOTIFY_PARTNER, Some(db.clone())).map(|s| self.core.with_account(s))?;
        let playlist = self.run(async move { playlist_import::fetch_with(&link, Deezer::shared(), &spotify, UserAction::by_listener()).await }).await??;
        let row = playlist_row(&playlist);
        let mut held = self.held.lock().unwrap();
        held.playlist = Some(playlist);
        held.matches.clear();
        Ok(row)
    }

    pub async fn match_songs(&self, listener: Box<dyn ImportListener>) -> Result<ImportMatchResult, ImportFailure> {
        let Some(mut playlist) = self.held.lock().unwrap().playlist.clone() else { return Err(ImportFailure::Unavailable { message: "No playlist has been read yet.".into() }) };
        let db = self.core.db.clone();
        let listener: Arc<dyn ImportListener> = Arc::from(listener);
        let (matches, report) = self
            .run(async move {
                let service = playlist.service;
                playlist_import::match_playlist(&db, Deezer::shared(), service, &mut playlist.tracks, UserAction::by_listener(), |p| match p {
                    Progress::Track(i, m) => listener.on_match(match_row(i, m)),
                    Progress::Lookups { done, of } => listener.on_lookup(done as u32, of as u32),
                    Progress::Settled { .. } => {}
                })
                .await
            })
            .await?;
        let rows = matches.iter().enumerate().map(|(i, m)| match_row(i, m)).collect();
        self.held.lock().unwrap().matches = matches;
        Ok(ImportMatchResult {
            rows,
            lookups: LookupRow {
                asked: report.asked as u32,
                found: report.found as u32,
                not_needed: report.not_needed as u32,
                left_out: report.left_out as u32,
                stopped: report.stopped.map(|e| e.to_string()),
            },
        })
    }

    pub fn plan(&self, name: String, description: String, public: bool, take_unsure: Vec<u32>) -> ImportPlanRow {
        let p = self.plan_for(&name, &description, public, &take_unsure);
        ImportPlanRow { name: p.name, description: p.description, public: p.public, song_ids: p.song_ids, exact: p.exact as u32, likely: p.likely as u32, unsure: p.unsure as u32, missing: p.missing as u32 }
    }

    pub fn name_taken(&self, name: String) -> bool {
        playlist_import::name_taken(&self.core.db, &name)
    }

    pub async fn create(&self, name: String, description: String, public: bool, take_unsure: Vec<u32>, sync: bool, profile: Option<ProfileRefRow>) -> ImportCreated {
        let plan = self.plan_for(&name, &description, public, &take_unsure);
        let source = self.held.lock().unwrap().playlist.clone();
        let (client, db, form) = (self.core.writer.clone(), self.core.db.clone(), self.core.form_post());
        let done = self
            .run(async move {
                let syncer = Syncer::new(client, db.clone(), SyncOptions::default());
                let id = playlist_import::create(&syncer, &plan, form).await?;
                let mut cover = Cover::None;
                if let (Some(id), Some(source)) = (&id, &source) {
                    let record = sync::Record { playlist_id: id, source, owner_picture: profile.as_ref().and_then(|p| p.picture.as_deref()), profile_id: profile.as_ref().map(|p| p.id.as_str()), sync };
                    sync::record(&db, &record)?;
                    cover = playlist_import::set_cover(&syncer, id, source).await;
                }
                Ok::<_, navia_core::Error>((id, cover))
            })
            .await;
        let failed = |problem: String| ImportCreated { id: None, problem: Some(problem), cover_problem: None };
        match done {
            Ok(Ok((id, cover))) => ImportCreated { id, problem: None, cover_problem: cover_problem(cover) },
            Ok(Err(navia_core::Error::WritesDisabled { .. })) => failed("Test and read-only runs can't create playlists.".to_string()),
            Ok(Err(e)) => failed(format!("Couldn't create the playlist: {e}")),
            Err(e) => failed(e.to_string()),
        }
    }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct ImportCreated {
    pub id: Option<String>,
    pub problem: Option<String>,
    pub cover_problem: Option<String>,
}

fn cover_problem(cover: Cover) -> Option<String> {
    match cover {
        Cover::Failed(why) => Some(why),
        Cover::None | Cover::Set => None,
    }
}

#[uniffi::export]
impl PlaylistImport {
    pub fn cancel(&self) {
        if let Some(task) = self.held.lock().unwrap().running.take() {
            task.abort();
        }
    }
}

pub(crate) fn service_row(s: Service) -> ImportService {
    match s {
        Service::Deezer => ImportService::Deezer,
        Service::Spotify => ImportService::Spotify,
    }
}

/// the public web page of a playlist imported from `service`.
#[uniffi::export]
pub fn playlist_source_link(service: ImportService, source_id: String) -> String {
    service_core(service).playlist_link(&source_id)
}

fn service_core(s: ImportService) -> Service {
    match s {
        ImportService::Deezer => Service::Deezer,
        ImportService::Spotify => Service::Spotify,
    }
}

#[derive(uniffi::Enum, Clone, Debug)]
pub enum LinkRow {
    Playlist { service: ImportService, id: String },
    Profile { service: ImportService, id: String },
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct ProfileRefRow {
    pub id: String,
    pub picture: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct PlaylistSourceRow {
    pub playlist_id: String,
    pub service: ImportService,
    pub source_id: String,
    pub name: String,
    pub owner_name: String,
    pub owner_picture: Option<String>,
    pub profile_id: Option<String>,
    pub sync: bool,
    pub updated_ms: i64,
    pub handled: u32,
}

fn source_row(i: SourceInfo) -> PlaylistSourceRow {
    PlaylistSourceRow { playlist_id: i.playlist_id, service: service_row(i.service), source_id: i.source_id, name: i.name, owner_name: i.owner_name, owner_picture: i.owner_picture, profile_id: i.profile_id, sync: i.sync, updated_ms: i.updated_ms, handled: i.handled }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct SourceUpdateRow {
    pub playlist_id: String,
    pub new_on_source: u32,
    pub added: u32,
    pub not_in_library: u32,
    pub unsure: u32,
    pub shortfall: Option<ImportShortfall>,
    pub problem: Option<String>,
    pub sent_added: u32,
    pub sent_removed: u32,
    pub signed_out: bool,
}

fn shortfall_row(s: playlist_import::Shortfall) -> ImportShortfall {
    match s {
        playlist_import::Shortfall::Limited { retry_at_ms } => ImportShortfall::Limited { retry_at_ms },
        playlist_import::Shortfall::Unavailable => ImportShortfall::Unavailable,
    }
}

pub(crate) fn update_row(playlist_id: &str, result: &Result<UpdateReport, UpdateError>) -> SourceUpdateRow {
    match result {
        Ok(r) => SourceUpdateRow {
            playlist_id: playlist_id.to_string(),
            new_on_source: r.new_on_source as u32,
            added: r.added as u32,
            not_in_library: r.not_in_library as u32,
            unsure: r.unsure as u32,
            shortfall: r.shortfall.map(shortfall_row),
            problem: None,
            sent_added: r.sent.added as u32,
            sent_removed: r.sent.removed as u32,
            signed_out: false,
        },
        Err(e) => SourceUpdateRow {
            playlist_id: playlist_id.to_string(),
            new_on_source: 0,
            added: 0,
            not_in_library: 0,
            unsure: 0,
            shortfall: None,
            problem: Some(e.to_string()),
            sent_added: 0,
            sent_removed: 0,
            signed_out: matches!(e, UpdateError::SignedOut | UpdateError::TwoWay(navia_core::playlist_import::spotify_sync::SyncError::Spotify(navia_core::playlist_import::spotify_library::LibraryError::SignedOut))),
        },
    }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct LinkedProfileRow {
    pub service: ImportService,
    pub id: String,
    pub name: String,
    pub picture: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct BatchItem {
    pub service: ImportService,
    pub source_id: String,
    #[uniffi(default = false)]
    pub sync: bool,
    #[uniffi(default = false)]
    pub two_way: bool,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct BatchResultRow {
    pub index: u32,
    pub playlist_id: Option<String>,
    pub name: String,
    pub total: u32,
    pub found: u32,
    pub not_in_library: u32,
    pub unsure: u32,
    pub problem: Option<String>,
    pub cover_problem: Option<String>,
}

#[uniffi::export(callback_interface)]
pub trait SourceListener: Send + Sync {
    fn on_progress(&self, index: u32, matched: u32, total: u32);
    fn on_imported(&self, row: BatchResultRow);
    fn on_updated(&self, row: SourceUpdateRow);
}

fn keep(item: &BatchItem) -> sync::Keep {
    match (item.two_way, item.sync) {
        (true, _) => sync::Keep::TwoWay,
        (false, true) => sync::Keep::Sync,
        (false, false) => sync::Keep::Once,
    }
}

impl NaviaCore {
    pub(crate) fn spotify_reader(&self) -> Result<Spotify, NaviaError> {
        Spotify::new(SPOTIFY_WEB, SPOTIFY_API, SPOTIFY_PARTNER, Some(self.db.clone())).map(|s| self.with_account(s)).map_err(|e| NaviaError::Failed { message: e.to_string() })
    }

    fn external_or_refuse(&self) -> Result<(), NaviaError> {
        if self.external_allowed() { Ok(()) } else { Err(NaviaError::Failed { message: "Test runs don't reach Deezer or Spotify.".into() }) }
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl NaviaCore {
    pub async fn read_import_link(&self, link: String) -> Result<LinkRow, ImportFailure> {
        let resolved = self.on_runtime(async move { playlist_import::resolve(&link).await }).await.map_err(|e| ImportFailure::Unavailable { message: e.to_string() })??;
        Ok(match resolved {
            Resolved::Playlist { service, id } => LinkRow::Playlist { service: service_row(service), id },
            Resolved::Profile { service, id } => LinkRow::Profile { service: service_row(service), id },
        })
    }

    pub async fn import_playlists(&self, items: Vec<BatchItem>, profile: Option<ProfileRefRow>, listener: Box<dyn SourceListener>) -> Result<Vec<BatchResultRow>, NaviaError> {
        self.external_or_refuse()?;
        let (client, db, form, spotify) = (self.writer.clone(), self.db.clone(), self.form_post(), self.spotify_reader()?);
        let listener: std::sync::Arc<dyn SourceListener> = std::sync::Arc::from(listener);
        self.on_runtime(async move {
            let syncer = Syncer::new(client, db.clone(), SyncOptions::default());
            let mut out = Vec::new();
            for (index, item) in items.into_iter().enumerate() {
                let index = index as u32;
                let mut matched = 0u32;
                let l = listener.clone();
                let by = profile.as_ref().map(|p| (p.id.as_str(), p.picture.as_deref()));
                let done = sync::import_whole(&syncer, &db, Deezer::shared(), &spotify, service_core(item.service), &item.source_id, by, keep(&item), form, |p| {
                    if let Progress::Track(..) = p {
                        matched += 1;
                        l.on_progress(index, matched, 0);
                    }
                })
                .await;
                let row = match done {
                    Ok(d) => BatchResultRow { index, playlist_id: d.playlist_id, name: d.source.title.clone(), total: d.source.tracks.len() as u32, found: d.found as u32, not_in_library: d.not_in_library as u32, unsure: d.unsure as u32, problem: None, cover_problem: cover_problem(d.cover) },
                    Err(e) => BatchResultRow { index, playlist_id: None, name: String::new(), total: 0, found: 0, not_in_library: 0, unsure: 0, problem: Some(e.to_string()), cover_problem: None },
                };
                listener.on_imported(row.clone());
                out.push(row);
            }
            out
        })
        .await
    }

    pub async fn update_from_source(&self, playlist_id: String) -> Result<SourceUpdateRow, NaviaError> {
        self.external_or_refuse()?;
        if let Some(cx) = self.live_context() {
            return self.on_runtime(async move { update_row(&playlist_id, &live::sync_playlist(&cx, &playlist_id).await) }).await;
        }
        let (client, db, form, spotify) = (self.writer.clone(), self.db.clone(), self.form_post(), self.spotify_reader()?);
        self.on_runtime(async move {
            let result = sync::update(&Syncer::new(client, db.clone(), SyncOptions::default()), &db, Deezer::shared(), &spotify, &playlist_id, form, |_| {}).await;
            update_row(&playlist_id, &result)
        })
        .await
    }

    pub async fn refresh_linked_playlists(&self) {
        if !self.external_allowed() {
            return;
        }
        if let Some(cx) = self.live_context() {
            let _ = self.on_runtime(async move { live::refresh_linked(&cx).await }).await;
        }
    }

    pub async fn update_all_from_sources(&self, listener: Box<dyn SourceListener>) -> Result<Vec<SourceUpdateRow>, NaviaError> {
        self.external_or_refuse()?;
        if let Some(cx) = self.live_context() {
            return self
                .on_runtime(async move {
                    let mut out = Vec::new();
                    for info in sync::synced(&cx.db) {
                        let row = update_row(&info.playlist_id, &live::sync_playlist(&cx, &info.playlist_id).await);
                        listener.on_updated(row.clone());
                        out.push(row);
                    }
                    out
                })
                .await;
        }
        let (client, db, form, spotify) = (self.writer.clone(), self.db.clone(), self.form_post(), self.spotify_reader()?);
        self.on_runtime(async move {
            let done = sync::update_all(&Syncer::new(client, db.clone(), SyncOptions::default()), &db, Deezer::shared(), &spotify, form, |info, r| listener.on_updated(update_row(&info.playlist_id, r))).await;
            done.iter().map(|(id, r)| update_row(id, r)).collect()
        })
        .await
    }

    pub async fn fill_owner_picture(&self, playlist_id: String) -> Option<String> {
        static ASKED: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
        if let Some(have) = sync::source_info(&self.db, &playlist_id).and_then(|i| i.owner_picture) {
            return Some(have);
        }
        if !self.external_allowed() || !ASKED.get_or_init(Default::default).lock().unwrap().insert(playlist_id.clone()) {
            return None;
        }
        let (db, spotify) = (self.db.clone(), self.spotify_reader().ok()?);
        self.on_runtime(async move { sync::fill_owner_picture(&db, &spotify, &playlist_id).await }).await.ok().flatten()
    }
}

#[uniffi::export]
impl NaviaCore {
    pub fn playlist_source(&self, playlist_id: String) -> Option<PlaylistSourceRow> {
        sync::source_info(&self.db, &playlist_id).map(source_row)
    }

    pub fn imported_from(&self, service: ImportService, source_id: String) -> Option<PlaylistSourceRow> {
        sync::imported_from(&self.db, service_core(service), &source_id).map(source_row)
    }

    pub fn imported_playlists(&self) -> Vec<PlaylistSourceRow> {
        sync::imported(&self.db).into_iter().map(source_row).collect()
    }

    pub fn synced_playlists(&self) -> Vec<PlaylistSourceRow> {
        sync::synced(&self.db).into_iter().map(source_row).collect()
    }

    pub fn set_syncing(&self, playlist_id: String, on: bool) -> Result<(), NaviaError> {
        Ok(sync::set_sync(&self.db, &playlist_id, on)?)
    }

    pub fn linked_profile(&self) -> Option<LinkedProfileRow> {
        let p = sync::linked_profile(&self.db)?;
        let service = if p.service == "deezer" { ImportService::Deezer } else { ImportService::Spotify };
        Some(LinkedProfileRow { service, id: p.id, name: p.name, picture: p.picture })
    }

    pub fn set_linked_profile(&self, profile: Option<LinkedProfileRow>) -> Result<(), NaviaError> {
        let p = profile.map(|p| sync::LinkedProfile { service: match p.service { ImportService::Deezer => "deezer", ImportService::Spotify => "spotify" }.into(), id: p.id, name: p.name, picture: p.picture });
        Ok(sync::set_linked_profile(&self.db, p.as_ref())?)
    }
}

/// what a pasted text looks like before it's read: its service, and whether it's someone's profile.
#[derive(uniffi::Record)]
pub struct ImportLinkKind {
    pub service: ImportService,
    pub profile: bool,
}

/// reads a pasted link without following it (`navia_core::playlist_import::link::parse`). none when it can't be one.
#[uniffi::export]
pub fn import_link_guess(text: String) -> Option<ImportLinkKind> {
    navia_core::playlist_import::link::parse(&text).ok().map(|l| ImportLinkKind { service: service_row(l.service()), profile: l.is_profile() })
}
