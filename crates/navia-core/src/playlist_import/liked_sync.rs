//! Liked Songs on Spotify merged with the favorites on the server. one way, new likes become
//! favorites (a song unstarred here isn't starred again), two-way, likes and un-likes go both
//! ways. likes the library lacks are skipped. both sides are compared with what they agreed on at
//! the last merge, kept in `liked_sync_base`. a song leaves Spotify's Liked Songs only when its
//! favorite was seen going from liked to not liked here (`liked_unstarred`) and the server still has
//! the song and says it isn't one, never because the local copy or the server lacks it.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use super::spotify_library::{LibraryError, SpotifyLibrary};
use super::spotify_sync::find_on_spotify;
use super::progress::{self, Running};
use super::{Confidence, Service, SourceTrack, auto_sync, match_playlist, matcher};
use crate::deezer::{Deezer, UserAction};
use crate::library::sync::Syncer;
use crate::library::whereabouts::{Presence, older_ids, whereabouts};
use crate::library::{Library, StarTable};

pub(crate) const MODE_KEY: &str = "spotify_liked_mode";
/// what [`auto_sync::exclusive`] knows the merge by, so two never overlap.
pub const LOCK: &str = "spotify:liked";
/// favorites looked up on Spotify in one merge at most, the rest wait for the next.
pub const LOOKUPS: usize = super::spotify_sync::SPOTIFY_LOOKUPS;

/// how Liked Songs stays merged with the favorites.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LikedMode {
    #[default]
    Off,
    /// new likes on Spotify become favorites.
    Sync,
    /// likes and un-likes go both ways.
    TwoWay,
}

/// off while the server has favorites off, with the chosen mode kept for when they're back.
pub fn mode(db: &Library) -> LikedMode {
    if db.favorites_off() { LikedMode::Off } else { chosen_mode(db) }
}

/// the mode chosen, kept while the server has favorites off.
pub fn chosen_mode(db: &Library) -> LikedMode {
    match db.meta(MODE_KEY).ok().flatten().as_deref() {
        Some("sync") => LikedMode::Sync,
        Some("two_way") => LikedMode::TwoWay,
        _ => LikedMode::Off,
    }
}

/// a new mode starts from nothing agreed, except one way after two-way, which keeps the likes it
/// already handled.
pub fn set_mode(db: &Library, next: LikedMode) -> crate::Result<()> {
    let before = chosen_mode(db);
    // choosing the mode it has keeps the unlikes waiting.
    if before == next {
        return Ok(());
    }
    let keep = before == LikedMode::TwoWay && next == LikedMode::Sync;
    db.set_meta(MODE_KEY, match next {
        LikedMode::Off => None,
        LikedMode::Sync => Some("sync"),
        LikedMode::TwoWay => Some("two_way"),
    })?;
    if !keep {
        write_base(db, &[])?;
    }
    db.write_quiet(|tx| Ok(tx.execute("DELETE FROM liked_unstarred", []).map(drop)?))?;
    Ok(())
}

/// favorites unstarred since the last merge, of songs still in the library.
fn unstarred(db: &Library) -> crate::Result<HashSet<String>> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT song_id FROM liked_unstarred WHERE song_id IN (SELECT id FROM song)")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<HashSet<String>>>()?)
    })
}

fn forget_unstarred(db: &Library, songs: &[String]) -> crate::Result<()> {
    if songs.is_empty() {
        return Ok(());
    }
    db.write_quiet(|tx| {
        let mut st = tx.prepare_cached("DELETE FROM liked_unstarred WHERE song_id = ?1")?;
        for s in songs {
            st.execute([s])?;
        }
        Ok(())
    })
}

/// why changes here can't reach Spotify now: the local favorites may not be the server's.
fn unsure(syncer: &Syncer, db: &Library, starred: &HashSet<String>, pairs: &[Pair]) -> crate::Result<Option<&'static str>> {
    let client = syncer.client();
    if client.login_refused() || client.is_offline() {
        return Ok(Some("the server login isn't working"));
    }
    if db.syncing() {
        return Ok(Some("a library sync is under way"));
    }
    if !db.matched_since_open() {
        return Ok(Some("the library hasn't matched the server since it opened"));
    }
    if !db.read(|c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM song)", [], |r| r.get::<_, bool>(0))?))? {
        return Ok(Some("the library is empty"));
    }
    if starred.is_empty() && pairs.iter().any(|(r, s)| r.is_some() && s.is_some()) {
        return Ok(Some("no favorites while likes are paired"));
    }
    Ok(None)
}

