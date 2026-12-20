
use std::sync::Arc;

use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use navia_core::playlist_import::spotify_library::SpotifyLibrary;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{FakeServer, FakeSong, State, song};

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

/// a reader without an account against `spotify`, which serves the embed page its token comes from.
pub async fn anonymous_reader(spotify: &MockServer, library: &Library) -> Arc<SpotifyLibrary> {
    let until = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 + 3_600_000;
    let state = json!({"props": {"pageProps": {"state": {"settings": {"session": {"accessToken": "anon", "accessTokenExpirationTimestampMs": until}}}}}});
    let page = format!("<html><script id=\"__NEXT_DATA__\" type=\"application/json\">{state}</script></html>");
    Mock::given(method("GET")).and(wiremock::matchers::path_regex("^/embed/")).respond_with(ResponseTemplate::new(200).set_body_string(page)).mount(spotify).await;
    Arc::new(SpotifyLibrary::anonymous(&spotify.uri(), &spotify.uri(), Some(library.clone())).with_spclient(&spotify.uri()))
}

/// the library, the fakes and an anonymous Spotify reader, with recommendations from outside `on` or off.
pub async fn setup(on: bool) -> Setup {
    let with_extra = |mut s: FakeSong| {
        s.extra = json!({"duration": 200, "genre": "Rock", "year": 2000});
        s
    };
    let mut thin = with_extra(song("thin", "Thin Seed", "Anchor Band", "Thin Seed LP", "1"));
    thin.extra["isrc"] = json!(["JPTEST0000001"]);
    let mut songs: Vec<FakeSong> = vec![thin, with_extra(song("full", "Full Seed", "Other Band", "Full Seed LP", "1"))];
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
    navia_core::deezer::set_setting(&library, Some(on)).unwrap();
    let spotify = MockServer::start().await;
    let reader = anonymous_reader(&spotify, &library).await;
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

/// the extender gives these tracks for any seed.
pub async fn extender_answers(s: &MockServer, tracks: &[(&str, &str, &str)]) {
    let found: Vec<Value> = tracks.iter().map(|(id, title, artist)| json!({"id": id, "name": title, "artists": [{"name": artist}], "album": {"id": "al", "name": format!("{title} LP")}, "duration": 200_000})).collect();
    Mock::given(method("POST")).and(path("/playlistextender/extendp/")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"recommendedTracks": found}))).mount(s).await;
}

pub fn extends_asked(s: &MockServer) -> impl std::future::Future<Output = usize> + '_ {
    async move { s.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.path().contains("extendp")).count() }
}

pub fn radios_asked(s: &MockServer) -> impl std::future::Future<Output = usize> + '_ {
    async move { s.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.path().contains("seed_to_playlist")).count() }
}

pub fn ids(songs: &[navia_core::client::Song]) -> Vec<&str> {
    songs.iter().map(|s| s.id.as_str()).collect()
}


struct OneSecret;
impl navia_core::audio::airplay::SecretStore for OneSecret {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Ok(Some("refresh".into()))
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// a reader on a connected account, whose sign-in renews with `status`.
pub async fn account_reader(spotify: &MockServer, library: &Library, status: u16) -> Arc<SpotifyLibrary> {
    Mock::given(method("POST")).and(path("/api/token")).respond_with(ResponseTemplate::new(status).set_body_json(json!({"access_token": "account", "expires_in": 3600}))).mount(spotify).await;
    let account = Arc::new(navia_core::spotify_connect::SpotifyAccount::new(&spotify.uri(), Some(Arc::new(OneSecret)), "a"));
    Arc::new(SpotifyLibrary::new(account, &spotify.uri(), &spotify.uri(), Some(library.clone())).with_spclient(&spotify.uri()))
}

/// the account's Autoplay: the next `page` of `catalog` (id, title, artist) that the ask doesn't leave out.
pub async fn autoplay_answers(s: &MockServer, catalog: &[(&str, &str, &str)], page: usize) {
    let catalog: Vec<(String, Value)> = catalog.iter().map(|(id, title, artist)| (format!("spotify:track:{id}"), track(id, title, artist))).collect();
    let uris: Vec<String> = catalog.iter().map(|(uri, _)| uri.clone()).collect();
    Mock::given(method("GET")).and(wiremock::matchers::path_regex("^/radio-apollo/v3/tracks/"))
        .respond_with(move |r: &wiremock::Request| {
            let left_out = left_out(r);
            let next: Vec<Value> = uris.iter().filter(|u| !left_out.contains(&u["spotify:track:".len()..].to_string())).take(page).map(|u| json!({"uri": u})).collect();
            ResponseTemplate::new(200).set_body_json(json!({"tracks": next}))
        })
        .mount(s).await;
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "decorateContextTracks"))
        .respond_with(move |r: &wiremock::Request| {
            let asked: Value = r.url.query_pairs().find(|(k, _)| k == "variables").and_then(|(_, v)| serde_json::from_str(&v).ok()).unwrap_or_default();
            let named: Vec<&Value> = asked["uris"].as_array().into_iter().flatten().filter_map(|u| catalog.iter().find(|(uri, _)| u.as_str() == Some(uri.as_str())).map(|(_, t)| t)).collect();
            ResponseTemplate::new(200).set_body_json(json!({"data": {"tracks": named}}))
        })
        .mount(s).await;
}

fn left_out(r: &wiremock::Request) -> Vec<String> {
    r.url.query_pairs().find(|(k, _)| k == "prev_tracks").map(|(_, v)| v.split(',').map(str::to_string).collect()).unwrap_or_default()
}

/// what each ask for the account's Autoplay left out.
pub async fn autoplays_asked(s: &MockServer) -> Vec<Vec<String>> {
    s.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.path().contains("/radio-apollo/")).map(left_out).collect()
}
