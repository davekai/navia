//! the Navia Autoplay mode's neighbor artists from Spotify, with Deezer's popular order, against fakes of
//! Navidrome, Spotify and Deezer.

mod common;

use std::time::Duration;

use common::spotify::anonymous_reader;
use common::{FakeServer, FakeSong, State, song};
use navia_core::autoplay::{Answers, Autoplay, Externals, fetch_answers_with};
use navia_core::deezer::{self, Deezer};
use navia_core::engine::AutoplayMode;
use navia_core::library::essentials::top_songs_with;
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use navia_core::playlist_import::spotify_library::SpotifyLibrary;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn with(mut s: FakeSong, extra: Value) -> FakeSong {
    s.extra = extra;
    s
}

fn track(id: u64, title: &str, artist: &str, secs: u64) -> Value {
    json!({"id": id, "title": title, "duration": secs, "artist": {"id": 1, "name": artist}, "album": {"title": "Any"}})
}

struct Setup {
    server: FakeServer,
    deezer: MockServer,
    spotify: MockServer,
    reader: std::sync::Arc<SpotifyLibrary>,
    library: Library,
    _dir: tempfile::TempDir,
}

fn asks_about(artist: &'static str) -> impl Fn(&Request) -> bool {
    move |r: &Request| r.url.query_pairs().any(|(k, v)| k == "variables" && v.contains(&format!("spotify:artist:{artist}")))
}

/// an artist page: no popular tracks, and these similar artists (Spotify id, name).
fn page(similar: &[(&str, &str)]) -> Value {
    let items: Vec<Value> = similar.iter().map(|(id, name)| json!({"id": id, "uri": format!("spotify:artist:{id}"), "profile": {"name": name}})).collect();
    json!({"data": {"artistUnion": {"discography": {"topTracks": {"items": []}}, "relatedContent": {"relatedArtists": {"totalCount": items.len(), "items": items}}}}})
}

async fn setup(opted_in: bool) -> Setup {
    let songs = vec![
        with(song("seed", "Seed Song", "Seed Band", "First", "1"), json!({"duration": 200, "genre": "Rock", "year": 1990})),
        with(song("srv", "Server Pick", "Far Away", "Second", "1"), json!({"duration": 200, "genre": "Rock", "year": 1991})),
        with(song("near", "Near Pick", "Other Act", "Third", "1"), json!({"duration": 230, "genre": "Rock", "year": 1990})),
        with(song("next", "Next Pick", "Third Act", "Fourth", "1"), json!({"duration": 220, "genre": "Rock", "year": 1990})),
    ];
    let state = State { folders: vec![("1".into(), "Music".into())], open_subsonic: true, last_scan: Some("2026-01-01T00:00:00Z".into()), songs, ..Default::default() };
    let server = FakeServer::start(state).await;
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    Syncer::new(server.client(), library.clone(), SyncOptions::default()).full_sync(&|_| {}).await.unwrap();
    deezer::set_setting(&library, Some(opted_in)).unwrap();
    server.state.lock().unwrap().canned.insert("getSimilarSongs2".to_string(), json!({"similarSongs2": {"song": [{"id": "srv", "title": "Server Pick", "artist": "Far Away", "duration": 200, "genre": "Rock", "year": 1991}]}}));
    let spotify = MockServer::start().await;
    let found = |id: &str, name: &str| json!({"data": {"searchV2": {"artists": {"items": [{"data": {"uri": format!("spotify:artist:{id}"), "profile": {"name": name}}}]}}}});
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "searchDesktop")).respond_with(ResponseTemplate::new(200).set_body_json(found("seed", "Seed Band"))).mount(&spotify).await;
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "queryArtistOverview")).and(asks_about("seed"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(&[("other", "Other Act"), ("stranger", "Not In The Library")])))
        .mount(&spotify).await;
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "queryArtistOverview")).and(asks_about("other"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(&[("seed", "Seed Band"), ("third", "Third Act")])))
        .mount(&spotify).await;
    let reader = anonymous_reader(&spotify, &library).await;
    let deezer = MockServer::start().await;
    Mock::given(method("GET")).and(path("/search/artist")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": 1, "name": "Seed Band", "nb_fan": 10}]}))).mount(&deezer).await;
    Mock::given(method("GET")).and(path("/artist/1/top")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [track(9001, "Seed Song", "Seed Band", 200)]}))).mount(&deezer).await;
    Setup { server, deezer, spotify, reader, library, _dir: dir }
}

