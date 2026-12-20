//! Autoplay's soft play order, and Artist Radio's fixed spacing.

use crate::client::Song;
use crate::recommend::artist_key;

/// [`respace`]'s rules.
pub const ARTIST_GAP: usize = 2;
pub const ARTIST_WINDOW: usize = 10;
pub const ARTIST_MAX: usize = 2;
pub const ALBUM_GAP: usize = 3;

pub const SPREAD_WINDOW: usize = crate::autoplay::SHOWN;
/// Worth per earlier song by the artist in the window, then ×[`REPEAT_TAIL`] each.
pub const REPEAT_CURVE: [f32; 6] = [1.0, 0.85, 0.7, 0.55, 0.42, 0.3];
pub const REPEAT_TAIL: f32 = 0.7;
/// [`repeat_weight`] is applied to this power, so one artist coming back costs more.
pub const REPEAT_POW: f32 = 2.0;
/// Per artist in the window, a safety limit only.
pub const ARTIST_CEILING: usize = 4;
pub const ALBUM_REPEAT: f32 = 0.75;
/// Repeat k wants `SPACE_BASE + SPACE_STEP * k` songs since the last one.
pub const SPACE_BASE: usize = 3;
pub const SPACE_STEP: usize = 2;
pub const SPACE_POWER: f32 = 1.5;
/// A known song's weight, easing from early to late over [`KNOWN_EASE`] songs.
pub const KNOWN_EARLY: f32 = 1.25;
pub const KNOWN_LATE: f32 = 0.55;
pub const KNOWN_EASE: f32 = 4.0;
/// The known share the drift guard steers back to.
pub const KNOWN_SHARE: f32 = 0.35;
pub const KNOWN_DRIFT: f32 = 0.2;
pub const KNOWN_GUARD_FROM: usize = 8;
pub const KNOWN_PULL: f32 = 2.5;
pub const NEW_ARTIST: f32 = 1.1;
/// Relatedness to enter the soft order. Known songs need more.
pub const RELATED_MIN: f32 = 0.3;
pub const KNOWN_RELATED: f32 = 0.5;

/// What spacing looks at.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub artist: String,
    pub album: String,
}

impl Item {
    pub fn of(song: &Song) -> Self {
        let album = song.album_id.clone().filter(|a| !a.is_empty()).or_else(|| song.album.as_ref().map(|a| a.to_lowercase())).unwrap_or_default();
        Self { artist: artist_key(song), album }
    }
}

/// how near a song is to what was asked for. a later step is taken only once the ones before have nothing left that
/// keeps the two limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// a source around the anchor names it.
    #[default]
    Fits,
    /// the same, but one of the popular songs most lists name.
    Overplayed,
    /// it fits and Autoplay suggested it before.
    Earlier,
    /// only the song before the anchor or a neighbor artist leads to it.
    Reach,
    ReachEarlier,
    /// only its genre and era do.
    Tags,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub item: Item,
    pub score: f32,
    pub related: f32,
    /// Played, starred or in an own playlist.
    pub known: bool,
    pub new_artist: bool,
    pub step: Step,
    /// its place among the songs suggested before, 0 the longest ago. those go in that order, not by worth.
    pub ago: Option<usize>,
}

