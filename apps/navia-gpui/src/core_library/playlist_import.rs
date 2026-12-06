//! importing a playlist from a Deezer or Spotify link, for the import dialog.

use std::sync::Arc;

use std::collections::{HashMap, HashSet};

use navia_core::deezer::{Deezer, UserAction};
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::playlist_import::spotify::{SPOTIFY_API, SPOTIFY_PARTNER, SPOTIFY_WEB};
use navia_core::playlist_import::sync::{self as sources, Keep, SourceInfo, UpdateReport};
use navia_core::playlist_import::{Progress, Service, Spotify};

use super::{CoreLibrary, create_message, external_allowed};
use crate::core_player::CoreEvent;

/// where a playlist import is.
#[derive(Clone, Debug, PartialEq)]
pub enum ImportPhase {
    Reading,
    /// tracks being given an ISRC from Deezer: (done, of). rows keep filling meanwhile.
    LookingUp(usize, usize),
    Matching,
    Review,
    Creating,
    Failed(navia_core::playlist_import::ImportError),
}

/// one playlist import, from the link to the review (`navia_core::playlist_import`).
pub struct PlaylistImport {
    pub phase: ImportPhase,
    pub playlist: Option<navia_core::playlist_import::SourcePlaylist>,
    /// by track index, filled as each is matched.
    pub matches: Vec<Option<navia_core::playlist_import::TrackMatch>>,
    /// what the Deezer lookups did, once matching is done.
    pub lookups: Option<navia_core::playlist_import::LookupReport>,
    task: Option<tokio::task::AbortHandle>,
}

impl CoreLibrary {
    /// starts importing the playlist a pasted link points at, in place of any import under way.
    /// Deezer is asked even with its switch off: the listener started this. each step sends
    /// `CoreEvent::Refreshed`, read it with [`Self::with_playlist_import`].
    pub fn start_playlist_import(self: &Arc<Self>, link: String) {
        use navia_core::playlist_import::{self as import, ImportError};
        self.cancel_playlist_import();
        *self.import.lock().unwrap() = Some(PlaylistImport { phase: ImportPhase::Reading, playlist: None, matches: Vec::new(), lookups: None, task: None });
        let (this, db, state, spotify) = (self.clone(), self.db.clone(), self.import.clone(), self.spotify_reader());
        let set = move |f: &dyn Fn(&mut PlaylistImport)| {
            if let Some(run) = state.lock().unwrap().as_mut() {
                f(run);
            }
        };
        let task = self.rt.spawn(async move {
            let deezer = Deezer::shared();
            let action = UserAction::by_listener();
            let read = match spotify {
                Some(spotify) if external_allowed() => import::fetch_with(&link, deezer, &spotify, action).await,
                Some(_) => Err(ImportError::Connection("test runs don't reach Deezer or Spotify".into())),
                None => Err(ImportError::Connection("couldn't start the Spotify reader".into())),
            };
            let mut playlist = match read {
                Ok(p) => p,
                Err(e) => {
                    set(&|run| run.phase = ImportPhase::Failed(e.clone()));
                    this.send(CoreEvent::Refreshed);
                    return;
                }
            };
            let count = playlist.tracks.len();
            set(&|run| {
                run.playlist = Some(playlist.clone());
                run.matches = vec![None; count];
                run.phase = ImportPhase::Matching;
            });
            this.send(CoreEvent::Refreshed);
            let service = playlist.service;
            let (_, report) = import::match_playlist(&db, deezer, service, &mut playlist.tracks, action, |p| {
                match p {
                    import::Progress::Track(i, m) => set(&|run| {
                        if let Some(slot) = run.matches.get_mut(i) {
                            *slot = Some(m.clone());
                        }
                    }),
                    import::Progress::Lookups { done, of } => set(&|run| run.phase = ImportPhase::LookingUp(done, of)),
                    import::Progress::Settled { .. } => return,
                }
                this.send(CoreEvent::Refreshed);
            })
            .await;
            set(&|run| run.lookups = Some(report.clone()));
            set(&|run| {
                run.phase = ImportPhase::Review;
                run.task = None;
            });
            this.send(CoreEvent::Refreshed);
        });
        if let Some(run) = self.import.lock().unwrap().as_mut() {
            run.task = Some(task.abort_handle());
        }
    }

    /// reads the import under way without copying it.
    pub fn with_playlist_import<R>(&self, f: impl FnOnce(&PlaylistImport) -> R) -> Option<R> {
        self.import.lock().unwrap().as_ref().map(f)
    }

    /// what Create would make, without writing: exact and likely songs, plus the unsure ones at these track indexes.
    pub fn playlist_import_plan(&self, name: &str, description: &str, public: bool, take_unsure: &[usize]) -> Option<navia_core::playlist_import::ImportPlan> {
        self.with_playlist_import(|run| {
            let matches: Vec<navia_core::playlist_import::TrackMatch> = run.matches.iter().map(|m| m.clone().unwrap_or_default()).collect();
            navia_core::playlist_import::plan(name, description, public, &matches, take_unsure)
        })
    }

