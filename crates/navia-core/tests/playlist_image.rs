//! Playlist images against a fake server shaped like Navidrome 0.64.2's native API.

mod common;

use common::{FakeServer, State};
use navia_core::client::native::PlaylistImageError;
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use serde_json::json;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, ResponseTemplate};

const AUTH: &str = "x-nd-authorization";
const PLAYLIST_PATH: &str = "/api/playlist/pl1/image";

fn state() -> State {
    State { folders: vec![("1".into(), "Music".into())], open_subsonic: true, ..Default::default() }
}

fn open_library() -> (tempfile::TempDir, Library) {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    (dir, library)
}

fn list_with_cover(server: &FakeServer, cover: &str) {
    server.state.lock().unwrap().canned.insert("getPlaylists".to_string(), json!({"playlists": {"playlist": [{"id": "pl1", "name": "Mine", "owner": "tester", "songCount": 1, "duration": 10, "coverArt": cover}]}}));
}

async fn login_ok(server: &FakeServer) {
    Mock::given(method("POST")).and(path("/auth/login")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"token": "jwt"}))).mount(&server.server).await;
}

fn temp_image() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cover.png");
    std::fs::write(&file, b"PNGfake").unwrap();
    (dir, file)
}

#[tokio::test]
async fn upload_sends_the_image_and_picks_up_the_new_cover() {
    let server = FakeServer::start(state()).await;
    login_ok(&server).await;
    Mock::given(method("POST"))
        .and(path(PLAYLIST_PATH))
        .and(header(AUTH, "Bearer jwt"))
        .and(body_string_contains("name=\"image\""))
        .and(body_string_contains("fake"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"ok\"}"))
        .expect(1)
        .mount(&server.server)
        .await;
    list_with_cover(&server, "pl-pl1_0000000000000002");
    let (_db, library) = open_library();
    let syncer = Syncer::new(server.client(), library.clone(), SyncOptions::default());
    let (_dir, file) = temp_image();
    let cover = syncer.set_playlist_image("pl1", &file).await.unwrap();
    assert_eq!(cover.as_deref(), Some("pl-pl1_0000000000000002"));
    assert_eq!(library.playlist_header("pl1").unwrap().unwrap().cover_art.as_deref(), Some("pl-pl1_0000000000000002"));
}

#[tokio::test]
async fn remove_calls_delete() {
    let server = FakeServer::start(state()).await;
    login_ok(&server).await;
    Mock::given(method("DELETE")).and(path(PLAYLIST_PATH)).and(header(AUTH, "Bearer jwt")).respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"ok\"}")).expect(1).mount(&server.server).await;
    list_with_cover(&server, "pl-pl1_0000000000000003");
    let (_db, library) = open_library();
    let syncer = Syncer::new(server.client(), library, SyncOptions::default());
    assert_eq!(syncer.remove_playlist_image("pl1").await.unwrap().as_deref(), Some("pl-pl1_0000000000000003"));
}

#[tokio::test]
async fn read_only_client_never_reaches_the_network() {
    let server = FakeServer::start(state()).await;
    Mock::given(method("POST")).and(path("/auth/login")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"token": "jwt"}))).expect(0).mount(&server.server).await;
    Mock::given(path(PLAYLIST_PATH)).respond_with(ResponseTemplate::new(200)).expect(0).mount(&server.server).await;
    let (_db, library) = open_library();
    let syncer = Syncer::new(server.read_only_client(), library, SyncOptions::default());
    let (_dir, file) = temp_image();
    assert_eq!(syncer.set_playlist_image("pl1", &file).await.unwrap_err(), PlaylistImageError::WritesDisabled);
    assert_eq!(syncer.remove_playlist_image("pl1").await.unwrap_err(), PlaylistImageError::WritesDisabled);
}

#[tokio::test]
async fn refusals_become_clear_errors() {
    let server = FakeServer::start(state()).await;
    login_ok(&server).await;
    Mock::given(method("POST")).and(path(PLAYLIST_PATH)).respond_with(ResponseTemplate::new(403).set_body_string("artwork upload is disabled\n")).mount(&server.server).await;
    let (_db, library) = open_library();
    let syncer = Syncer::new(server.client(), library, SyncOptions::default());
    let (_dir, file) = temp_image();
    assert_eq!(syncer.set_playlist_image("pl1", &file).await.unwrap_err(), PlaylistImageError::UploadsDisabled);
    assert!(matches!(syncer.set_playlist_image("pl1", std::path::Path::new("/nonexistent/x.png")).await.unwrap_err(), PlaylistImageError::File(_)));
}

