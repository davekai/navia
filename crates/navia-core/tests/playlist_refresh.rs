
mod common;

use common::{FakeServer, State, song};
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use serde_json::{Value, json};

fn smart(songs: &[&str], count: usize) -> Value {
    json!({"playlist": {"id": "p1", "name": "Random", "owner": "tester", "songCount": count, "changed": "2026-01-01T00:00:00Z",
        "readonly": true, "validUntil": "2026-01-01T00:00:05Z",
        "entry": songs.iter().map(|s| json!({"id": s, "title": format!("Song {s}")})).collect::<Vec<_>>()}})
}

async fn setup(turns: Vec<Value>) -> (FakeServer, tempfile::TempDir, Library) {
    let state = State { folders: vec![("1".into(), "Music".into())], open_subsonic: true, songs: vec![song("a", "One", "Art", "Alb", "1")], ..Default::default() };
    let server = FakeServer::start(state).await;
    server.state.lock().unwrap().turns.insert("getPlaylist:p1".into(), turns);
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    (server, dir, library)
}

fn stored(library: &Library) -> Vec<String> {
    library.playlist("p1").unwrap().map(|p| p.entry.into_iter().map(|s| s.id).collect()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_smart_playlist_caught_mid_evaluation_is_asked_again() {
    let (server, _dir, library) = setup(vec![smart(&[], 3), smart(&["a", "b", "c"], 3)]).await;
    Syncer::new(server.client(), library.clone(), SyncOptions::default()).refresh_playlist("p1").await.unwrap();
    assert_eq!(server.calls("getPlaylist"), 2);
    assert_eq!(stored(&library), ["a", "b", "c"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_answer_with_no_count_is_taken_at_once() {
    let (server, _dir, library) = setup(vec![smart(&[], 0)]).await;
    Syncer::new(server.client(), library.clone(), SyncOptions::default()).refresh_playlist("p1").await.unwrap();
    assert_eq!(server.calls("getPlaylist"), 1);
    assert!(stored(&library).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_stays_empty_is_taken_after_the_pauses() {
    let (server, _dir, library) = setup(vec![smart(&[], 2)]).await;
    Syncer::new(server.client(), library.clone(), SyncOptions::default()).refresh_playlist("p1").await.unwrap();
    assert_eq!(server.calls("getPlaylist"), 4);
    assert!(stored(&library).is_empty());
}
