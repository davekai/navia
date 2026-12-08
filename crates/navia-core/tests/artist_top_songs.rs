//! an artist's top songs: the best source the settings allow, matched to the library.

mod common;

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use common::spotify::Kept;
use common::{FakeServer, FakeSong, State, song};
use navia_core::autoplay::Externals;
use navia_core::deezer::{self, Deezer};
use navia_core::engine::spotify_src;
use navia_core::library::essentials::top_songs_with;
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use navia_core::listenbrainz::ListenBrainz;
use navia_core::playlist_import::spotify_library::SpotifyLibrary;
use navia_core::spotify_connect::SpotifyAccount;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const DAY: i64 = 20_400;

static NO_LISTENBRAINZ: LazyLock<ListenBrainz> = LazyLock::new(|| ListenBrainz::new("http://127.0.0.1:9"));

fn band_song(id: &str, title: &str, album: &str) -> FakeSong {
    let mut s = song(id, title, "Band", album, "1");
    s.extra = json!({"duration": 200});
    s
}

async fn library_of(songs: Vec<FakeSong>) -> (tempfile::TempDir, FakeServer, Library) {
    let state = State { folders: vec![("1".into(), "Music".into())], open_subsonic: true, last_scan: Some("2026-01-01T00:00:00Z".into()), songs, ..Default::default() };
    let server = FakeServer::start(state).await;
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    Syncer::new(server.client(), library.clone(), SyncOptions::default()).full_sync(&|_| {}).await.unwrap();
    (dir, server, library)
}

async fn server_top(server: &FakeServer, ids: &[&str]) {
    let body: Vec<Value> = {
        let state = server.state.lock().unwrap();
        ids.iter().map(|id| state.songs.iter().find(|s| s.id == *id).unwrap()).map(|s| json!({"id": s.id, "title": s.title, "album": s.album, "artist": s.artist, "artistId": s.artist_id, "duration": 200})).collect()
    };
    Mock::given(path_regex("getTopSongs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": {"status": "ok", "version": "1.16.1", "topSongs": {"song": body}}})))
        .with_priority(1)
        .mount(&server.server)
        .await;
}

async fn requests(mock: &MockServer, part: &str) -> usize {
    mock.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.path().contains(part) || r.url.query().is_some_and(|q| q.contains(part))).count()
}

#[tokio::test]
async fn spotify_first_then_topped_up_from_deezer_and_the_server_and_a_changed_setting_asks_again() {
    let (_dir, server, library) = library_of(vec![band_song("alpha", "Alpha", "Band LP"), band_song("beta", "Beta", "Band LP"), band_song("gamma", "Gamma", "Band LP"), band_song("delta", "Delta", "Band LP")]).await;
    server_top(&server, &["alpha", "beta"]).await;

    let spotify = MockServer::start().await;
    Mock::given(method("POST")).and(path("/api/token")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_token": "a", "expires_in": 3600}))).mount(&spotify).await;
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "searchDesktop"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"searchV2": {"artists": {"items": [{"data": {"uri": "spotify:artist:band", "profile": {"name": "Band"}}}]}}}})))
        .mount(&spotify).await;
    let top_track = |id: &str, title: &str| json!({"track": {"uri": format!("spotify:track:{id}"), "name": title, "artists": {"items": [{"profile": {"name": "Band"}}]}, "albumOfTrack": {"uri": "spotify:album:lp"}, "duration": {"totalMilliseconds": 200_000}}});
    // one library song, too few for a list.
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "queryArtistOverview"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"artistUnion": {"discography": {"topTracks": {"items": [top_track("s1", "Alpha"), top_track("s2", "Not Here")]}}}}})))
        .mount(&spotify).await;
    let account = Arc::new(SpotifyAccount::new(&spotify.uri(), Some(Arc::new(Kept(Some("r".into())))), "a"));
    let reader = Arc::new(SpotifyLibrary::new(account, &spotify.uri(), &spotify.uri(), Some(library.clone())));

    let dz = MockServer::start().await;
    let track = |id: u64, title: &str| json!({"id": id, "title": title, "duration": 200, "artist": {"id": 1, "name": "Band"}, "album": {"title": "Band LP"}});
    Mock::given(method("GET")).and(path("/search/artist")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": 1, "name": "Band", "nb_fan": 10}]}))).mount(&dz).await;
    Mock::given(method("GET")).and(path("/artist/1/top")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [track(3, "Gamma"), track(4, "Delta"), track(2, "Beta")]}))).mount(&dz).await;
    let deezer = Deezer::new(dz.uri()).with_timing(Duration::from_millis(1), Duration::from_secs(5));
    deezer::set_setting(&library, Some(true)).unwrap();
    let ext = Externals { deezer: &deezer, listenbrainz: &NO_LISTENBRAINZ, spotify: Some(reader) };
    let client = server.read_only_client();
    let top = || top_songs_with(&client, &library, &ext, "ar-Band", "Band", false, DAY);

    assert_eq!(top().await.unwrap(), ["alpha", "gamma", "delta", "beta"], "Spotify's first, topped up from Deezer, then the server");
    let asked_all = || async { (requests(&spotify, "queryArtistOverview").await, requests(&dz, "/top").await, requests(&server.server, "getTopSongs").await) };
    assert_eq!(asked_all().await, (1, 1, 1));
    top().await.unwrap();
    assert_eq!(asked_all().await, (1, 1, 1), "kept for the day");

    spotify_src::set_setting(&library, Some(false)).unwrap();
    assert_eq!(top().await.unwrap(), ["gamma", "delta", "beta", "alpha"], "asked again without Spotify");
    deezer::set_setting(&library, Some(false)).unwrap();
    assert_eq!(top().await.unwrap(), ["alpha", "beta"], "the server alone");
    assert_eq!(asked_all().await, (1, 1, 3));
}

#[tokio::test]
async fn the_regular_version_wins_over_demos_and_takes() {
    let (_dir, server, library) = library_of(vec![
        band_song("chain", "The Chain", "Rumours"),
        band_song("chain-demo", "The Chain (Demo)", "Rumours (Super Deluxe)"),
        band_song("dreams", "Dreams", "Rumours"),
        band_song("dreams-take", "Dreams (Take 2)", "Rumours (Super Deluxe)"),
        band_song("gyow", "Go Your Own Way", "Rumours"),
        band_song("gyow-early", "Go Your Own Way (Early Take)", "Rumours (Super Deluxe)"),
        band_song("springs-demo", "Silver Springs (Demo)", "Rumours (Super Deluxe)"),
    ])
    .await;
    server_top(&server, &["chain-demo", "dreams-take", "gyow-early", "springs-demo", "dreams"]).await;
    let deezer = Deezer::new("http://127.0.0.1:9");
    let ext = Externals { deezer: &deezer, listenbrainz: &NO_LISTENBRAINZ, spotify: None };
    let ids = top_songs_with(&server.read_only_client(), &library, &ext, "ar-Band", "Band", false, DAY).await.unwrap();
    assert_eq!(ids, ["chain", "dreams", "gyow", "springs-demo"], "a demo without a regular version stays");
}
