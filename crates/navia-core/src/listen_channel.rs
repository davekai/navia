//! how listen-along hears about changes. the server's `nowPlayingCount` event rings after every
//! playback report of anyone, so a ring means "read `getNowPlaying` now". polls stay as the backup,
//! and as the only way where rings don't arrive. the flags other Navias need ride in `playbackRate`,
//! which the server passes on as sent: whether this Navia shares at all, lets listeners control it, follows
//! someone or has a song queued. a change goes out in place, without a new player or session.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::client::{PlaybackState, same_user};
use crate::listen_along::{self as la, NowPlaying, SessionState};

/// a Navia's rate has twelve decimals: the speed in hundredths, its flags in the billionths, and after them three
/// digits that check both. other apps' rates stay what they are, rounded or odd ones included: 0.73 from a C++
/// client reads 0.730000019, which without the check would be flags. a minute of play moves by 0.06 µs per billionth.
const RATE_SCALE: f64 = 1e12;
const HUNDREDTH: u64 = 10_000_000_000;
const BILLIONTH: u64 = 1000;
/// set by every sharing Navia. the other bits mean something only with it.
const SHARE: u64 = 1;
const CONTROL: u64 = 2;
const FOLLOW: u64 = 4;
const QUEUE: u64 = 8;
/// four more bits are free. a version that doesn't know one leaves it alone.
const MAX_BITS: u64 = 255;

/// the least time between two checks a ring asks for, while following or hosting. after [`RING_BURST`] rings in a
/// row that brought nothing new it doubles with each, since on a busy server most are about other people.
pub const RING_GAP_CLOSE: Duration = Duration::from_millis(300);
/// the same while only Listening Now is shown.
pub const RING_GAP_LIST: Duration = Duration::from_secs(2);
/// a listening session rings this often by itself: each side's change, and both sides' answers to it.
const RING_BURST: u32 = 8;
/// the longest that gap gets while someone else shares.
const RING_GAP_SHARED: Duration = Duration::from_secs(2);
/// the polls while rings arrive, for a ring the server dropped (it holds one event per client).
pub const BACKUP_POLL: Duration = Duration::from_secs(15);
/// under [`la::LISTING_KEEP`], so a missed check doesn't empty the list.
pub const LIST_BACKUP_POLL: Duration = Duration::from_secs(30);
/// a report of ours rings our own stream too. none this long after one means rings don't get through.
const RING_DUE: Duration = Duration::from_secs(2);
/// a report this old is in `getNowPlaying`, or the server isn't showing it.
const OWN_SETTLE: Duration = Duration::from_secs(3);
/// the server drops a paused session after 30 minutes, so an older pause proves nothing.
const PAUSE_KEPT: Duration = Duration::from_secs(25 * 60);
/// checks in a row without our own sharing before the server counts as hiding it.
const STRIKES: u32 = 2;
/// a place this far from where play would have taken it is a change.
const MOVED_MS: u64 = 1500;

/// the listen-along state carried in the rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub control: bool,
    pub following: bool,
    pub queued: bool,
}

/// 1 to 997, so a rate without check digits never passes. the factors are ones no speed of two decimals runs into,
/// however a 32-bit client rounds or prints it.
fn check_digits(hundredths: u64, bits: u64) -> u64 {
    1 + (hundredths * 131 + bits * 419) % 997
}

/// the rate a sharing Navia reports, playing at `speed`.
pub fn pack_rate(speed: f64, flags: Flags) -> f64 {
    let hundredths = (speed * 100.0).round().max(1.0) as u64;
    let bits = SHARE | if flags.control { CONTROL } else { 0 } | if flags.following { FOLLOW } else { 0 } | if flags.queued { QUEUE } else { 0 };
    (hundredths * HUNDREDTH + bits * BILLIONTH + check_digits(hundredths, bits)) as f64 / RATE_SCALE
}

