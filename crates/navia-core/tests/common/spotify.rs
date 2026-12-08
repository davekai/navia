
use std::sync::Arc;

use navia_core::audio::airplay::SecretStore;
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use navia_core::playlist_import::spotify_library::SpotifyLibrary;
use navia_core::spotify_connect::SpotifyAccount;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{FakeServer, FakeSong, State, song};

pub struct Kept(pub Option<String>);

impl SecretStore for Kept {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Ok(self.0.clone())
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

pub fn entry(id: &str, title: &str, artist: &str) -> Value {
    json!({"id": id, "title": title, "artist": artist, "artistId": format!("ar-{artist}"), "artists": [{"id": format!("ar-{artist}"), "name": artist}], "album": format!("{title} LP"), "albumId": format!("al-{id}"), "duration": 200, "genre": "Rock", "year": 2000})
}

pub fn track(id: &str, title: &str, artist: &str) -> Value {
    json!({"__typename": "Track", "uri": format!("spotify:track:{id}"), "name": title, "artists": {"items": [{"profile": {"name": artist}}]},
           "albumOfTrack": {"name": format!("{title} LP"), "uri": "spotify:album:al"}, "trackDuration": {"totalMilliseconds": 200_000}})
}

pub struct Setup {
    pub server: FakeServer,
    pub spotify: MockServer,
    pub library: Library,
    pub reader: Arc<SpotifyLibrary>,
    _dir: tempfile::TempDir,
}

pub async fn setup(signed_in: bool) -> Setup {
    let with_extra = |mut s: FakeSong| {
        s.extra = json!({"duration": 200, "genre": "Rock", "year": 2000});
        s
    };
    let mut songs: Vec<FakeSong> = vec![with_extra(song("thin", "Thin Seed", "Anchor Band", "Thin Seed LP", "1")), with_extra(song("full", "Full Seed", "Other Band", "Full Seed LP", "1"))];
    songs.push(with_extra(song("r1", "Real One", "Real A", "Real One LP", "1")));
    songs.push(with_extra(song("r2", "Real Two", "Real B", "Real Two LP", "1")));
    songs.extend((0..20).map(|i| with_extra(song(&format!("o{i}"), &format!("Other {i}"), &format!("Act {i}"), &format!("Other {i} LP"), "1"))));
    let state = State { folders: vec![("1".into(), "Music".into())], open_subsonic: true, last_scan: Some("2026-01-01T00:00:00Z".into()), songs, ..Default::default() };
    let server = FakeServer::start(state).await;
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    Syncer::new(server.client(), library.clone(), SyncOptions::default()).full_sync(&|_| {}).await.unwrap();
    {
        let mut st = server.state.lock().unwrap();
        let thin = json!({"similarSongs2": {"song": [entry("r1", "Real One", "Real A")]}});
        st.turns.insert("getSimilarSongs2:thin".into(), vec![thin.clone(), thin]);
        let full = json!({"similarSongs2": {"song": (0..20).map(|i| entry(&format!("o{i}"), &format!("Other {i}"), &format!("Act {i}"))).collect::<Vec<_>>()}});
        st.turns.insert("getSimilarSongs2:full".into(), vec![full.clone(), full]);
    }
    let spotify = MockServer::start().await;
    Mock::given(method("POST")).and(path("/api/token")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_token": "a", "expires_in": 3600}))).mount(&spotify).await;
    let account = Arc::new(SpotifyAccount::new(&spotify.uri(), Some(Arc::new(Kept(signed_in.then(|| "r".to_string())))), "a"));
    let reader = Arc::new(SpotifyLibrary::new(account, &spotify.uri(), &spotify.uri(), Some(library.clone())).with_spclient(&spotify.uri()));
    Setup { server, spotify, library, reader, _dir: dir }
}

pub async fn radio_answers(s: &MockServer, search_status: u16) {
    let hit = |id: &str, title: &str, artist: &str| json!({"data": {"searchV2": {"tracksV2": {"items": [{"item": {"data": track(id, title, artist)}}]}}}});
    let names_full = |r: &wiremock::Request| r.url.query().is_some_and(|q| q.to_lowercase().contains("full"));
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "searchTracks")).and(names_full)
        .respond_with(ResponseTemplate::new(search_status).set_body_json(hit("sp-full", "Full Seed", "Other Band")))
        .with_priority(1)
        .mount(s).await;
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "searchTracks")).respond_with(ResponseTemplate::new(search_status).set_body_json(hit("sp-thin", "Thin Seed", "Anchor Band"))).mount(s).await;
    for seed in ["sp-thin", "sp-full"] {
        Mock::given(method("GET")).and(path(format!("/inspiredby-mix/v2/seed_to_playlist/spotify:track:{seed}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"total": 1, "mediaItems": [{"uri": "spotify:playlist:radio"}]})))
            .mount(s).await;
    }
    let items = json!([
        {"uid": "u0", "itemV2": {"data": track("sp-thin", "Thin Seed", "Anchor Band")}},
        {"uid": "u1", "itemV2": {"data": track("sp-r2", "Real Two", "Real B")}},
        {"uid": "u2", "itemV2": {"data": track("sp-x", "Not Here", "Stranger")}}
    ]);
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "fetchPlaylist"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"playlistV2": {"__typename": "Playlist", "name": "Thin Seed Radio", "content": {"totalCount": 3, "items": items}}}})))
        .mount(s).await;
}

pub fn radios_asked(s: &MockServer) -> impl std::future::Future<Output = usize> + '_ {
    async move { s.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.path().contains("seed_to_playlist")).count() }
}

pub fn ids(songs: &[navia_core::client::Song]) -> Vec<&str> {
    songs.iter().map(|s| s.id.as_str()).collect()
}