fn fast(deezer: &MockServer) -> Deezer {
    Deezer::new(deezer.uri()).with_timing(Duration::from_millis(1), Duration::from_secs(5))
}

async fn pages_read(s: &Setup, artist: &'static str) -> usize {
    let about = asks_about(artist);
    s.spotify.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.query().is_some_and(|q| q.contains("queryArtistOverview")) && about(r)).count()
}

async fn ask(s: &Setup, dz: &Deezer) -> Answers {
    let ext = Externals { deezer: dz, spotify: Some(s.reader.clone()) };
    fetch_answers_with(&s.server.read_only_client(), &s.library, ext, &["seed".to_string()], AutoplayMode::Navia).await
}

#[tokio::test]
async fn spotifys_similar_artists_fill_a_short_offer_and_the_server_is_not_asked() {
    let s = setup(true).await;
    let dz = fast(&s.deezer);
    let mut a = Autoplay::new();
    a.attach(s.library.clone());
    a.set_chosen(["seed"].into_iter());
    let wanted = a.next_ask(None, &[]).unwrap();
    let answers = ask(&s, &dz).await;
    let found = answers.neighbors.clone().expect("asked");
    assert_eq!(found.related["ar-Seed Band"], ["ar-Other Act"], "only library artists");
    assert_eq!(found.popular.get("seed"), Some(&0), "Deezer's popular order");
    assert!(answers.similar.iter().all(Vec::is_empty), "Spotify answered, so the server's similar songs aren't used");
    assert!(!s.server.state.lock().unwrap().calls.iter().any(|c| c == "getSimilarSongs2"));
    assert!(!s.deezer.received_requests().await.unwrap().iter().any(|r| r.url.path().ends_with("/related")), "never Deezer's related artists");
    a.finish_answers(wanted, answers);
    let offered: Vec<String> = a.songs(&[], 10).into_iter().map(|s| s.id).collect();
    assert_eq!(offered[0], "near", "the neighbor's song first, then the same genre and era: {offered:?}");
}

#[tokio::test]
async fn a_page_read_for_top_songs_answers_and_no_step_further_is_read() {
    let s = setup(true).await;
    let dz = fast(&s.deezer);
    let ext = Externals { deezer: &dz, spotify: Some(s.reader.clone()) };
    top_songs_with(&s.server.read_only_client(), &s.library, &ext, "ar-Seed Band", "Seed Band", false, 1).await.unwrap();
    assert_eq!(pages_read(&s, "seed").await, 1);
    let first = ask(&s, &dz).await.neighbors.unwrap();
    assert_eq!(first.related["ar-Seed Band"], ["ar-Other Act"]);
    assert_eq!(pages_read(&s, "seed").await, 1, "the top songs' read is kept");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(pages_read(&s, "other").await, 0, "a neighbor's own similar artists are never read");
}

#[tokio::test]
async fn the_server_answers_when_spotify_gives_nothing() {
    let s = setup(true).await;
    let dz = fast(&s.deezer);
    let ext = Externals { deezer: &dz, spotify: None };
    let answers = fetch_answers_with(&s.server.read_only_client(), &s.library, ext, &["seed".to_string()], AutoplayMode::Navia).await;
    assert!(answers.neighbors.as_ref().is_some_and(|n| n.related.is_empty()));
    assert_eq!(answers.similar[0].iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["srv"]);
}

#[tokio::test]
async fn nothing_outside_is_asked_with_the_switch_off_or_in_server_mode() {
    let s = setup(false).await;
    let dz = fast(&s.deezer);
    let answers = ask(&s, &dz).await;
    assert!(answers.neighbors.is_none());
    assert_eq!(answers.similar[0].len(), 1);
    deezer::set_setting(&s.library, Some(true)).unwrap();
    let ext = Externals { deezer: &dz, spotify: Some(s.reader.clone()) };
    let server_mode = fetch_answers_with(&s.server.read_only_client(), &s.library, ext, &["seed".to_string()], AutoplayMode::Server).await;
    assert!(server_mode.neighbors.is_none());
    assert!(s.deezer.received_requests().await.unwrap().is_empty());
    assert!(s.spotify.received_requests().await.unwrap_or_default().iter().all(|r| r.url.path().starts_with("/embed/")), "no Spotify question");
}