/// the speed in a reported rate, and the flags when a sharing Navia made it.
pub fn read_rate(rate: f64) -> (f64, Option<Flags>) {
    if !(rate > 0.0 && rate < 100.0) {
        return (1.0, None);
    }
    let whole = (rate * RATE_SCALE).round();
    let (hundredths, rest) = (whole as u64 / HUNDREDTH, whole as u64 % HUNDREDTH);
    let (bits, check) = (rest / BILLIONTH, rest % BILLIONTH);
    if whole / RATE_SCALE != rate || bits & SHARE == 0 || bits > MAX_BITS || check != check_digits(hundredths, bits) {
        return (rate, None);
    }
    (hundredths as f64 / 100.0, Some(Flags { control: bits & CONTROL != 0, following: bits & FOLLOW != 0, queued: bits & QUEUE != 0 }))
}

/// the rate as sent: the shortest text that reads back to the same number.
pub fn rate_text(rate: f64) -> String {
    format!("{rate}")
}

/// how long until the next poll. `close`: following someone or hosting with control on.
/// with rings arriving, only the short windows at a session song's end and while a change waits
/// for the other side are polled as often as without them.
pub fn poll_every(ring_ok: bool, close: bool, session: bool, left_ms: Option<u64>, waiting: bool, sending: bool) -> Duration {
    if !close {
        return if ring_ok { LIST_BACKUP_POLL } else { la::LIST_POLL };
    }
    let paced = la::check_every(session, left_ms, waiting);
    if !ring_ok || paced == la::END_POLL || sending { paced } else { BACKUP_POLL }
}

#[derive(Clone, Debug)]
struct OwnReport {
    rate: f64,
    state: PlaybackState,
    at: Instant,
}

/// someone else's shared session at the last check.
#[derive(Clone, Debug)]
struct Other {
    user: String,
    player: String,
    song_id: String,
    state: Option<SessionState>,
    rate: Option<f64>,
    position_ms: u64,
    at: Instant,
}

impl Other {
    fn of(e: &NowPlaying) -> Self {
        Self { user: e.user.clone(), player: e.player.clone(), song_id: e.song.id.clone(), state: e.state, rate: e.rate, position_ms: e.position_ms.unwrap_or(0), at: Instant::now() }
    }

    /// the same session, where play has taken it since.
    fn went_on_as(&self, now: &Self) -> bool {
        let played = if self.state == Some(SessionState::Playing) { (now.at.duration_since(self.at).as_millis() as f64 * self.rate.map_or(1.0, |r| read_rate(r).0)) as u64 } else { 0 };
        (&self.user, &self.player, &self.song_id, self.state, self.rate) == (&now.user, &now.player, &now.song_id, now.state, now.rate)
            && now.position_ms.abs_diff(self.position_ms + played) <= MOVED_MS
    }
}

#[derive(Debug, Default)]
struct State {
    generation: u64,
    connected: bool,
    /// a report of ours went out and hasn't rung yet.
    awaiting: Option<Instant>,
    /// our last answered report rang in time.
    timely: bool,
    others: Vec<Other>,
    /// the generation at the last check, and checks in a row a ring asked for that brought nothing new.
    checked: u64,
    idle: u32,
    report: Option<OwnReport>,
    unseen: u32,
    lost: bool,
    hidden: bool,
}

/// one account's channel, shared by every copy of its client.
#[derive(Debug, Default)]
pub struct ListenChannel {
    state: Mutex<State>,
    rang: Condvar,
}

impl ListenChannel {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wake(&self, mut st: std::sync::MutexGuard<'_, State>) {
        st.generation += 1;
        self.rang.notify_all();
    }

    /// the server said a now-playing session changed.
    pub fn ring(&self) {
        let mut st = self.state();
        if let Some(sent) = st.awaiting.take() {
            st.timely = sent.elapsed() <= RING_DUE;
        }
        self.wake(st);
    }

    /// whether the event stream is open now. either way rings may have been missed, so it counts as one.
    pub fn set_connected(&self, on: bool) {
        let mut st = self.state();
        if st.connected != on {
            st.connected = on;
            st.awaiting = None;
            self.wake(st);
        }
    }

    pub fn generation(&self) -> u64 {
        self.state().generation
    }

    /// waits for a ring after `seen`, at most `timeout`, and gives the generation then.
    pub fn wait(&self, seen: u64, timeout: Duration) -> u64 {
        let st = self.state();
        let (st, _) = self.rang.wait_timeout_while(st, timeout, |st| st.generation == seen).unwrap_or_else(|e| e.into_inner());
        st.generation
    }

