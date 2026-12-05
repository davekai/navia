
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use navia_core::audio::player::{Player, QueueItem, Repeat};

use crate::model::{Library, RoundupItem};
use crate::theme::size::{ROUNDUP_SNIPPET_AT, ROUNDUP_SNIPPET_FADE};

const TICK: Duration = Duration::from_millis(33);

enum Command {
    Play(Option<RoundupItem>),
    Paused(bool),
    Muted(bool),
    Level(f32),
    Stop,
}

pub struct RoundupSound {
    commands: Sender<Command>,
    stopped: Arc<AtomicBool>,
}

impl RoundupSound {
    pub fn new(player: Arc<Player>, library: Arc<dyn Library>, songs: Vec<RoundupItem>, level: f32, muted: bool) -> Self {
        let (commands, receiver) = mpsc::channel();
        let starts: Arc<Mutex<HashMap<String, u64>>> = Arc::default();
        let stopped = Arc::new(AtomicBool::new(false));
        {
            let (starts, stopped) = (starts.clone(), stopped.clone());
            std::thread::Builder::new()
                .name("navia-roundup-lyrics".into())
                .spawn(move || {
                    for song in songs {
                        if stopped.load(Ordering::Relaxed) {
                            return;
                        }
                        if let Some(ms) = library.chorus_ms(&song.id) {
                            starts.lock().unwrap_or_else(|e| e.into_inner()).insert(song.id.to_string(), u64::from(ms));
                        }
                    }
                })
                .ok();
        }
        std::thread::Builder::new()
            .name("navia-roundup-sound".into())
            .spawn(move || Fades::new(player, starts, level, muted).run(receiver))
            .ok();
        Self { commands, stopped }
    }

    pub fn play(&self, song: Option<RoundupItem>) {
        let _ = self.commands.send(Command::Play(song));
    }

    pub fn set_paused(&self, on: bool) {
        let _ = self.commands.send(Command::Paused(on));
    }

    pub fn set_muted(&self, on: bool) {
        let _ = self.commands.send(Command::Muted(on));
    }

    pub fn set_level(&self, level: f32) {
        let _ = self.commands.send(Command::Level(level));
    }
}

impl Drop for RoundupSound {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.commands.send(Command::Stop);
    }
}

struct Fades {
    player: Arc<Player>,
    starts: Arc<Mutex<HashMap<String, u64>>>,
    song: Option<RoundupItem>,
    next: Option<Option<RoundupItem>>,
    paused: bool,
    muted: bool,
    level: f32,
    gain: f32,
}

impl Fades {
    fn new(player: Arc<Player>, starts: Arc<Mutex<HashMap<String, u64>>>, level: f32, muted: bool) -> Self {
        player.set_repeat(Repeat::One);
        player.set_volume(0.0);
        Self { player, starts, song: None, next: None, paused: false, muted, level, gain: 0.0 }
    }

    fn run(mut self, commands: mpsc::Receiver<Command>) {
        let step = TICK.as_secs_f32() / ROUNDUP_SNIPPET_FADE;
        loop {
            match commands.recv_timeout(TICK) {
                Ok(Command::Play(song)) => self.play(song),
                Ok(Command::Paused(on)) => {
                    self.paused = on;
                    if on {
                        self.player.pause();
                    } else if self.song.is_some() {
                        self.player.play();
                    }
                }
                Ok(Command::Muted(on)) => self.muted = on,
                Ok(Command::Level(level)) => self.level = level,
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            let target = if self.next.is_some() || self.muted || self.song.is_none() { 0.0 } else { 1.0 };
            self.gain = if self.gain < target { (self.gain + step).min(target) } else { (self.gain - step).max(target) };
            self.player.set_volume(self.gain * self.level);
            if self.next.is_some() && self.gain <= 0.0 {
                self.swap();
            }
        }
        let from = self.gain * self.level;
        let steps = (ROUNDUP_SNIPPET_FADE / TICK.as_secs_f32()).ceil() as u32;
        for i in (0..steps).rev() {
            self.player.set_volume(from * i as f32 / steps as f32);
            std::thread::sleep(TICK);
        }
        self.player.stop();
    }

    fn play(&mut self, song: Option<RoundupItem>) {
        let id = |s: &Option<RoundupItem>| s.as_ref().map(|s| s.id.clone());
        if song.is_some() && id(&song) == id(&self.song) {
            self.next = None;
            return;
        }
        let pending = self.next.clone().unwrap_or_else(|| self.song.clone());
        if id(&song) == id(&pending) {
            return;
        }
        self.next = Some(song);
        if self.song.is_none() || self.gain <= 0.0 {
            self.swap();
        }
    }

    fn swap(&mut self) {
        let Some(wanted) = self.next.take() else { return };
        self.song = wanted.clone();
        let Some(song) = wanted else {
            self.player.clear();
            return;
        };
        let chorus = self.starts.lock().unwrap_or_else(|e| e.into_inner()).get(song.id.as_ref()).copied();
        let start = chorus.unwrap_or((song.duration as f32 * ROUNDUP_SNIPPET_AT * 1000.0) as u64);
        let item = QueueItem::new(song.id.to_string(), (song.duration > 0).then(|| u64::from(song.duration) * 1000));
        self.player.set_queue(vec![item], 0, start, self.paused);
    }
}
