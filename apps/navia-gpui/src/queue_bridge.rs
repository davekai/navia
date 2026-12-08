//! Keeps the queue model and the audio player in step. Every queue change goes through the
//! model, which returns edits for the player. A worker thread applies them in order, and
//! `Player`'s queue fields mirror the model for the views.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Instant;

use gpui::{Context, SharedString};
use navia_core::audio::player::{Player as CorePlayer, QueueItem};
use navia_core::play_queue::{Edit, Kind, PlayQueue};
use navia_core::queue_order::{self, ShuffleStyle, SourceLink};

use crate::core_library::CoreLibrary;
use crate::i18n::{tr, trf};
use crate::shell::Shell;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShuffleMode {
    Off,
    Shuffle,
    Smart,
}

impl ShuffleMode {
    pub fn label(self) -> &'static str {
        match self {
            ShuffleMode::Off => tr("Shuffle Off"),
            ShuffleMode::Shuffle => tr("Shuffle"),
            ShuffleMode::Smart => tr("Smart Shuffle"),
        }
    }
}

/// in the order it was made.
pub(crate) enum EditJob {
    /// Edits. A `SetQueue` among them starts at `start_ms`, paused or not.
    Edits { edits: Vec<Edit<u32>>, start_ms: u64, paused: bool },
    /// `Player::ack_left`, sent after the edits made before the model knew the song left.
    Ack(u64),
}

/// it ends when the sender is dropped.
pub(crate) fn spawn_edit_worker(lib: Arc<CoreLibrary>, player: Arc<CorePlayer>) -> mpsc::Sender<EditJob> {
    let (tx, rx) = mpsc::channel::<EditJob>();
    std::thread::Builder::new()
        .name("navia-queue-edits".into())
        .spawn(move || {
            for job in rx {
                match job {
                    EditJob::Edits { edits, start_ms, paused } => {
                        for edit in edits {
                            apply(&lib, &player, edit, start_ms, paused);
                        }
                    }
                    EditJob::Ack(seq) => player.ack_left(seq),
                }
            }
        })
        .expect("spawn queue edit worker");
    tx
}

fn apply(lib: &CoreLibrary, player: &CorePlayer, edit: Edit<u32>, start_ms: u64, paused: bool) {
    match edit {
        Edit::SetQueue { items, start } => player.set_queue(player_items(lib, &items), start, start_ms, paused),
        Edit::InsertAt { index, items } => player.insert_at(index, player_items(lib, &items)),
        Edit::Remove(positions) => player.remove_items(positions),
        Edit::ReplaceUpcoming(items) => player.replace_upcoming(player_items(lib, &items)),
        Edit::Move { positions, before } => player.move_items(positions, before),
        Edit::SetQueued { positions, queued } => player.set_queued(positions, queued),
        Edit::ShuffleQueued(seed) => player.shuffle_queued(seed),
        Edit::JumpTo(index) => player.jump_to(index),
    }
}

/// Player items for library rows, one per row so indexes match the model's. A row the library
/// no longer has becomes an item the player skips like any failed song.
fn player_items(lib: &CoreLibrary, rows: &[(u32, bool)]) -> Vec<QueueItem> {
    let ids: Vec<u32> = rows.iter().map(|(r, _)| *r).collect();
    let found: std::collections::HashMap<u32, (String, Option<u64>)> = lib.queue_ids(&ids).into_iter().map(|(r, id, d)| (r, (id, d))).collect();
    rows.iter()
        .map(|(r, queued)| {
            let (id, duration) = found.get(r).cloned().unwrap_or_default();
            QueueItem::new(id, duration).queued(*queued)
        })
        .collect()
}

impl Shell {
    /// when there's a real player.
    pub(crate) fn pq(&self) -> Option<&PlayQueue<u32>> {
        self.core.as_ref().map(|c| &c.pq)
    }