    /// rings can be relied on: the stream is open, and our own last report rang it in time. without a
    /// report of ours there's no telling, as a proxy may hold the stream back.
    pub fn ring_ok(&self) -> bool {
        let st = self.state();
        st.connected && st.timely && st.awaiting.is_none_or(|sent| sent.elapsed() <= RING_DUE)
    }

    /// the least time between two checks a ring asks for. `close`: following someone or hosting with control on.
    pub fn ring_gap(&self, close: bool) -> Duration {
        let st = self.state();
        let (least, most) = match (close, st.others.is_empty()) {
            (true, false) => (RING_GAP_CLOSE, RING_GAP_SHARED),
            (true, true) => (RING_GAP_CLOSE, la::FOLLOW_POLL),
            (false, _) => (RING_GAP_LIST, la::LIST_POLL),
        };
        (least * 2u32.pow(st.idle.saturating_sub(RING_BURST).min(8))).min(most)
    }

    /// a live report is about to go out. its ring comes back before its reply.
    pub fn report_sent(&self) {
        let mut st = self.state();
        if st.connected && st.awaiting.is_none_or(|sent| sent.elapsed() > RING_DUE) {
            st.awaiting = Some(Instant::now());
        }
    }

    /// the report didn't get through, so no ring is due.
    pub fn report_failed(&self) {
        self.state().awaiting = None;
    }

    pub fn note_report(&self, rate: f64, state: PlaybackState) {
        self.state().report = Some(OwnReport { rate, state, at: Instant::now() });
    }

    /// the server leaves our own session out of `getNowPlaying` or changes its rate, so nobody here can be seen sharing.
    pub fn hidden(&self) -> bool {
        self.state().hidden
    }

    /// true once after the server lost our session (it restarted, or a report never reached it).
    pub fn take_lost(&self) -> bool {
        std::mem::take(&mut self.state().lost)
    }

    /// looks for our own session in a `getNowPlaying` answer read as `user`, and for what changed with others.
    pub fn note_entries(&self, entries: &[NowPlaying], user: &str) {
        let mut st = self.state();
        let others: Vec<Other> = entries.iter().filter(|e| e.shared() && !same_user(&e.user, user)).map(Other::of).collect();
        let same = others.len() == st.others.len() && st.others.iter().zip(&others).all(|(was, now)| was.went_on_as(now));
        st.idle = if same && st.generation != st.checked { st.idle.saturating_add(1) } else { 0 };
        st.checked = st.generation;
        st.others = others;
        let Some(report) = st.report.clone() else { return };
        let live = match report.state {
            PlaybackState::Stopped => false,
            PlaybackState::Paused => report.at.elapsed() < PAUSE_KEPT,
            _ => true,
        };
        if !live || report.at.elapsed() < OWN_SETTLE {
            return;
        }
        if read_rate(report.rate).1.is_none() {
            return;
        }
        if entries.iter().any(|e| e.shared() && same_user(&e.user, user)) {
            (st.unseen, st.lost, st.hidden) = (0, false, false);
            return;
        }
        st.unseen += 1;
        st.hidden = st.unseen >= STRIKES;
        st.lost = !st.hidden;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Song;

    fn entry(user: &str, rate: Option<f64>) -> NowPlaying {
        NowPlaying { user: user.into(), player: "Navia".into(), song: Song { id: "s".into(), ..Default::default() }, state: Some(SessionState::Playing), position_ms: Some(0), minutes_ago: 0, rate }
    }

    fn aged(channel: &ListenChannel, by: Duration) {
        let mut st = channel.state();
        if let Some(r) = st.report.as_mut() {
            r.at -= by;
        }
        if let Some(at) = st.awaiting.as_mut() {
            *at -= by;
        }
    }

    #[test]
    fn speed_and_flags_read_back_through_json_at_any_speed() {
        for hundredths in 1..=1000u32 {
            let speed = f64::from(hundredths) / 100.0;
            for bits in 0..8u8 {
                let flags = Flags { control: bits & 1 != 0, following: bits & 2 != 0, queued: bits & 4 != 0 };
                let sent = pack_rate(speed, flags);
                // out as text in a query, stored as a double, back as a JSON number
                let stored: f64 = rate_text(sent).parse().unwrap();
                let json = serde_json::to_string(&serde_json::json!({ "playbackRate": stored })).unwrap();
                let back = serde_json::from_str::<serde_json::Value>(&json).unwrap()["playbackRate"].as_f64().unwrap();
                assert_eq!(read_rate(back), (speed, Some(flags)), "{json}");
                assert!((sent - speed).abs() < 3e-7);
            }
        }
        assert_eq!(rate_text(pack_rate(1.25, Flags { control: true, ..Default::default() })), "1.250000003684");
    }

    #[test]
    fn other_apps_speeds_are_never_flags() {
        let plain = |rate: f64| assert_eq!(read_rate(rate), (rate, None), "{rate}");
        for rate in [1.0, 1.333333, 1.0 / 3.0, 2.0f64.powf(1.0 / 12.0), 1.1 * 1.1, 0.1 + 0.2, 1.0 + 1e-9, 1.000000003, 1.250000003, 1.0 + f64::EPSILON, 48.0 / 44.1, 99.99] {
            plain(rate);
        }
        for hundredths in 1..=1000u32 {
            let speed = hundredths as f32 / 100.0;
            plain(f64::from(speed));
            for decimals in 1..=11 {
                // a 32-bit speed written with so many decimals, and steps no larger than the flags around it
                plain(format!("{:.decimals$}", f64::from(speed)).parse::<f64>().unwrap().max(0.01));
                plain(format!("{:.decimals$}", f64::from(speed) + 77e-9).parse::<f64>().unwrap().max(0.01));
            }
        }
        for odd in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e300] {
            assert_eq!(read_rate(odd), (1.0, None));
        }
    }