/// what starts a merge.
#[derive(Clone, Debug, PartialEq)]
pub enum Pass {
    /// read every like.
    Full,
    /// likes the push named: (track id, removed). Spotify's other likes are as agreed.
    Pushed(Vec<(String, bool)>),
    /// favorites changed here, Spotify is as agreed.
    Local,
    /// "Merge once": every like in the library becomes a favorite, nothing is kept.
    Once,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LikedReport {
    pub starred: usize,
    pub unstarred: usize,
    pub liked: usize,
    pub unliked: usize,
    /// new likes the library doesn't have.
    pub not_in_library: usize,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum LikedError {
    #[error("Liked Songs isn't merged with the favorites")]
    Off,
    #[error(transparent)]
    Spotify(#[from] LibraryError),
    #[error("{0}")]
    Server(String),
}

impl From<crate::Error> for LikedError {
    fn from(e: crate::Error) -> Self {
        LikedError::Server(e.to_string())
    }
}

/// one agreed pair: a like (`None` when Spotify lacks the favorite) and its song (`None` when
/// the library lacks the like).
type Pair = (Option<String>, Option<String>);

fn base(db: &Library) -> Vec<Pair> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT remote_id, song_id FROM liked_sync_base")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<Pair>>>()?)
    })
    .unwrap_or_default()
}

fn write_base(db: &Library, pairs: &[Pair]) -> crate::Result<()> {
    db.write_quiet(|tx| {
        tx.execute("DELETE FROM liked_sync_base", [])?;
        let mut st = tx.prepare_cached("INSERT INTO liked_sync_base(remote_id, song_id) VALUES (?1, ?2)")?;
        for (r, s) in pairs {
            st.execute(params![r, s])?;
        }
        Ok(())
    })
}

/// the library song each like is, Exact or Likely only, `lookups` lets new likes ask Deezer for
/// an ISRC (in a merge on its own only with the switch on), otherwise it's names only and nothing
/// leaves the app.
async fn match_likes(db: &Library, deezer: &Deezer, tracks: &mut Vec<SourceTrack>, lookups: bool, running: Option<&Running>) -> Vec<Option<String>> {
    let action = if lookups { UserAction::unless_automatic(db) } else { None };
    let matches = if let Some(action) = action {
        match_playlist(db, deezer, Service::Spotify, tracks, action, progress::heard_by(running, |_| {})).await.0
    } else {
        let (db, list, key) = (db.clone(), tracks.clone(), running.map(|r| r.key().to_string()));
        tokio::task::spawn_blocking(move || {
            let of = list.len();
            matcher::match_tracks(&db, &list, |i, _| {
                if let Some(key) = &key {
                    progress::set(key, progress::Count { done: i + 1, of });
                }
            })
        })
        .await
        .unwrap_or_default()
    };
    let mut out: Vec<Option<String>> = matches.iter().map(|m| m.found.as_ref().filter(|_| matches!(m.confidence(), Some(Confidence::Exact | Confidence::Likely))).map(|c| c.song.id.clone())).collect();
    out.resize(tracks.len(), None);
    out
}

/// one merge of Liked Songs with the favorites, as the stored mode says (or once).
pub async fn merge(syncer: &Syncer, db: &Library, deezer: &Deezer, lib: &SpotifyLibrary, pass: Pass) -> Result<LikedReport, LikedError> {
    let two_way = match (&pass, mode(db)) {
        _ if db.favorites_off() => return Err(LikedError::Off),
        (Pass::Once, _) => false,
        (_, LikedMode::Off) => return Err(LikedError::Off),
        (_, m) => m == LikedMode::TwoWay,
    };
    // the small merges after a single like or unlike run unseen.
    let running = if matches!(pass, Pass::Full | Pass::Once) { Running::start(LOCK) } else { None };
    auto_sync::exclusive(LOCK, merge_now(syncer, db, deezer, lib, pass, two_way, running.as_ref())).await
}

