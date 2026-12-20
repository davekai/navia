//! skip fatigue for the Fewer Repeats shuffle: a song skipped lately waits a little, never for good. early and late
//! skips fill a leaky bucket that halves every [`HALF_LIFE_DAYS`], and finishing or choosing the song clears it at
//! once. Autoplay doesn't use it.

use std::collections::HashMap;

use super::playlog::{EARLY_SKIP_MS, Ended, Origin, PlayEvent, events_since};
use crate::library::Library;

const DAY_MS: f64 = 86_400_000.0;
/// the bucket halves in this many days, so a week of skips is mostly gone two weeks later.
pub const HALF_LIFE_DAYS: f64 = 5.0;
/// Events older than this weigh under 1% and aren't read.
pub const WINDOW_DAYS: i64 = 35;
/// What an early skip adds, and a late one.
pub const EARLY: f32 = 1.0;
pub const LATE: f32 = 0.2;
/// what an Autoplay row adds when the listener passes over it: jumps past it to a later one, or removes it.
pub const PASSED: f32 = 0.5;
/// Skips this close together count once, as one occasion.
pub const SPELL_MS: i64 = 12 * 3600 * 1000;
/// The most skip fatigue a song holds, however often it was skipped.
pub const CAP: f32 = 3.0;
/// The most recency fatigue Fewer Repeats gets from skips. A song heard this session is 1.
pub const RECENCY_MAX: f32 = 0.4;
/// A song starting within this of the previous one being replaced was started by the listener.
/// It can take a few seconds on a slow connection for the new song to be heard.
pub const EXPLICIT_GAP_MS: i64 = 15_000;

/// One song's fatigue now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fatigue {
    /// Skip fatigue, 0 to [`CAP`].
    pub skips: f32,
}

impl Fatigue {
    /// Fewer Repeats' recency from skip fatigue, 0 to [`RECENCY_MAX`].
    pub fn recency(&self) -> f32 {
        RECENCY_MAX * (self.skips / CAP).clamp(0.0, 1.0)
    }
}

/// Whether a play was started by the listener, meaning the one before was replaced within
/// [`EXPLICIT_GAP_MS`].
pub fn explicit_start(previous: Option<(Ended, i64)>, started_ms: i64) -> bool {
    matches!(previous, Some((Ended::Replaced, at)) if (0..=EXPLICIT_GAP_MS).contains(&(started_ms - at)))
}

fn decay(from_ms: i64, to_ms: i64) -> f32 {
    0.5f64.powf((to_ms - from_ms).max(0) as f64 / DAY_MS / HALF_LIFE_DAYS) as f32
}

#[derive(Default)]
struct Bucket {
    skips: f32,
    skips_at: i64,
    /// The spell under way: when it started and what it has added.
    spell: Option<(i64, f32)>,
}

impl Bucket {
    fn skip(&mut self, w: f32, at: i64) {
        if let Some((start, added)) = self.spell
            && at - start < SPELL_MS
        {
            if w > added {
                self.skips = (self.skips * decay(self.skips_at, at) + w - added).min(CAP);
                self.skips_at = at;
                self.spell = Some((start, w));
            }
            return;
        }
        self.skips = (self.skips * decay(self.skips_at, at) + w).min(CAP);
        self.skips_at = at;
        self.spell = Some((at, w));
    }

    fn clear(&mut self) {
        self.skips = 0.0;
        self.spell = None;
    }

    fn now(&self, now: i64) -> Fatigue {
        Fatigue { skips: self.skips * decay(self.skips_at, now) }
    }
}