    #[test]
    fn a_later_versions_flag_doesnt_hide_the_ones_known_here() {
        let bits = SHARE | FOLLOW | 64;
        let rate = (150 * HUNDREDTH + bits * BILLIONTH + check_digits(150, bits)) as f64 / RATE_SCALE;
        assert_eq!(read_rate(rate), (1.5, Some(Flags { following: true, ..Default::default() })));
    }

    #[test]
    fn polls_slow_down_only_while_rings_arrive_and_keep_the_session_end_pace() {
        assert_eq!(poll_every(false, false, false, None, false, false), la::LIST_POLL);
        assert_eq!(poll_every(true, false, false, None, false, false), LIST_BACKUP_POLL);
        assert_eq!(poll_every(false, true, false, None, false, false), la::FOLLOW_POLL);
        assert_eq!(poll_every(true, true, false, None, false, false), BACKUP_POLL);
        assert_eq!(poll_every(true, true, true, Some(5_000), false, false), la::END_POLL);
        assert_eq!(poll_every(true, true, false, None, false, true), la::FOLLOW_POLL);
    }

    #[test]
    fn rings_count_only_once_our_own_report_rang_back_in_time() {
        let channel = ListenChannel::default();
        channel.set_connected(true);
        assert!(!channel.ring_ok(), "nothing has shown yet that rings get through");
        // the ring of a report comes before its reply
        channel.report_sent();
        channel.ring();
        channel.note_report(1.0, PlaybackState::Playing);
        aged(&channel, RING_DUE * 2);
        assert!(channel.ring_ok());
        // the next one doesn't ring
        channel.report_sent();
        assert!(channel.ring_ok(), "a report just sent is given time");
        aged(&channel, RING_DUE + Duration::from_millis(100));
        assert!(!channel.ring_ok());
        // a ring held back this long is no better
        channel.ring();
        assert!(!channel.ring_ok());
        channel.report_sent();
        channel.ring();
        assert!(channel.ring_ok());
        channel.set_connected(false);
        assert!(!channel.ring_ok());
        // reports sent while the stream was down say nothing about it
        channel.report_sent();
        aged(&channel, RING_DUE * 2);
        channel.set_connected(true);
        assert!(channel.ring_ok());
    }

