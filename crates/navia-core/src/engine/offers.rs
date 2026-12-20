//! what the library keeps of Autoplay's offers across launches: the last songs it suggested, which it leaves out of the
//! next lists while others fit, and the rows passed over, which the Fewer Repeats shuffle counts.

use rusqlite::params;

use super::playlog::PlayEvent;
use crate::library::Library;

const DAY_MS: i64 = 86_400_000;
/// a restored song counts as Autoplay's only when an offer showed it this lately.
pub const RESTORED_KEEP_MS: i64 = DAY_MS;
const PASSED_KEEP_DAYS: i64 = super::fatigue::WINDOW_DAYS;

/// how many suggestions are remembered at most. a count and never a time: each new one pushes out the oldest.
pub const SUGGESTED_MAX: usize = 200;
/// a suggestion's `track` when its name must not leave this computer.
pub const KEEP_HERE: &str = "";

/// the lead of the context that suggested a song last, and when.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub lead: String,
    pub shown_ms: i64,
    pub mode: super::AutoplayMode,
}

/// a song Autoplay suggested, with its outside id when known ([`KEEP_HERE`] when it must not be sent).
#[derive(Clone, Debug, PartialEq)]
pub struct Suggested {
    pub song_id: String,
    pub track: Option<String>,
}

/// notes songs an offer for `lead` put on show, in their order. one suggested before moves to the newest place.
pub fn note_shown(db: &Library, lead: &str, mode: super::AutoplayMode, songs: &[Suggested], now: i64) {
    if songs.is_empty() {
        return;
    }
    let done = db.write_quiet(|tx| {
        let mut st = tx.prepare_cached(
            "INSERT INTO autoplay_shown(song_id, lead, shown_ms, mode, place, track) VALUES (?1, ?2, ?3, ?4, (SELECT coalesce(max(place), 0) + 1 FROM autoplay_shown), ?5)
             ON CONFLICT(song_id) DO UPDATE SET lead = excluded.lead, shown_ms = excluded.shown_ms, mode = excluded.mode, place = excluded.place, track = coalesce(nullif(excluded.track, ''), track, excluded.track)",
        )?;
        for s in songs {
            st.execute(params![s.song_id, lead, now, mode.as_str(), s.track])?;
        }
        trim(tx)
    });
    if let Err(e) = done {
        tracing::warn!("autoplay shown: {e}");
    }
}

pub(crate) fn trim(tx: &rusqlite::Transaction) -> crate::Result<()> {
    tx.execute("DELETE FROM autoplay_shown WHERE place <= (SELECT place FROM autoplay_shown ORDER BY place DESC LIMIT 1 OFFSET ?1)", [SUGGESTED_MAX as i64])?;
    Ok(())
}

/// what Autoplay suggested last, the longest ago first.
pub fn suggested(db: &Library) -> Vec<Suggested> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT song_id, track FROM autoplay_shown ORDER BY place")?;
        let rows = st.query_map([], |r| Ok(Suggested { song_id: r.get(0)?, track: r.get(1)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .unwrap_or_default()
}

/// notes Autoplay rows the listener passed over: jumped past to play a later one, or removed.
pub fn note_passed(db: &Library, ids: &[String], now: i64) {
    if ids.is_empty() {
        return;
    }
    let done = db.write_quiet(|tx| {
        let mut st = tx.prepare_cached("INSERT INTO autoplay_passed(song_id, at_ms) VALUES (?1, ?2)")?;
        for id in ids {
            st.execute(params![id, now])?;
        }
        tx.execute("DELETE FROM autoplay_passed WHERE at_ms < ?1", [now - PASSED_KEEP_DAYS * DAY_MS])?;
        Ok(())
    });
    if let Err(e) = done {
        tracing::warn!("autoplay passed: {e}");
    }
}

/// rows passed over since `since_ms`, oldest first.
pub fn passed_since(db: &Library, since_ms: i64) -> Vec<(String, i64)> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT song_id, at_ms FROM autoplay_passed WHERE at_ms >= ?1 ORDER BY at_ms, rowid")?;
        let rows = st.query_map([since_ms], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .unwrap_or_default()
}

pub fn shown(db: &Library, song_id: &str) -> Option<Shown> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT lead, shown_ms, mode FROM autoplay_shown WHERE song_id = ?1")?;
        let mut rows = st.query_map([song_id], |r| {
            let mode: String = r.get(2)?;
            Ok(Shown { lead: r.get(0)?, shown_ms: r.get(1)?, mode: super::AutoplayMode::parse(&mode).unwrap_or_default() })
        })?;
        Ok(rows.next().transpose()?)
    })
    .ok()
    .flatten()
}

/// whether a song starting with no offer in memory, as after a relaunch, was handed over by Autoplay: an offer showed
/// it in the last [`RESTORED_KEEP_MS`], it hasn't played since, and what played before it was Autoplay's or that
/// offer's lead. the caller checks it was reached by advancing.
pub fn restored_pick(db: &Library, song_id: &str, previous: Option<&PlayEvent>, now: i64) -> Option<super::AutoplayMode> {
    let s = shown(db, song_id).filter(|s| now - s.shown_ms < RESTORED_KEEP_MS)?;
    let previous = previous?;
    let follows = matches!(previous.origin, super::playlog::Origin::Autoplay(_)) || previous.song_id == s.lead;
    let played_since = db.read(|c| Ok(c.query_row("SELECT count(*) FROM play_event WHERE song_id = ?1 AND started_ms >= ?2", params![song_id, s.shown_ms], |r| r.get::<_, i64>(0))?)).unwrap_or(1) > 0;
    (follows && !played_since).then_some(s.mode)
}
