
use std::time::{Duration, Instant};

pub const FADE_MS: u64 = 8_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SleepTimer {
    After { ms: u64 },
    EndOfSong,
    EndOfAlbum,
}

impl SleepTimer {
    pub fn minutes(minutes: u32) -> Self {
        Self::After { ms: u64::from(minutes) * 60_000 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SleepState {
    pub timer: SleepTimer,
    pub remaining_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Armed {
    pub timer: SleepTimer,
    pub deadline: Option<Instant>,
}

impl Armed {
    pub fn new(timer: SleepTimer, now: Instant) -> Self {
        let deadline = match timer {
            SleepTimer::After { ms } => Some(now + Duration::from_millis(ms)),
            _ => None,
        };
        Self { timer, deadline }
    }
}

pub fn fade_gain(left_ms: u64) -> f32 {
    let t = (left_ms as f32 / FADE_MS as f32).min(1.0);
    t * t
}