    #[test]
    fn the_stream_coming_and_going_counts_as_a_ring() {
        let channel = ListenChannel::default();
        for on in [true, false] {
            let seen = channel.generation();
            channel.set_connected(on);
            assert_eq!(channel.generation(), seen + 1);
            channel.set_connected(on);
            assert_eq!(channel.generation(), seen + 1);
        }
    }

    #[test]
    fn rings_about_other_people_cost_no_more_than_polling() {
        let shared = |song: &str, at: u64| NowPlaying { position_ms: Some(at), song: Song { id: song.into(), ..Default::default() }, ..entry("ann", Some(pack_rate(1.0, Flags::default()))) };
        let channel = ListenChannel::default();
        let check = |entries: &[NowPlaying]| {
            channel.ring();
            channel.note_entries(entries, "jo");
        };
        // nobody shares
        for _ in 0..RING_BURST {
            check(&[entry("sam", Some(1.0))]);
        }
        assert_eq!(channel.ring_gap(true), RING_GAP_CLOSE, "a lively session isn't slowed down");
        for _ in 0..8 {
            check(&[entry("sam", Some(1.0))]);
        }
        assert_eq!((channel.ring_gap(true), channel.ring_gap(false)), (la::FOLLOW_POLL, la::LIST_POLL));
        // a change with someone who shares is worth the next look at once
        check(&[shared("s1", 0)]);
        assert_eq!((channel.ring_gap(true), channel.ring_gap(false)), (RING_GAP_CLOSE, RING_GAP_LIST));
        for _ in 0..RING_BURST {
            check(&[shared("s1", 0)]);
        }
        assert_eq!(channel.ring_gap(true), RING_GAP_CLOSE, "a lively session isn't slowed down");
        for _ in 0..8 {
            check(&[shared("s1", 0)]);
        }
        assert_eq!(channel.ring_gap(true), RING_GAP_SHARED);
        check(&[shared("s1", 60_000)]);
        assert_eq!(channel.ring_gap(true), RING_GAP_CLOSE, "they seeked");
        check(&[shared("s1", 60_000)]);
        channel.note_entries(&[shared("s1", 60_000)], "jo");
        assert_eq!(channel.ring_gap(true), RING_GAP_CLOSE, "a quiet spell");
    }

    #[test]
    fn our_sharing_unseen_twice_hides_the_feature_and_coming_back_shows_it() {
        let rate = pack_rate(1.0, Flags { control: true, ..Default::default() });
        // left out, or there with the rate changed or dropped
        for answer in [vec![], vec![entry("jo", Some(1.0))], vec![entry("jo", None)], vec![entry("jo", Some(1.000000003))], vec![entry("ann", Some(rate))]] {
            let channel = ListenChannel::default();
            channel.note_report(rate, PlaybackState::Playing);
            channel.note_entries(&answer, "jo");
            assert!(!channel.hidden() && !channel.take_lost(), "too soon after the report");
            aged(&channel, OWN_SETTLE);
            channel.note_entries(&answer, "jo");
            assert!(!channel.hidden());
            assert!(channel.take_lost() && !channel.take_lost(), "the first time it's told again");
            channel.note_entries(&answer, "jo");
            assert!(channel.hidden() && !channel.take_lost());
            channel.note_entries(&answer, "jo");
            assert!(channel.hidden() && !channel.take_lost(), "and stays so without more reports");
            channel.note_entries(&[entry("Jo", Some(rate))], "jo");
            assert!(!channel.hidden());
        }
    }

    #[test]
    fn a_stop_an_old_pause_or_sharing_off_proves_nothing() {
        let shared = pack_rate(1.0, Flags::default());
        for (rate, state, age) in [(shared, PlaybackState::Stopped, OWN_SETTLE), (shared, PlaybackState::Paused, PAUSE_KEPT), (1.0, PlaybackState::Playing, OWN_SETTLE)] {
            let channel = ListenChannel::default();
            channel.note_report(rate, state);
            aged(&channel, age);
            for _ in 0..3 {
                channel.note_entries(&[], "jo");
            }
            assert!(!channel.hidden() && !channel.take_lost());
        }
    }
}