    /// stops the import and frees what it read: the dialog was closed.
    pub fn cancel_playlist_import(&self) {
        if let Some(run) = self.import.lock().unwrap().take()
            && let Some(task) = run.task
        {
            task.abort();
        }
    }

    /// creates the planned playlist and sends `PlaylistCreated`, which ends the import, or `PlaylistCreateFailed`.
    /// `sync` keeps it updated from its source, `profile` is (id, picture link) of the profile it was picked from.
    /// a read-only run is refused by the client.
    pub fn create_imported_playlist(self: &Arc<Self>, name: String, description: String, public: bool, take_unsure: Vec<usize>, sync: bool, profile: Option<(String, Option<String>)>) {
        let Some(plan) = self.playlist_import_plan(&name, &description, public, &take_unsure) else { return };
        let source = self.with_playlist_import(|run| run.playlist.clone()).flatten();
        if let Some(run) = self.import.lock().unwrap().as_mut() {
            run.phase = ImportPhase::Creating;
        }
        let (this, client, db, form) = (self.clone(), self.client.clone(), self.db.clone(), self.form_post());
        self.rt.spawn(async move {
            let syncer = Syncer::new(client, db.clone(), SyncOptions::default());
            let created = navia_core::playlist_import::create(&syncer, &plan, form).await;
            if let (Ok(Some(id)), Some(source)) = (&created, &source) {
                let record = sources::Record { playlist_id: id, source, owner_picture: profile.as_ref().and_then(|p| p.1.as_deref()), profile_id: profile.as_ref().map(|p| p.0.as_str()), sync };
                if let Err(e) = sources::record(&db, &record) {
                    eprintln!("navia: couldn't keep where the playlist came from: {e}");
                }
                if let navia_core::playlist_import::Cover::Failed(why) = navia_core::playlist_import::set_cover(&syncer, id, source).await {
                    eprintln!("navia: the imported playlist's image wasn't set: {why}");
                }
            }
            let event = match created {
                Ok(id) => {
                    this.cancel_playlist_import();
                    CoreEvent::PlaylistCreated { id: id.unwrap_or_default(), name: plan.name.clone(), with_songs: true }
                }
                Err(e) => {
                    // the review stays, so Create can be tried again.
                    if let Some(run) = this.import.lock().unwrap().as_mut() {
                        run.phase = ImportPhase::Review;
                    }
                    CoreEvent::PlaylistCreateFailed { message: create_message(&e) }
                }
            };
            this.send(event);
        });
    }
}

/// one playlist of a batch import: (service, source id, how it stays linked).
pub type BatchItem = (Service, String, Keep);

/// a batch import's progress: per playlist, songs matched so far and the outcome once done.
#[derive(Clone, Debug, Default)]
pub struct BatchImport {
    pub items: Vec<BatchItem>,
    pub matched: Vec<usize>,
    /// per finished playlist.
    pub done: Vec<Option<BatchOutcome>>,
    pub finished: bool,
}

/// one finished playlist of a batch.
#[derive(Clone, Debug, Default)]
pub struct BatchOutcome {
    /// none when nothing was found, or on a problem.
    pub playlist_id: Option<String>,
    pub found: usize,
    /// songs read from the source.
    pub total: usize,
    pub problem: Option<String>,
    /// why the source's image isn't the playlist's.
    pub cover_problem: Option<String>,
}

/// imports and updates from sources: what's running and the last results.
#[derive(Default)]
pub struct SourceState {
    pub batch: Option<BatchImport>,
    /// playlists being updated now.
    pub updating: HashSet<String>,
    /// the last update of each playlist this run: the report or the problem.
    pub updates: HashMap<String, Result<UpdateReport, sources::UpdateError>>,
}

impl CoreLibrary {
    pub(super) fn spotify_reader(&self) -> Option<Spotify> {
        Spotify::new(SPOTIFY_WEB, SPOTIFY_API, SPOTIFY_PARTNER, Some(self.db.clone())).ok().map(|s| self.with_spotify_account(s))
    }