    /// Sends edits the model made to the player and mirrors the model in `Player`.
    pub(crate) fn queue_edits(&mut self, edits: Vec<Edit<u32>>) {
        self.queue_edits_at(edits, 0, false);
    }

    /// Like `queue_edits`, with a `SetQueue` starting at `start_ms`. While a station or listen-along
    /// plays, nothing is sent, since the queue is restored whole when it ends.
    pub(crate) fn queue_edits_at(&mut self, edits: Vec<Edit<u32>>, start_ms: u64, paused: bool) {
        let holding = self.player.station.is_none() && self.listen.following.is_none();
        if let Some(core) = self.core.as_ref()
            && holding
            && !edits.is_empty()
        {
            let _ = core.edits.send(EditJob::Edits { edits, start_ms, paused });
        }
        self.mirror_queue();
    }

    pub(crate) fn mirror_queue(&mut self) {
        let Some(pq) = self.pq() else { return };
        let (queue, pos, run, current_queued, tail, shuffle) = (pq.songs(), pq.pos(), pq.queued_run(), pq.current_queued(), pq.other_tail(), pq.shuffle());
        let recommended: Vec<bool> = pq.entries().iter().map(|e| e.kind == Kind::Recommended).collect();
        self.player.smart = pq.smart();
        self.player.recommended = if recommended.contains(&true) { recommended } else { Vec::new() };
        self.player.queue = queue;
        self.player.queue_pos = pos;
        self.player.queued_run = run;
        self.player.current_queued = current_queued;
        self.player.auto_tail = tail;
        self.player.shuffle = shuffle;
    }

    pub(crate) fn queue_smart(&mut self, cx: &mut Context<Self>) {
        if self.player.station.is_some() || self.listen.following.is_some() {
            return;
        }
        let Some(core) = self.core.as_mut() else { return };
        let Some(request) = core.pq.smart_request() else { return };
        let lib = core.lib.clone();
        cx.spawn(async move |this, cx| {
            let (request, rows) = cx
                .background_executor()
                .spawn(async move {
                    let rows = lib.smart_shuffle_rowids(&request.list, &request.exclude, request.want);
                    (request, rows)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(core) = this.core.as_mut() else { return };
                let edits = core.pq.apply_smart(&request, rows);
                this.queue_edits(edits);
                this.core_save_session();
                cx.notify();
                this.queue_smart(cx);
            });
        })
        .detach();
    }

    pub(crate) fn set_smart_shuffle(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.smart_shuffle = on;
        self.prefs.save();
        let wanted = on && self.smart_shuffle_fits();
        if let Some(core) = self.core.as_mut() {
            let edits = core.pq.set_smart(wanted);
            self.queue_edits(edits);
            self.core_save_session();
        }
        self.queue_smart(cx);
        cx.notify();
    }

    pub(crate) fn smart_shuffle_fits(&self) -> bool {
        match self.player.source.as_ref().and_then(|s| s.link.as_ref()) {
            Some(SourceLink::Playlist(id)) => self.playlists_full.iter().any(|p| p.id.as_ref() == id && p.mine && !p.smart),
            Some(SourceLink::Liked) => true,
            _ => false,
        }
    }

    pub(crate) fn shuffle_mode(&self) -> ShuffleMode {
        match (self.player.shuffle, self.prefs.smart_shuffle && self.smart_shuffle_fits()) {
            (false, _) => ShuffleMode::Off,
            (true, false) => ShuffleMode::Shuffle,
            (true, true) => ShuffleMode::Smart,
        }
    }

    pub(crate) fn cycle_shuffle(&mut self, cx: &mut Context<Self>) {
        if !self.smart_shuffle_fits() {
            self.toggle_shuffle(cx);
            return;
        }
        match self.shuffle_mode() {
            ShuffleMode::Off => {
                self.set_smart_shuffle(false, cx);
                self.toggle_shuffle(cx);
            }
            ShuffleMode::Shuffle => self.set_smart_shuffle(true, cx),
            ShuffleMode::Smart => self.toggle_shuffle(cx),
        }
    }

