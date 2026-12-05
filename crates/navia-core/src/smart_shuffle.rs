
use std::collections::HashSet;

use crate::autoplay::{Answers, Externals, song_version};
use crate::client::{Client, Song};
use crate::engine::AutoplayMode;
use crate::library::Library;
use crate::play_queue::SMART_BATCH;

pub const SEEDS: usize = 5;

pub const RECENT: usize = 120;

fn recent(db: &Library) -> Vec<String> {
    db.engine_shared().smart_recent.lock().map(|r| r.iter().cloned().collect()).unwrap_or_default()
}

fn remember(db: &Library, songs: &[Song]) {
    let Ok(mut r) = db.engine_shared().smart_recent.lock() else { return };
    for s in songs {
        r.retain(|id| *id != s.id);
        r.push_front(s.id.clone());
    }
    r.truncate(RECENT);
}

pub fn anchors(list: &[Song], round: usize) -> Vec<Song> {
    let all = crate::recommend::seeds(list);
    if all.is_empty() {
        return Vec::new();
    }
    let start = (round * SEEDS) % all.len();
    all.iter().cycle().skip(start).take(SEEDS.min(all.len())).cloned().collect()
}

pub async fn picks(client: &Client, db: &Library, list: &[Song], exclude: &[String], want: usize) -> Vec<Song> {
    if list.is_empty() || want == 0 {
        return Vec::new();
    }
    let anchors = anchors(list, exclude.len() / SMART_BATCH);
    let seeds: Vec<String> = anchors.iter().map(|s| s.id.clone()).collect();
    let answers = crate::autoplay::fetch_answers_with(client, db, Externals::shared(), &seeds, AutoplayMode::Navia).await;
    let mut left_out = exclude.to_vec();
    left_out.extend(recent(db));
    let got = pick_from(db, list, &anchors, answers, &left_out, want);
    remember(db, &got);
    got
}

pub fn pick_from(db: &Library, list: &[Song], anchors: &[Song], answers: Answers, exclude: &[String], want: usize) -> Vec<Song> {
    let ids: HashSet<&str> = list.iter().map(|s| s.id.as_str()).chain(exclude.iter().map(String::as_str)).collect();
    let mut versions: HashSet<String> = list.iter().map(song_version).collect();
    crate::engine::list_from(Some(db), anchors, answers, want * 3 + exclude.len())
        .into_iter()
        .filter(|s| !ids.contains(s.id.as_str()) && versions.insert(song_version(s)))
        .take(want)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ArtistRef;

    fn song(id: &str, title: &str, artist: &str) -> Song {
        Song { id: id.into(), title: title.into(), artist: Some(artist.into()), artists: vec![ArtistRef { id: format!("ar-{artist}"), name: artist.into() }], album_id: Some(format!("al-{id}")), duration: Some(200), ..Default::default() }
    }

    #[test]
    fn picks_leave_out_the_playlist_its_versions_what_was_offered_and_junk() {
        let dir = tempfile::tempdir().unwrap();
        let db = Library::open(&crate::library::LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        let list: Vec<Song> = (0..8).map(|i| song(&format!("p{i}"), &format!("Track {i}"), &format!("P{i}"))).collect();
        let anchors = anchors(&list, 0);
        assert_eq!(anchors.len(), SEEDS);
        let mut similar: Vec<Song> = (0..40).map(|i| song(&format!("s{i}"), &format!("Other {i}"), &format!("A{}", i % 10))).collect();
        let mut short = song("short", "Intro", "A1");
        short.duration = Some(25);
        let mut karaoke = song("k", "Hit (Karaoke Version)", "A2");
        karaoke.duration = Some(200);
        let live = song("p1-live", "Track 1 (Live)", "P1");
        similar.splice(0..0, [list[3].clone(), short, karaoke, live, song("s0-again", "Other 0", "A0")]);
        let answers = Answers { similar: vec![similar; anchors.len()], ..Default::default() };
        let got = pick_from(&db, &list, &anchors, answers, &["s1".to_string()], 10);
        let ids: Vec<&str> = got.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(got.len(), 10, "{ids:?}");
        for bad in ["p3", "short", "k", "p1-live", "s1"] {
            assert!(!ids.contains(&bad), "{bad} left out: {ids:?}");
        }
        assert!(!(ids.contains(&"s0") && ids.contains(&"s0-again")), "one version each: {ids:?}");
    }

    #[test]
    fn the_recent_list_keeps_the_latest_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = Library::open(&crate::library::LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        let songs: Vec<Song> = (0..RECENT + 5).map(|i| song(&format!("r{i}"), "T", "A")).collect();
        remember(&db, &songs);
        remember(&db, &songs[RECENT + 4..]);
        let r = recent(&db);
        assert_eq!(r.len(), RECENT);
        assert_eq!(r[0], format!("r{}", RECENT + 4), "the latest first, once");
        assert_eq!(r.iter().filter(|id| **id == r[0]).count(), 1);
        assert!(!r.contains(&"r0".to_string()), "the oldest dropped");
    }

    #[test]
    fn later_batches_ask_about_other_songs_of_the_playlist() {
        let list: Vec<Song> = (0..12).map(|i| song(&format!("p{i}"), &format!("T{i}"), &format!("P{i}"))).collect();
        let first: Vec<String> = anchors(&list, 0).into_iter().map(|s| s.id).collect();
        let second: Vec<String> = anchors(&list, 1).into_iter().map(|s| s.id).collect();
        assert!(first.iter().all(|id| !second.contains(id)), "{first:?} {second:?}");
        assert!(anchors(&[], 0).is_empty());
        assert_eq!(anchors(&list[..2], 3).len(), 2);
    }
}