    /// imports several playlists one after another, each with its confident songs, read it with
    /// [`Self::with_sources`]. `profile` is (id, picture link) of the profile they were picked from.
    pub fn import_playlists(self: &Arc<Self>, items: Vec<BatchItem>, profile: Option<(String, Option<String>)>) {
        let Some(spotify) = self.spotify_reader().filter(|_| external_allowed()) else { return };
        let count = items.len();
        self.sources.lock().unwrap().batch = Some(BatchImport { items: items.clone(), matched: vec![0; count], done: vec![None; count], finished: false });
        let (this, client, db, form, state) = (self.clone(), self.client.clone(), self.db.clone(), self.form_post(), self.sources.clone());
        self.rt.spawn(async move {
            let syncer = Syncer::new(client, db.clone(), SyncOptions::default());
            for (i, (service, id, keep)) in items.into_iter().enumerate() {
                let by = profile.as_ref().map(|p| (p.0.as_str(), p.1.as_deref()));
                let done = sources::import_whole(&syncer, &db, Deezer::shared(), &spotify, service, &id, by, keep, form, |p| {
                    if let Progress::Track(..) = p
                        && let Some(b) = state.lock().unwrap().batch.as_mut()
                    {
                        b.matched[i] += 1;
                    }
                    this.send(CoreEvent::Refreshed);
                })
                .await;
                let outcome = match done {
                    Ok(made) => {
                        let cover_problem = match made.cover {
                            navia_core::playlist_import::Cover::Failed(why) => Some(why),
                            _ => None,
                        };
                        BatchOutcome { total: made.source.tracks.len(), found: made.found, playlist_id: made.playlist_id, problem: None, cover_problem }
                    }
                    Err(e) => BatchOutcome { problem: Some(e.to_string()), ..Default::default() },
                };
                if let Some(b) = state.lock().unwrap().batch.as_mut() {
                    b.done[i] = Some(outcome);
                }
                this.send(CoreEvent::RemoteReady);
            }
            if let Some(b) = state.lock().unwrap().batch.as_mut() {
                b.finished = true;
            }
            this.send(CoreEvent::RemoteReady);
        });
    }

    pub fn with_sources<R>(&self, f: impl FnOnce(&SourceState) -> R) -> R {
        f(&self.sources.lock().unwrap())
    }

    /// forgets a finished batch once its dialog closes.
    pub fn clear_batch_import(&self) {
        self.sources.lock().unwrap().batch = None;
    }

    /// reads the playlist's source again and adds the songs new there, songs removed by hand stay out.
    pub fn update_from_source(self: &Arc<Self>, playlist_id: String) {
        self.update_sources(vec![playlist_id]);
    }

    /// updates every synced playlist, one at a time.
    pub fn update_all_from_sources(self: &Arc<Self>) {
        let ids = sources::synced(&self.db).into_iter().map(|i| i.playlist_id).collect();
        self.update_sources(ids);
    }

    fn update_sources(self: &Arc<Self>, ids: Vec<String>) {
        let Some(spotify) = self.spotify_reader().filter(|_| external_allowed()) else { return };
        let ids: Vec<String> = {
            let mut state = self.sources.lock().unwrap();
            ids.into_iter().filter(|id| state.updating.insert(id.clone())).collect()
        };
        if ids.is_empty() {
            return;
        }
        let (this, client, db, form, state, live) = (self.clone(), self.client.clone(), self.db.clone(), self.form_post(), self.sources.clone(), self.live_context());
        self.send(CoreEvent::Refreshed);
        self.rt.spawn(async move {
            let syncer = Syncer::new(client, db.clone(), SyncOptions::default());
            for id in ids {
                // through the live context when there is one, so the revision it reflects is kept.
                let result = match &live {
                    Some(cx) => navia_core::playlist_import::live::sync_playlist(cx, &id).await,
                    None => sources::update(&syncer, &db, Deezer::shared(), &spotify, &id, form, |_| {}).await,
                };
                let mut s = state.lock().unwrap();
                s.updating.remove(&id);
                s.updates.insert(id, result);
                drop(s);
                this.send(CoreEvent::RemoteReady);
            }
        });
    }

    /// where a playlist came from, if it was imported from a link.
    pub fn playlist_source(&self, playlist_id: &str) -> Option<SourceInfo> {
        sources::source_info(&self.db, playlist_id)
    }

    /// the playlist already imported from this source, so a picker can mark it.
    pub fn imported_from(&self, service: Service, source_id: &str) -> Option<SourceInfo> {
        sources::imported_from(&self.db, service, source_id)
    }

    pub fn synced_playlists(&self) -> Vec<SourceInfo> {
        sources::synced(&self.db)
    }

    /// keeps the playlist in sync with its source, or stops (two-way too).
    pub fn set_syncing(&self, playlist_id: &str, on: bool) {
        if let Err(e) = sources::set_sync(&self.db, playlist_id, on) {
            eprintln!("navia: couldn't change syncing: {e}");
        }
        self.send(CoreEvent::Refreshed);
    }

    pub fn linked_profile(&self) -> Option<sources::LinkedProfile> {
        sources::linked_profile(&self.db)
    }

    /// `None` unlinks it, imported playlists stay.
    pub fn set_linked_profile(&self, profile: Option<sources::LinkedProfile>) {
        let _ = sources::set_linked_profile(&self.db, profile.as_ref());
    }
}

