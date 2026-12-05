
mod common;

use std::sync::Arc;
use std::time::Duration;

use common::spotify::{Setup, ids, radio_answers, radios_asked, setup};
use navia_core::deezer::Deezer;
use navia_core::engine::{self, AutoplayMode, spotify_src};
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::playlist_import::spotify_library::SpotifyLibrary;
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn artist_radio_answers(s: &MockServer) {
    let artist = json!({"data": {"searchV2": {"artists": {"items": [{"data": {"uri": "spotify:artist:anchor", "profile": {"name": "Anchor Band"}}}]}}}});
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "searchDesktop")).respond_with(ResponseTemplate::new(200).set_body_json(artist)).mount(s).await;
    Mock::given(method("GET")).and(path("/inspiredby-mix/v2/seed_to_playlist/spotify:artist:anchor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"total": 1, "mediaItems": [{"uri": "spotify:playlist:radio"}]})))
        .mount(s).await;
}

async fn artist_radio(s: &Setup) -> navia_core::artist_radio::ArtistRadio {
    let dz = Deezer::new("http://127.0.0.1:9").with_timing(Duration::from_millis(1), Duration::from_millis(50));
    navia_core::artist_radio::artist_radio_with(&s.server.read_only_client(), &s.library, &dz, Some(s.reader.clone()), "ar-Anchor Band", "Anchor Band").await
}

#[tokio::test]
async fn artist_radio_asks_spotify_only_when_connected_and_on() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    artist_radio_answers(&s.spotify).await;
    spotify_src::set_setting(&s.library, Some(false)).unwrap();
    assert_eq!(artist_radio(&s).await.from_spotify, 0, "switch off");
    assert_eq!(radios_asked(&s.spotify).await, 0);
    spotify_src::set_setting(&s.library, Some(true)).unwrap();
    engine::set_mode(&s.library, AutoplayMode::Server).unwrap();
    let mut radio = artist_radio(&s).await;
    for _ in 0..20 {
        if radio.from_spotify > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        radio = artist_radio(&s).await;
    }
    assert!(ids(&radio.songs).contains(&"r2") && radio.from_spotify > 0, "{:?}", ids(&radio.songs));
    assert_eq!(radios_asked(&s.spotify).await, 1, "kept a day");
    let signed_out = setup(false).await;
    artist_radio_answers(&signed_out.spotify).await;
    assert_eq!(artist_radio(&signed_out).await.from_spotify, 0, "no account");
    assert!(signed_out.spotify.received_requests().await.unwrap_or_default().is_empty());
}

#[tokio::test]
async fn recommended_asks_spotify_for_its_seeds_only_when_connected_and_on() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    {
        let body = json!({"id": "pl", "name": "List", "owner": "tester", "readonly": false, "songCount": 1, "changed": "2026-01-01T00:00:00Z", "entry": [{"id": "thin", "title": "Thin Seed"}]});
        let mut header = body.clone();
        header.as_object_mut().unwrap().remove("entry");
        let mut st = s.server.state.lock().unwrap();
        st.canned.insert("getPlaylist:pl".into(), json!({"playlist": body}));
        st.canned.insert("getPlaylists".into(), json!({"playlists": {"playlist": [header]}}));
    }
    Syncer::new(s.server.read_only_client(), s.library.clone(), SyncOptions::default()).refresh_playlist("pl").await.unwrap();
    let batch = |reader: Option<Arc<SpotifyLibrary>>| {
        let (client, library) = (s.server.read_only_client(), s.library.clone());
        async move { navia_core::recommend::batch_for_playlist_with(&client, &library, reader, "pl", &std::sync::Mutex::new(None)).await }
    };
    spotify_src::set_setting(&s.library, Some(false)).unwrap();
    assert!(!ids(&batch(Some(s.reader.clone())).await).contains(&"r2"), "switch off");
    assert_eq!(radios_asked(&s.spotify).await, 0);
    spotify_src::set_setting(&s.library, Some(true)).unwrap();
    let mut with = batch(Some(s.reader.clone())).await;
    for _ in 0..20 {
        if ids(&with).contains(&"r2") {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        with = batch(Some(s.reader.clone())).await;
    }
    assert!(ids(&with).contains(&"r2"), "Spotify's: {:?}", ids(&with));
    assert_eq!(radios_asked(&s.spotify).await, 1, "kept a day");
    assert!(!ids(&batch(None).await).contains(&"r2"), "no account");
}