#[tokio::test]
async fn support_is_read_from_the_public_page_with_no_login() {
    let server = FakeServer::start(state()).await;
    let config = serde_json::to_string(&json!({"version": "0.64.2 (abc)", "enableArtworkUpload": true})).unwrap();
    let page = format!("<html><script>window.__APP_CONFIG__ = {};</script></html>", serde_json::Value::String(config));
    Mock::given(method("GET")).and(path("/app/")).respond_with(ResponseTemplate::new(200).set_body_string(page)).mount(&server.server).await;
    Mock::given(method("POST")).and(path("/auth/login")).respond_with(ResponseTemplate::new(200)).expect(0).mount(&server.server).await;
    let support = server.read_only_client().playlist_image_support().await.unwrap();
    assert!(support.supported);
    assert_eq!(support.uploads_enabled, Some(true));
}

#[tokio::test]
async fn servers_older_than_the_route_are_not_offered_it() {
    let server = FakeServer::start(state()).await;
    let config = serde_json::to_string(&json!({"version": "0.60.3 (abc)"})).unwrap();
    let page = format!("<script>window.__APP_CONFIG__ = {};</script>", serde_json::Value::String(config));
    Mock::given(method("GET")).and(path("/app/")).respond_with(ResponseTemplate::new(200).set_body_string(page)).mount(&server.server).await;
    let support = server.read_only_client().playlist_image_support().await.unwrap();
    assert!(!support.supported);
}

fn list_playlist(st: &mut State, name: &str, cover: &str, changed: &str) {
    let entry = json!({"id": "pl1", "name": name, "owner": "tester", "readonly": false, "songCount": 0, "duration": 0, "coverArt": cover, "changed": changed});
    st.canned.insert("getPlaylists".to_string(), json!({"playlists": {"playlist": [entry.clone()]}}));
    st.canned.insert("getPlaylist:pl1".to_string(), json!({"playlist": entry}));
}

/// "Road Trip" with `image` as its picture is renamed "Night Drive" on the server between two playlist syncs. returns
/// the images the second sync uploaded.
async fn rename_elsewhere(image: Vec<u8>) -> Vec<Vec<u8>> {
    let server = FakeServer::start(state()).await;
    login_ok(&server).await;
    let uploads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (seen, shared) = (uploads.clone(), server.state.clone());
    Mock::given(method("POST"))
        .and(path(PLAYLIST_PATH))
        .respond_with(move |request: &wiremock::Request| {
            seen.lock().unwrap().push(request.body.clone());
            list_playlist(&mut shared.lock().unwrap(), "Night Drive", "pl-pl1_0000000000000002", "2026-01-02T00:00:00Z");
            ResponseTemplate::new(200).set_body_string("{\"status\":\"ok\"}")
        })
        .mount(&server.server)
        .await;
    {
        let mut st = server.state.lock().unwrap();
        st.cover_png = Some(image);
        list_playlist(&mut st, "Road Trip", "pl-pl1_0000000000000001", "2026-01-01T00:00:00Z");
    }
    let (_db, library) = open_library();
    let syncer = Syncer::new(server.client(), library, SyncOptions::default()).with_cover_writer(server.client());
    syncer.sync_playlists().await.unwrap();
    list_playlist(&mut server.state.lock().unwrap(), "Night Drive", "pl-pl1_0000000000000001", "2026-01-02T00:00:00Z");
    syncer.sync_playlists().await.unwrap();
    uploads.lock().unwrap().clone()
}

#[tokio::test]
async fn a_rename_elsewhere_redraws_a_drawn_cover_with_the_new_name() {
    let drawn = navia_core::covers::render_cover_png("ink", "Road Trip", navia_core::covers::COVER_EXPORT_PX).unwrap();
    let uploads = rename_elsewhere(drawn).await;
    assert_eq!(uploads.len(), 1);
    let mark = b"ink\nNight Drive";
    assert!(uploads[0].windows(mark.len()).any(|w| w == mark), "drawn in the same style with the new name");
}

#[tokio::test]
async fn a_rename_elsewhere_leaves_a_photo_alone() {
    let side = navia_core::covers::COVER_EXPORT_PX;
    let photo = image::RgbImage::from_fn(side, side, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
    let mut png = Vec::new();
    photo.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    assert!(rename_elsewhere(png).await.is_empty());
}