    pub(crate) fn recommendation_home(&self) -> Option<(Option<SharedString>, SharedString)> {
        match self.player.source.as_ref().and_then(|s| s.link.as_ref())? {
            SourceLink::Playlist(id) => {
                let targets = match self.core.as_ref() {
                    Some(core) => core.lib.playlist_targets(),
                    None => Vec::new(),
                };
                targets.into_iter().find(|(t, _)| t.as_ref() == id).map(|(id, name)| (Some(id), name))
            }
            SourceLink::Liked if self.favorites_on => Some((None, tr("Liked Songs").into())),
            _ => None,
        }
    }

    pub(crate) fn recommended_at(&self, index: usize) -> Option<(u64, u32)> {
        let core = self.core.as_ref()?;
        core.pq.entries().get(index).filter(|e| e.kind == Kind::Recommended).map(|e| (e.id, e.song))
    }

    pub(crate) fn keep_recommended(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((entry, song)) = self.recommended_at(index) else { return };
        let Some((target, name)) = self.recommendation_home() else { return };
        match target {
            Some(id) => {
                self.keeping.push((id.to_string(), entry));
                if let Some(core) = self.core.as_ref() {
                    core.lib.add_to_playlist(id.to_string(), name.to_string(), vec![song], None);
                }
                self.flash_rows(&[song]);
                cx.notify();
            }
            None => {
                if !self.starred.contains(&song) {
                    self.toggle_song_star(song, cx);
                }
                self.kept_recommended(&[entry], cx);
                self.flash_rows(&[song]);
                self.show_toast(trf("Added to {name}", &[("name", &name)]), cx);
            }
        }
    }

    pub(crate) fn keep_answered(&mut self, id: &str, saved: bool, cx: &mut Context<Self>) {
        let (done, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.keeping).into_iter().partition(|(p, _)| p == id);
        self.keeping = rest;
        if saved {
            let entries: Vec<u64> = done.into_iter().map(|(_, e)| e).collect();
            self.kept_recommended(&entries, cx);
        }
    }

    fn kept_recommended(&mut self, entries: &[u64], cx: &mut Context<Self>) {
        let Some(core) = self.core.as_mut() else { return };
        let kept = entries.iter().fold(false, |any, e| core.pq.keep_recommended(*e) || any);
        if kept {
            self.mirror_queue();
            self.core_save_session();
            self.queue_smart(cx);
            cx.notify();
        }
    }

    pub(crate) fn queue_mix(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.as_ref() else { return };
        let Some(request) = core.pq.mix_request() else { return };
        let style = self.prefs.shuffle_style;
        let heard = self.autoplay.lock().unwrap().heard_ids().clone();
        let lib = core.lib.clone();
        let started = Instant::now();
        cx.spawn(async move |this, cx| {
            let (request, order) = cx
                .background_executor()
                .spawn(async move {
                    let recency = if style == ShuffleStyle::FewerRepeats { lib.recency(&request.songs, &heard) } else { vec![0.0; request.songs.len()] };
                    let seed = queue_order::random_seed();
                    let order = match request.current {
                        Some(c) => queue_order::shuffled_whole_order(&recency, c, 0, style, seed),
                        None => queue_order::mixed_order(&recency, style, seed),
                    };
                    (request, order)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let applying = Instant::now();
                let Some(core) = this.core.as_mut() else { return };
                match core.pq.apply_mix(&request, &order) {
                    Some(edits) => {
                        this.queue_edits(edits);
                        this.autoplay_update(None, cx);
                        this.core_save_session();
                        cx.notify();
                        // Scripted runs report the timing.
                        if std::env::var_os("NAVIA_SCRIPT").is_some() {
                            eprintln!("navia: shuffle mixed in {:.1} ms, applied on the UI thread in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0, applying.elapsed().as_secs_f64() * 1000.0);
                        }
                    }
                    None => this.queue_mix(cx),
                }
            });
        })
        .detach();
    }
}