/// each song's fatigue at `now` from the play log and the Autoplay rows passed over (song, when), both oldest
/// first. songs with none are left out.
pub fn from_events(events: &[PlayEvent], passed: &[(String, i64)], now: i64) -> HashMap<String, Fatigue> {
    let mut buckets: HashMap<&str, Bucket> = HashMap::new();
    let mut previous: Option<(Ended, i64)> = None;
    let mut passes = passed.iter().filter(|(_, at)| *at <= now).peekable();
    for e in events {
        while let Some((id, at)) = passes.next_if(|(_, at)| *at < e.started_ms) {
            buckets.entry(id.as_str()).or_default().skip(PASSED, *at);
        }
        let explicit = explicit_start(previous, e.started_ms);
        previous = e.ended.zip(e.ended_ms);
        if e.origin == Origin::Along || e.started_ms > now {
            continue;
        }
        let b = buckets.entry(e.song_id.as_str()).or_default();
        let end = e.ended_ms.unwrap_or(e.started_ms);
        if explicit || e.listened_through() {
            b.clear();
        } else if e.ended == Some(Ended::Skipped) || e.replaced_early() {
            b.skip(if e.heard_ms.unwrap_or(0) < EARLY_SKIP_MS { EARLY } else { LATE }, end);
        }
    }
    for (id, at) in passes {
        buckets.entry(id.as_str()).or_default().skip(PASSED, *at);
    }
    buckets.into_iter().map(|(id, b)| (id.to_string(), b.now(now))).filter(|(_, f)| f.skips > 1e-3).collect()
}

