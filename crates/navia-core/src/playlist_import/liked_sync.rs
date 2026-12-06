//! Liked Songs on Spotify merged with the favorites on the server. one way, new likes become
//! favorites (a song unstarred here isn't starred again), two-way, likes and un-likes go both
//! ways. likes the library lacks are skipped. both sides are compared with what they agreed on at
//! the last merge, kept in `liked_sync_base`.

use std::collections::HashSet;

use rusqlite::params;

use super::spotify_library::{LibraryError, SpotifyLibrary};
use super::spotify_sync::find_on_spotify;
use super::progress::{self, Running};
use super::{Confidence, Service, SourceTrack, auto_sync, match_playlist, matcher};
use crate::deezer::{Deezer, UserAction};
use crate::library::sync::Syncer;
use crate::library::{Library, StarTable};

const MODE_KEY: &str = "spotify_liked_mode";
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

pub fn mode(db: &Library) -> LikedMode {
    match db.meta(MODE_KEY).ok().flatten().as_deref() {
        Some("sync") => LikedMode::Sync,
        Some("two_way") => LikedMode::TwoWay,
        _ => LikedMode::Off,
    }
}

/// a new mode starts from nothing agreed, except one way after two-way, which keeps the likes it
/// already handled.
pub fn set_mode(db: &Library, next: LikedMode) -> crate::Result<()> {
    let keep = mode(db) == LikedMode::TwoWay && next == LikedMode::Sync;
    db.set_meta(MODE_KEY, match next {
        LikedMode::Off => None,
        LikedMode::Sync => Some("sync"),
        LikedMode::TwoWay => Some("two_way"),
    })?;
    if !keep {
        write_base(db, &[])?;
    }
    Ok(())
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
    let mut pairs: Vec<Pair> = if pass == Pass::Once { Vec::new() } else { base(db) };
    let known: HashSet<String> = pairs.iter().filter_map(|(r, _)| r.clone()).collect();
    if let Pass::Pushed(changes) = &pass
        && changes.iter().all(|(id, removed)| known.contains(id) != *removed)
    {
        // already agreed, often Navia's own like or un-like coming back.
        return Ok(report);
    }
    syncer.refresh_stars().await?;
    let starred: HashSet<String> = db.starred_ids(StarTable::Song)?.into_iter().collect();

    // Spotify's side: the likes new since the last merge, and the ones gone.
    let (mut fresh, gone): (Vec<SourceTrack>, HashSet<String>) = match &pass {
        Pass::Local => (Vec::new(), HashSet::new()),
        Pass::Full | Pass::Once => {
            let (all, _) = lib.liked_songs().await?;
            let now: HashSet<&str> = all.iter().map(|t| t.id.as_str()).collect();
            let gone = known.iter().filter(|r| !now.contains(r.as_str())).cloned().collect();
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
        unstar = gone_songs.into_iter().filter(|s| !still.contains(s) && starred.contains(*s)).map(str::to_string).collect();
    }
    pairs.retain(|(r, _)| !r.as_ref().is_some_and(|r| gone.contains(r)));
    syncer.set_songs_starred(&unstar, false).await?;
    report.unstarred = unstar.len();

    if two_way {
        let now_starred: HashSet<String> = starred.iter().cloned().chain(star.iter().cloned()).filter(|s| !unstar.contains(s)).collect();
        // favorites unstarred here leave Liked Songs.
        let unlike: Vec<String> = pairs.iter().filter(|(r, s)| r.is_some() && s.as_ref().is_some_and(|s| !now_starred.contains(s))).filter_map(|(r, _)| r.clone()).collect();
        lib.unlike(&unlike).await?;
        report.unliked = unlike.len();
        pairs.retain(|(r, s)| !(r.as_ref().is_some_and(|r| unlike.contains(r))) && s.as_ref().is_none_or(|s| r.is_some() || now_starred.contains(s)));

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