/// Indexes into `entries` (best first). Ties keep the input order, so it's deterministic.
pub fn soft_order(entries: &[Entry], history: &[Item]) -> Vec<usize> {
    let group = |e: &Entry| (e.step, e.ago.is_none() && e.step != Step::Tags && !(e.related >= RELATED_MIN && (!e.known || e.related >= KNOWN_RELATED)));
    let groups: std::collections::BTreeSet<(Step, bool)> = entries.iter().map(group).collect();
    let mut placed: Vec<Item> = history.to_vec();
    let start = placed.len();
    let mut known: Vec<bool> = Vec::new();
    let mut used = vec![false; entries.len()];
    let mut out = Vec::with_capacity(entries.len());
    while out.len() < entries.len() {
        let slot = placed.len() - start;
        let run = &placed[placed.len().saturating_sub(SPREAD_WINDOW)..];
        let placed_run = &placed[start.max(placed.len().saturating_sub(SPREAD_WINDOW))..];
        let lean = known_lean(slot, &known[known.len().saturating_sub(SPREAD_WINDOW)..]);
        let last_artist = placed.last().map(|p| p.artist.as_str());
        let worth = |i: usize, ceiling: bool, apart: bool| -> Option<f32> {
            let e = &entries[i];
            let artist = !e.item.artist.is_empty();
            let repeats = if artist { placed_run.iter().filter(|p| p.artist == e.item.artist).count() } else { 0 };
            if (ceiling && repeats >= ARTIST_CEILING) || (apart && artist && last_artist == Some(e.item.artist.as_str())) {
                return None;
            }
            if let Some(ago) = e.ago {
                return Some(-(ago as f32));
            }
            let mut v = e.score * repeat_weight(repeats).powf(REPEAT_POW);
            if !e.item.album.is_empty() {
                v *= ALBUM_REPEAT.powi(run.iter().filter(|p| p.album == e.item.album).count() as i32);
            }
            if artist && let Some(back) = run.iter().rev().position(|p| p.artist == e.item.artist) {
                let distance = back + 1;
                let wanted = SPACE_BASE + SPACE_STEP * repeats.max(1);
                if distance < wanted {
                    v *= (distance as f32 / wanted as f32).powf(SPACE_POWER);
                }
            }
            if e.known {
                v *= lean;
            }
            if e.new_artist {
                v *= NEW_ARTIST;
            }
            Some(v)
        };
        // The ceiling and "not twice in a row" give way only when nothing else is left.
        let best = |ceiling: bool, apart: bool| {
            groups.iter().find_map(|&g| {
                let mut best: Option<(usize, f32)> = None;
                for i in (0..entries.len()).filter(|&i| !used[i] && group(&entries[i]) == g) {
                    if let Some(v) = worth(i, ceiling, apart)
                        && best.is_none_or(|b| v > b.1)
                    {
                        best = Some((i, v));
                    }
                }
                best.map(|b| b.0)
            })
        };
        let pick = best(true, true).or_else(|| best(true, false)).or_else(|| best(false, false)).expect("an unused entry");
        used[pick] = true;
        placed.push(entries[pick].item.clone());
        known.push(entries[pick].known);
        out.push(pick);
    }
    out
}

/// The worth of an artist's `n`-th song in the window, from 0.
pub fn repeat_weight(n: usize) -> f32 {
    match REPEAT_CURVE.get(n) {
        Some(w) => *w,
        None => REPEAT_CURVE[REPEAT_CURVE.len() - 1] * REPEAT_TAIL.powi((n + 1 - REPEAT_CURVE.len()) as i32),
    }
}

fn known_lean(slot: usize, run: &[bool]) -> f32 {
    let mut lean = KNOWN_LATE + (KNOWN_EARLY - KNOWN_LATE) * (-(slot as f32) / KNOWN_EASE).exp();
    if slot >= KNOWN_GUARD_FROM && !run.is_empty() {
        let share = run.iter().filter(|k| **k).count() as f32 / run.len() as f32;
        if (share - KNOWN_SHARE).abs() > KNOWN_DRIFT {
            lean *= (-KNOWN_PULL * (share - KNOWN_SHARE)).exp();
        }
    }
    lean
}

/// How strictly a song must fit [`respace`]'s rules.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Strict {
    All,
    /// A third song by an artist allowed.
    Third,
    /// Only never back to back.
    Gap,
    Any,
}

impl Strict {
    pub const LOOSENING: [Strict; 4] = [Strict::All, Strict::Third, Strict::Gap, Strict::Any];
}

struct Spacer {
    recent: Vec<Item>,
    placed: usize,
}

impl Spacer {
    fn fits(&self, item: &Item, strict: Strict) -> bool {
        if strict == Strict::Any {
            return true;
        }
        let artist = !item.artist.is_empty();
        if artist && self.recent.last().is_some_and(|r| r.artist == item.artist) {
            return false;
        }
        if strict == Strict::Gap {
            return true;
        }
        let tail = |n: usize| self.recent.iter().rev().take(n);
        if strict == Strict::All && artist && tail(ARTIST_GAP).any(|r| r.artist == item.artist) {
            return false;
        }
        let cap = if strict == Strict::All { ARTIST_MAX } else { ARTIST_MAX + 1 };
        let in_window = self.recent.iter().rev().take(self.placed.min(ARTIST_WINDOW - 1)).filter(|r| r.artist == item.artist).count();
        if artist && in_window >= cap {
            return false;
        }
        !(strict == Strict::All && !item.album.is_empty() && tail(ALBUM_GAP).any(|r| r.album == item.album))
    }

    fn place(&mut self, item: &Item) {
        self.recent.push(item.clone());
        self.placed += 1;
    }
}

