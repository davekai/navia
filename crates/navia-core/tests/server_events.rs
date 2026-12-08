//! the server's live events against the local fake: a burst becomes one refresh of the song it names,
//! a dropped stream is opened again and caught up, and Navia's own changes carry the id the stream does.

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{FakeServer, State, song};
use navia_core::library::StarTable;
use navia_core::library::sync::{BackgroundRefresh, Changes, RefreshHooks, SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, Request, ResponseTemplate};

const BURST: &str = "id: 0\nevent: serverStart\ndata: {\"startTime\":\"2026-12-01T00:00:00Z\",\"version\":\"0.65.0\"}\n\n\
: a comment line\n\
id: 7\nevent: refreshResource\ndata: {\"song\":[\"s2\"]}\n\n\
id: 8\r\nevent: refreshResource\r\ndata: {\"song\":[\"s2\"]}\r\n\r\n\
id: 9\nevent: nowPlayingCount\ndata: {\"count\":1}\n\n\
id: 10\nevent: keepAlive\ndata: {\"ts\":1}\n\n";
const RECONNECT: &str = "id: 0\nevent: serverStart\ndata: {\"startTime\":\"2026-12-01T00:00:00Z\",\"version\":\"0.65.0\"}\n\n";

async fn wait_for(what: &str, limit: Duration, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < limit, "{what} took longer than {limit:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn live_events_bring_in_outside_changes() {
    let mut state = State {
        songs: vec![song("s1", "One", "A", "A", "1"), song("s2", "Two", "A", "A", "1")],
        folders: vec![("1".into(), "Main".into())],
        last_scan: Some("2026-01-01T00:00:00Z".into()),
        open_subsonic: true,
        starred_songs: Some(Vec::new()),
        ..Default::default()
    };
    state.canned.insert("getPlaylists".into(), json!({"playlists": {"playlist": []}}));
    state.canned.insert("getAlbumList2".into(), json!({"albumList2": {"album": []}}));
    state.canned.insert("getSong:s2".into(), json!({"song": {"id": "s2", "title": "Two", "starred": "2026-03-01T00:00:00Z"}}));
    let server = FakeServer::start(state).await;
    Mock::given(method("POST")).and(path("/auth/login")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"token": "jwt"}))).mount(&server.server).await;
    // per connection: its client id, and how many getSong and getStarred2 had been answered when it opened.
    let opened: Arc<Mutex<Vec<(String, usize, usize)>>> = Arc::default();
    let (seen, fake) = (opened.clone(), server.state.clone());
    Mock::given(method("GET")).and(path("/api/events")).respond_with(move |r: &Request| {
        if r.headers.get("x-nd-authorization").and_then(|v| v.to_str().ok()) != Some("Bearer jwt") {
            return ResponseTemplate::new(401);
        }
        let id = r.headers.get("x-nd-client-unique-id").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let count = |endpoint: &str| fake.lock().unwrap().calls.iter().filter(|c| *c == endpoint).count();
        let (songs, starred) = (count("getSong"), count("getStarred2"));
        let mut seen = seen.lock().unwrap();
        seen.push((id, songs, starred));
        let body = if seen.len() == 1 { BURST } else { RECONNECT };
        ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
    }).mount(&server.server).await;

    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&LibraryConfig { path: dir.path().join("library.sqlite") }).unwrap();
    let syncer = Syncer::new(server.client(), library.clone(), SyncOptions { page_delay: Duration::ZERO, ..Default::default() });
    syncer.full_sync(&|_| {}).await.unwrap();
    let reads = || server.calls("getStarred2");
    let before = reads();

    // starred elsewhere: only the events tell.
    server.state.lock().unwrap().starred_songs = Some(vec!["s2".into()]);
    let changes: Arc<Mutex<Vec<Changes>>> = Arc::default();
    let told = changes.clone();
    let hooks = RefreshHooks { on_change: Some(Arc::new(move |c| told.lock().unwrap().push(c))), live: true };
    let refresh = BackgroundRefresh::spawn_hooked(syncer, Duration::from_secs(3600), None, hooks);

    wait_for("the outside star", Duration::from_secs(3), || library.starred_ids(StarTable::Song).unwrap() == ["s2"]).await;
    wait_for("the reconnect", Duration::from_secs(10), || opened.lock().unwrap().len() >= 2).await;
    // back after a drop, the stream's serverStart catches up on what may have been missed.
    wait_for("the catch-up", Duration::from_secs(3), || reads() == before + 1).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    refresh.stop().await;

    let opened = opened.lock().unwrap().clone();
    assert_eq!((opened[1].1, opened[1].2), (1, before), "the burst was brought in with one getSong");
    let changes = changes.lock().unwrap().clone();
    assert_eq!(changes.len(), 1, "only the star changed anything: {changes:?}");
    assert!(changes[0].stars && !changes[0].library);

    // navia's own star names the stream's id, so the server doesn't echo it back.
    server.client().star_songs(&["s1".into()], true).await.unwrap();
    let star = server.server.received_requests().await.unwrap().into_iter().rfind(|r| r.url.path().ends_with("/star")).unwrap();
    let id = star.headers.get("x-nd-client-unique-id").and_then(|v| v.to_str().ok()).unwrap_or_default();
    assert!(!id.is_empty() && opened.iter().all(|(stream_id, ..)| stream_id == id));
}