async fn merge_now(syncer: &Syncer, db: &Library, deezer: &Deezer, lib: &SpotifyLibrary, pass: Pass, two_way: bool, running: Option<&Running>) -> Result<LikedReport, LikedError> {
    let mut report = LikedReport::default();
    let agreed = || if pass == Pass::Once { Vec::new() } else { base(db) };
    let known: HashSet<String> = agreed().into_iter().filter_map(|(r, _)| r).collect();
    if let Pass::Pushed(changes) = &pass
        && changes.iter().all(|(id, removed)| known.contains(id) != *removed)
    {
        // already agreed, often Navia's own like or un-like coming back.
        return Ok(report);
    }
    syncer.refresh_stars().await?;
    // read once the server has answered, as that can give every song a new id.
    let mut pairs = agreed();
    let starred: HashSet<String> = db.starred_ids(StarTable::Song)?.into_iter().collect();
    let removed = if two_way { unstarred(db)? } else { HashSet::new() };
    // paired songs that aren't favorites now, though nobody may have taken them off.
    let mut places: HashMap<String, Presence> = HashMap::new();
    let lost: HashSet<String> = if two_way { pairs.iter().filter_map(|(_, s)| s.clone()).filter(|s| !starred.contains(s)).collect() } else { HashSet::new() };
    if !lost.is_empty() {
        let here = db.song_ids()?;
        places = whereabouts(syncer.client(), db, lost.into_iter().filter(|s| removed.contains(s) || !here.contains(s))).await;
        let unknown: HashSet<String> = places.iter().filter(|(_, p)| **p == Presence::Unknown).map(|(s, _)| s.clone()).collect();
        let older = older_ids(&unknown, &here);
        for (_, song) in &mut pairs {
            let Some(s) = song.clone().filter(|s| unknown.contains(s)) else { continue };
            if let Some(old) = older.get(&s) {
                *song = Some(old.clone());
            } else if pass == Pass::Full && !here.contains(&s) {
                // the server has a new id for it, if it has it at all: matched by name below.
                *song = None;
            }
        }
        pairs.retain(|(r, s)| r.is_some() || s.is_some());
    }

    // Spotify's side: the likes new since the last merge, and the ones gone.
    let (mut fresh, gone): (Vec<SourceTrack>, HashSet<String>) = match &pass {
        Pass::Local => (Vec::new(), HashSet::new()),
        Pass::Full | Pass::Once => {
            let read = lib.liked_songs().await?;
            let all = read.tracks;
            let now: HashSet<&str> = all.iter().map(|t| t.id.as_str()).collect();
            // a read cut short, or empty against agreed likes, says nothing about likes gone.
            let whole = read.whole && !(all.is_empty() && !known.is_empty());
            let gone = if whole { known.iter().filter(|r| !now.contains(r.as_str())).cloned().collect() } else { HashSet::new() };
            // likes the library lacked last time are matched again by name: it may have them now.
            let lacked: HashSet<&str> = pairs.iter().filter(|(_, s)| s.is_none()).filter_map(|(r, _)| r.as_deref()).collect();
            let mut again: Vec<SourceTrack> = all.iter().filter(|t| lacked.contains(t.id.as_str())).cloned().collect();
            if !again.is_empty() {
                let found = match_likes(db, deezer, &mut again, false, None).await;
                // oldest like first, as below.
                for (t, s) in again.iter().zip(found).rev() {
                    if let Some(s) = s {
                        pairs.retain(|(r, x)| !(r.as_deref() == Some(t.id.as_str()) && x.is_none()));
                        pairs.push((Some(t.id.clone()), Some(s.clone())));
                        if !starred.contains(&s) {
                            syncer.set_songs_starred(std::slice::from_ref(&s), true).await?;
                            report.starred += 1;
                        }
                    }
                }
            }
            (all.into_iter().filter(|t| !known.contains(&t.id)).collect(), gone)
        }
        Pass::Pushed(changes) => {
            let added: HashSet<&str> = changes.iter().filter(|(id, removed)| !removed && !known.contains(id)).map(|(id, _)| id.as_str()).collect();
            let gone = changes.iter().filter(|(id, removed)| *removed && known.contains(id)).map(|(id, _)| id.clone()).collect();
            let mut fresh = Vec::new();
            if !added.is_empty() {
                let newest = lib.newest_likes().await?;
                fresh = newest.into_iter().filter(|t| added.contains(t.id.as_str())).collect();
                if fresh.len() < added.len() {
                    // older than the newest page: read them all.
                    return Box::pin(merge_now(syncer, db, deezer, lib, Pass::Full, two_way, running)).await;
                }
            }
            (fresh, gone)
        }
    };

    // new likes become favorites.
    let songs = match_likes(db, deezer, &mut fresh, true, running).await;
    let mut star = Vec::new();
    for (t, s) in fresh.iter().zip(&songs) {
        match s {
            Some(s) if !starred.contains(s) && !star.contains(s) => star.push(s.clone()),
            Some(_) => {}
            None => report.not_in_library += 1,
        }
        pairs.push((Some(t.id.clone()), s.clone()));
    }
    // the server dates each star in request order, so the oldest like goes first and the newest ends newest.
    star.reverse();
    syncer.set_songs_starred(&star, true).await?;
    report.starred += star.len();

    // likes gone from Spotify: one way forgets them, so a like again counts as new.
    let mut unstar = Vec::new();
    if two_way {
        let gone_songs: HashSet<&str> = pairs.iter().filter(|(r, _)| r.as_ref().is_some_and(|r| gone.contains(r))).filter_map(|(_, s)| s.as_deref()).collect();
        let still: HashSet<&str> = pairs.iter().filter(|(r, _)| r.as_ref().is_some_and(|r| !gone.contains(r))).filter_map(|(_, s)| s.as_deref()).collect();
        unstar = gone_songs.iter().filter(|s| !still.contains(*s) && starred.contains(**s)).map(|s| s.to_string()).collect();
        let more: Vec<String> = gone_songs.iter().filter(|s| !starred.contains(**s) && !places.contains_key(**s)).map(|s| s.to_string()).collect();
        places.extend(whereabouts(syncer.client(), db, more).await);
    }
    // a like taken back on Spotify while its song is missing here waits, so its favorite goes once the song is back.
    let waits = |s: &str| two_way && !starred.contains(s) && matches!(places.get(s), None | Some(Presence::Away));
    pairs.retain(|(r, s)| !r.as_ref().is_some_and(|r| gone.contains(r)) || s.as_deref().is_some_and(waits));
    syncer.set_songs_starred(&unstar, false).await?;
    // un-likes on Spotify aren't removals here.
    forget_unstarred(db, &unstar)?;
    report.unstarred = unstar.len();

    let now_starred: HashSet<String> = starred.iter().cloned().chain(star.iter().cloned()).filter(|s| !unstar.contains(s)).collect();
    let unsure = if two_way { unsure(syncer, db, &now_starred, &pairs)? } else { None };
    if let Some(why) = unsure {
        tracing::info!("Liked Songs: nothing sent to Spotify, {why}");
    }
    if two_way && unsure.is_none() {
        // only favorites seen going from liked to not liked here leave Liked Songs, and only while the server has the song.
        let taken_off = |s: &String| removed.contains(s) && !now_starred.contains(s) && places.get(s) == Some(&Presence::Here { starred: false });
        let missing = |s: &String| !now_starred.contains(s) && if removed.contains(s) { matches!(places.get(s), None | Some(Presence::Away)) } else { places.get(s) == Some(&Presence::Away) };
        let unlike: Vec<String> = pairs.iter().filter(|(r, s)| r.is_some() && s.as_ref().is_some_and(taken_off)).filter_map(|(r, _)| r.clone()).collect();
        lib.unlike(&unlike).await?;
        report.unliked = unlike.len();
        let paired: HashSet<&String> = pairs.iter().filter_map(|(_, s)| s.as_ref()).collect();
        forget_unstarred(db, &removed.iter().filter(|s| !paired.contains(s) || !missing(s)).cloned().collect::<Vec<_>>())?;
        let unlike: HashSet<String> = unlike.into_iter().collect();
        pairs.retain(|(r, s)| !(r.as_ref().is_some_and(|r| unlike.contains(r))) && s.as_ref().is_none_or(|s| r.is_some() || now_starred.contains(s) || missing(s)));

        // favorites new here are found on Spotify and liked there.
        let paired: HashSet<String> = pairs.iter().filter_map(|(_, s)| s.clone()).collect();
        let liked_now: HashSet<String> = pairs.iter().filter_map(|(r, _)| r.clone()).collect();
        let mut asked = 0;
        let mut like = Vec::new();
        for id in db.starred_ids(StarTable::Song)?.into_iter().filter(|s| now_starred.contains(s) && !paired.contains(s)) {
            if asked >= LOOKUPS {
                break;
            }
            let Some(song) = db.song(&id)? else { continue };
            asked += 1;
            match find_on_spotify(lib, &song).await {
                Ok(Some(hit)) => {
                    if !liked_now.contains(&hit.id) && !like.contains(&hit.id) {
                        like.push(hit.id.clone());
                    }
                    pairs.push((Some(hit.id), Some(id)));
                }
                Ok(None) => pairs.push((None, Some(id))),
                Err(e @ LibraryError::Busy { .. }) => return Err(e.into()),
                Err(_) => {}
            }
        }
        lib.like(&like).await?;
        report.liked = like.len();
    }

    if pass != Pass::Once {
        write_base(db, &pairs)?;
    }
    Ok(report)
}

/// pairs kept, for tests and diagnostics: (like, song).
pub fn agreed(db: &Library) -> Vec<(Option<String>, Option<String>)> {
    base(db)
}

/// the push's text form: `{"items":[{"identifier","removed"}...]}`.
pub fn pushed_changes(text: &str) -> Vec<(String, bool)> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return Vec::new() };
    v.get("items")
        .and_then(|i| i.as_array())
        .into_iter()
        .flatten()
        .filter(|i| i.get("type").and_then(|t| t.as_str()).is_none_or(|t| t == "track"))
        .filter_map(|i| Some((i.get("identifier")?.as_str()?.to_string(), i.get("removed").and_then(|r| r.as_bool()).unwrap_or(false))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_names_each_like() {
        let text = r#"{"items":[{"type":"track","unheard":false,"addedAt":1795714821,"removed":false,"identifier":"2Wfa"},{"type":"track","addedAt":0,"removed":true,"identifier":"x9"},{"type":"episode","identifier":"e"}]}"#;
        assert_eq!(pushed_changes(text), vec![("2Wfa".to_string(), false), ("x9".to_string(), true)]);
        assert!(pushed_changes("nope").is_empty());
    }
}