/// Up to `limit` indexes of `items`, each the first that fits.
pub fn respace(items: &[Item], history: &[Item], limit: usize) -> Vec<usize> {
    let mut used = vec![false; items.len()];
    let mut spacer = Spacer { recent: history.to_vec(), placed: 0 };
    let mut out = Vec::new();
    while out.len() < limit.min(items.len()) {
        let pick = Strict::LOOSENING.into_iter().find_map(|strict| (0..items.len()).find(|&i| !used[i] && spacer.fits(&items[i], strict))).expect("an unused item");
        used[pick] = true;
        spacer.place(&items[pick]);
        out.push(pick);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(artist: &str, album: &str) -> Item {
        Item { artist: artist.into(), album: album.into() }
    }

    fn entry(artist: &str, album: &str, score: f32) -> Entry {
        Entry { item: item(artist, album), score, related: score, known: false, new_artist: false, step: Step::Fits, ago: None }
    }

    #[test]
    fn other_artists_two_apart_twice_per_ten_albums_three_apart() {
        let items: Vec<Item> = (0..6).map(|i| item("A", &format!("A{i}"))).chain((0..20).map(|i| item(&format!("O{i}"), &format!("L{i}")))).collect();
        let order = respace(&items, &[], 20);
        let artists: Vec<&str> = order.iter().map(|&i| items[i].artist.as_str()).collect();
        for (i, a) in artists.iter().enumerate() {
            assert!(!artists[i.saturating_sub(ARTIST_GAP)..i].contains(a), "{artists:?}");
            let window = &artists[i.saturating_sub(ARTIST_WINDOW - 1)..=i];
            assert!(window.iter().filter(|x| *x == a).count() <= ARTIST_MAX, "{artists:?}");
        }
        let same_album = vec![item("A", "X"), item("B", "X"), item("C", "Y"), item("D", "Z"), item("E", "W")];
        assert_eq!(respace(&same_album, &[], 5), [0, 2, 3, 4, 1]);
    }

    #[test]
    fn one_artist_still_plays() {
        let items: Vec<Item> = (0..5).map(|_| item("A", "L")).collect();
        assert_eq!(respace(&items, &[], 3), [0, 1, 2]);
        let entries: Vec<Entry> = (0..5).map(|i| entry("A", &format!("L{i}"), 0.9)).collect();
        assert_eq!(soft_order(&entries, &[]).len(), 5);
    }

    #[test]
    fn repeats_follow_the_scores_spread_further_apart_and_stop_at_the_ceiling() {
        let mut entries: Vec<Entry> = (0..12).map(|k| entry("Strong", &format!("S{k}"), 0.95 - k as f32 * 0.005)).collect();
        entries.extend((0..12).map(|k| entry("Weak", &format!("W{k}"), 0.62 - k as f32 * 0.005)));
        entries.extend((0..40).map(|i| entry(&format!("O{i}"), &format!("L{i}"), 0.7 - i as f32 * 0.005)));
        let order = soft_order(&entries, &[]);
        assert_eq!(order.len(), entries.len(), "every song stays in the plan");
        let shown: Vec<&str> = order.iter().take(SPREAD_WINDOW).map(|&i| entries[i].item.artist.as_str()).collect();
        let count = |a: &str| shown.iter().filter(|x| **x == a).count();
        assert!(count("Strong") > count("Weak"), "a strong artist comes back more than a weak one: {shown:?}");
        assert!(count("Strong") <= ARTIST_CEILING, "{shown:?}");
        let at: Vec<usize> = shown.iter().enumerate().filter(|(_, a)| **a == "Strong").map(|(i, _)| i).collect();
        let gaps: Vec<usize> = at.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.iter().all(|g| *g > 1), "never back to back: {shown:?}");
        assert!(gaps.windows(2).all(|w| w[1] >= w[0]), "each repeat waits at least as long as the one before: {shown:?}");
        let mut flood: Vec<Entry> = (0..20).map(|k| entry("Flood", &format!("F{k}"), 1.0)).collect();
        flood.extend((0..30).map(|i| entry(&format!("T{i}"), &format!("M{i}"), 0.1)));
        let order = soft_order(&flood, &[]);
        let run: Vec<&str> = order.iter().take(SPREAD_WINDOW).map(|&i| flood[i].item.artist.as_str()).collect();
        assert_eq!(run.iter().filter(|a| **a == "Flood").count(), ARTIST_CEILING, "{run:?}");
    }

    #[test]
    fn known_songs_lead_softly_and_a_weakly_related_one_waits() {
        let mut entries: Vec<Entry> = (0..20).map(|i| Entry { known: true, ..entry(&format!("K{i}"), &format!("A{i}"), 0.8) }).collect();
        entries.extend((0..20).map(|i| entry(&format!("N{i}"), &format!("B{i}"), 0.8)));
        entries.push(Entry { related: 0.4, known: true, ..entry("Weak", "W", 0.99) });
        let order = soft_order(&entries, &[]);
        let known_in = |range: std::ops::Range<usize>| order[range].iter().filter(|&&i| entries[i].known).count();
        assert!(known_in(0..3) >= 2, "a warm start");
        let later = known_in(10..30);
        assert!((4..=12).contains(&later), "a lean, not all or nothing: {later}");
        assert_eq!(*order.last().unwrap(), 40, "a known song this weakly related comes after the rest");
    }
}