/// Each song's fatigue now, from the last [`WINDOW_DAYS`] of the play log.
pub fn load(db: &Library, now: i64) -> HashMap<String, Fatigue> {
    let since = now - WINDOW_DAYS * DAY_MS as i64;
    from_events(&events_since(db, since).unwrap_or_default(), &super::offers::passed_since(db, since), now)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;

    struct Log(Vec<PlayEvent>);

    impl Log {
        fn new() -> Self {
            Self(Vec::new())
        }

        fn add(&mut self, id: &str, at: i64, heard_ms: u64, ended: Ended, origin: Origin) -> &mut Self {
            let n = self.0.len() as i64;
            self.0.push(PlayEvent {
                id: n + 1,
                song_id: id.into(),
                artist_id: None,
                session: 1,
                started_ms: at,
                ended_ms: Some(at + heard_ms as i64),
                heard_ms: Some(heard_ms),
                duration_ms: Some(200_000),
                ended: Some(ended),
                origin,
            });
            self
        }

        /// A song reached by advancing, skipped after `heard` ms.
        fn skip(&mut self, id: &str, at: i64, heard: u64) -> &mut Self {
            self.add("before", at - 200_000, 200_000, Ended::Finished, Origin::User).add(id, at, heard, Ended::Skipped, Origin::User)
        }

        fn at(&self, id: &str, now: i64) -> Fatigue {
            from_events(&self.0, &[], now).get(id).copied().unwrap_or_default()
        }
    }

    #[test]
    fn an_early_skip_fades_by_half_every_few_days() {
        let mut log = Log::new();
        log.skip("s", T0, 5_000);
        let f0 = log.at("s", T0 + 10_000);
        assert!((f0.skips - EARLY).abs() < 1e-3);
        let half = log.at("s", T0 + (HALF_LIFE_DAYS * DAY as f64) as i64);
        assert!((half.skips - EARLY / 2.0).abs() < 0.01, "{half:?}");
        assert!(log.at("s", T0 + 30 * DAY).skips < 0.02, "a month on it's gone");
    }

    #[test]
    fn late_skips_barely_count_and_explicit_or_along_ones_not_at_all() {
        let mut log = Log::new();
        log.skip("late", T0, 90_000);
        assert!((log.at("late", T0 + 100_000).skips - LATE).abs() < 1e-3);
        // Started by the listener, then skipped early. They changed their mind, so it doesn't count.
        log.add("x", T0 + DAY, 20_000, Ended::Replaced, Origin::User).add("picked", T0 + DAY + 22_000, 4_000, Ended::Skipped, Origin::User);
        assert_eq!(log.at("picked", T0 + DAY + 30_000), Fatigue::default());
        // Heard along with someone.
        log.add("along", T0 + 2 * DAY, 3_000, Ended::Skipped, Origin::Along);
        assert_eq!(log.at("along", T0 + 2 * DAY + 10_000), Fatigue::default());
        // Autoplay's pick, skipped early: counts.
        log.add("y", T0 + 3 * DAY, 200_000, Ended::Finished, Origin::User).add("auto", T0 + 3 * DAY + 200_000, 6_000, Ended::Skipped, Origin::Autoplay(super::super::AutoplayMode::Navia));
        assert!(log.at("auto", T0 + 3 * DAY + 210_000).skips > 0.99);
    }

    #[test]
    fn autoplays_pick_cut_short_by_another_start_is_an_early_skip_and_a_row_passed_over_half_of_one() {
        let pick = Origin::Autoplay(super::super::AutoplayMode::Navia);
        let mut log = Log::new();
        log.add("mine", T0, 200_000, Ended::Finished, Origin::User).add("cut", T0 + 200_000, 8_000, Ended::Replaced, pick).add("next", T0 + 209_000, 200_000, Ended::Finished, Origin::User);
        assert!((log.at("cut", T0 + DAY).skips - EARLY * decay(T0 + 208_000, T0 + DAY)).abs() < 1e-3);
        // the listener's own song replaced the same way is a change of mind, not a skip
        log.add("own", T0 + 2 * DAY, 8_000, Ended::Replaced, Origin::User);
        assert_eq!(log.at("own", T0 + 2 * DAY + 10_000), Fatigue::default());
        let passed = [("row".to_string(), T0 + 3 * DAY)];
        let f = from_events(&log.0, &passed, T0 + 3 * DAY + 1_000);
        assert!((f["row"].skips - PASSED).abs() < 1e-3, "{:?}", f["row"]);
        // heard through later, it's cleared like any skip
        log.add("row", T0 + 4 * DAY, 200_000, Ended::Finished, Origin::User);
        assert!(!from_events(&log.0, &passed, T0 + 4 * DAY + 300_000).contains_key("row"));
    }

    #[test]
    fn skips_on_separate_days_build_up_to_the_cap_and_one_day_counts_once() {
        let mut log = Log::new();
        for k in 0..4 {
            log.skip("same", T0 + k * 600_000, 3_000);
        }
        let one = log.at("same", T0 + DAY / 2).skips;
        assert!(one <= EARLY && one > 0.9, "four skips in an hour are one occasion: {one}");
        let mut log = Log::new();
        for d in 0..10 {
            log.skip("daily", T0 + d * DAY, 3_000);
        }
        let f = log.at("daily", T0 + 9 * DAY + 10_000);
        assert!(f.skips > 2.5 && f.skips <= CAP, "{f:?}");
        assert!(f.recency() <= RECENCY_MAX && f.recency() > 0.8 * RECENCY_MAX);
        // three weeks after the last skip it's back.
        assert!(log.at("daily", T0 + 30 * DAY).recency() < 0.1 * RECENCY_MAX);
    }

    #[test]
    fn listening_through_or_picking_it_clears_at_once() {
        let mut log = Log::new();
        log.skip("s", T0, 3_000).skip("s", T0 + DAY, 3_000);
        assert!(log.at("s", T0 + DAY + 10_000).skips > 1.5);
        log.add("s", T0 + 2 * DAY, 200_000, Ended::Finished, Origin::User);
        assert_eq!(log.at("s", T0 + 2 * DAY + 300_000).skips, 0.0, "finished");
        log.skip("s", T0 + 3 * DAY, 3_000);
        assert!(log.at("s", T0 + 3 * DAY + 10_000).skips > 0.99);
        // Started from Search and skipped late in the same play. The pick itself still clears it.
        log.add("other", T0 + 4 * DAY, 10_000, Ended::Replaced, Origin::User).add("s", T0 + 4 * DAY + 11_000, 40_000, Ended::Replaced, Origin::User);
        assert_eq!(log.at("s", T0 + 4 * DAY + 60_000).skips, 0.0, "picked");
    }

    #[test]
    fn explicit_starts_need_a_replaced_play_just_before() {
        assert!(explicit_start(Some((Ended::Replaced, T0)), T0 + 2_000));
        assert!(!explicit_start(Some((Ended::Replaced, T0)), T0 + EXPLICIT_GAP_MS + 1));
        assert!(!explicit_start(Some((Ended::Finished, T0)), T0 + 100));
        assert!(!explicit_start(Some((Ended::Skipped, T0)), T0 + 100));
        assert!(!explicit_start(None, T0));
    }
}
