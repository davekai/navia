
mod common;

use std::sync::Arc;
use std::time::Duration;

use common::spotify::{Setup, extender_answers, extends_asked, ids, radio_answers, radios_asked, setup};
use navia_core::deezer::{self, Deezer};
use navia_core::engine::{self, AutoplayMode};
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
async fn artist_radio_asks_spotify_only_with_the_switch_on() {
    let s = setup(false).await;
    radio_answers(&s.spotify, 200).await;
    artist_radio_answers(&s.spotify).await;
    assert_eq!(artist_radio(&s).await.from_spotify, 0, "switch off");
    assert_eq!(radios_asked(&s.spotify).await, 0);
    deezer::set_setting(&s.library, Some(true)).unwrap();
    engine::set_mode(&s.library, AutoplayMode::Server).unwrap();
    let mut radio = artist_radio(&s).await;
    for _ in 0..20 {
        if radio.from_spotify > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        radio = artist_radio(&s).await;
    }
    assert_eq!(ids(&radio.songs).len(), radio.from_spotify, "only Spotify's: {:?}", ids(&radio.songs));
    assert!(ids(&radio.songs).contains(&"r2"), "{:?}", ids(&radio.songs));
    assert_eq!(radios_asked(&s.spotify).await, 1, "kept a day");
}

#[tokio::test]
async fn without_genres_and_years_an_artist_spotify_names_twice_is_close_enough() {
    let s = setup(true).await;
    let c = rusqlite::Connection::open(s.library.path()).unwrap();
    c.execute_batch("UPDATE song SET data = (SELECT json_set(data, '$.id', 'o2', '$.title', 'Other 2') FROM song WHERE id = 'o1') WHERE id = 'o2';
        UPDATE song SET data = json_remove(data, '$.genre', '$.genres', '$.year');
        INSERT INTO deezer_cache(key, fetched_ms, used_ms, value) VALUES ('spotify_artist_radio:ar-Anchor Band', unixepoch() * 1000, unixepoch() * 1000, '[\"r1\", \"o1\", \"o2\"]');").unwrap();
    drop(c);
    let radio = artist_radio(&s).await;
    let mut named = ids(&radio.songs);
    named.sort();
    assert_eq!(named, ["o1", "o2", "thin"], "nothing says whether r1 is close, and thin is the artist's own");
    assert_eq!(s.server.calls("getSimilarSongs2"), 0);
}

/// `n` more songs by each act, four to an album.
async fn own_more(s: &Setup, acts: &[(&str, usize)]) {
    let songs = acts.iter().flat_map(|(act, n)| (0..*n).map(move |i| {
        let mut song = common::song(&format!("{act} {i}"), &format!("{act} song {i}"), act, &format!("{act} album {}", i / 4), "1");
        song.extra = json!({"duration": 200, "genre": "Rock", "year": 2000});
        song
    }));
    s.server.state.lock().unwrap().songs.extend(songs);
    Syncer::new(s.server.client(), s.library.clone(), SyncOptions::default()).full_sync(&|_| {}).await.unwrap();
}

/// the anchor's page on Spotify: one popular song and these similar artists.
async fn artist_page(s: &MockServer, popular: &str, similar: &[&str]) {
    let related: Vec<serde_json::Value> = similar.iter().map(|name| json!({"id": name, "uri": format!("spotify:artist:{name}"), "profile": {"name": name}})).collect();
    let page = json!({"data": {"artistUnion": {"discography": {"topTracks": {"items": [{"track": common::spotify::track("sp-top", popular, "Anchor Band")}]}}, "relatedContent": {"relatedArtists": {"totalCount": related.len(), "items": related}}}}});
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "queryArtistOverview")).respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(s).await;
}

async fn pages_read(s: &MockServer) -> usize {
    s.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.query().is_some_and(|q| q.contains("queryArtistOverview"))).count()
}

fn by(radio: &navia_core::artist_radio::ArtistRadio, act: &str) -> usize {
    radio.songs.iter().filter(|s| s.artist.as_deref() == Some(act)).count()
}

#[tokio::test]
async fn a_short_station_is_filled_with_the_artists_songs_and_the_similar_artists_between_them() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    artist_radio_answers(&s.spotify).await;
    let similar = ["Act 0", "Act 1", "Act 2", "Act 3"];
    artist_page(&s.spotify, "Anchor Band song 11", &["Act 0", "Act 1", "Not Owned", "Act 2", "Act 3"]).await;
    own_more(&s, &[("Anchor Band", 12), ("Act 0", 8), ("Act 1", 8), ("Act 2", 8), ("Act 3", 8)]).await;
    s.library.dont_recommend(navia_core::library::not_recommended::NotRecommendedKind::Song, "Anchor Band 3").unwrap();
    let mut orders = std::collections::HashSet::new();
    for _ in 0..5 {
        let radio = artist_radio(&s).await;
        let songs = ids(&radio.songs);
        assert_eq!(songs.len(), navia_core::autoplay::SHOWN, "{songs:?}");
        assert!(songs.contains(&"r2") && songs.contains(&"thin"), "what Spotify named stays: {songs:?}");
        assert_eq!(by(&radio, "Anchor Band"), 6, "{songs:?}");
        assert_eq!(similar.map(|act| by(&radio, act)).iter().sum::<usize>(), 18, "{songs:?}");
        assert!(songs.contains(&"Anchor Band 11") && !songs.contains(&"Anchor Band 3"), "popular first, Suggest Less never: {songs:?}");
        assert!(radio.songs.windows(3).all(|w| w.iter().filter(|s| s.artist.as_deref() == Some("Anchor Band")).count() < 2), "{songs:?}");
        orders.insert(songs.iter().map(|id| id.to_string()).collect::<Vec<_>>());
    }
    assert!(orders.len() > 1, "not the same each time");
    assert_eq!(pages_read(&s.spotify).await, 1, "the similar artists are kept");
    assert_eq!(s.server.calls("getSimilarSongs2"), 0);
}

#[tokio::test]
async fn the_artist_takes_over_a_short_station_only_without_similar_artists() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    artist_radio_answers(&s.spotify).await;
    artist_page(&s.spotify, "Anchor Band song 1", &["Not Owned"]).await;
    own_more(&s, &[("Anchor Band", 12)]).await;
    let radio = artist_radio(&s).await;
    assert_eq!((radio.songs.len(), by(&radio, "Anchor Band")), (14, 13), "all that's owned: {:?}", ids(&radio.songs));
}

#[tokio::test]
async fn a_station_that_isnt_short_stays_as_it_is_and_asks_for_no_similar_artists() {
    let s = setup(true).await;
    artist_radio_answers(&s.spotify).await;
    artist_page(&s.spotify, "Anchor Band song 1", &["Act 0"]).await;
    own_more(&s, &[("Anchor Band", 12)]).await;
    let mut named: Vec<String> = (0..20).map(|i| format!("o{i}")).chain(["Anchor Band 0", "full", "r1", "r2", "thin"].map(String::from)).collect();
    let c = rusqlite::Connection::open(s.library.path()).unwrap();
    c.execute("INSERT INTO deezer_cache(key, fetched_ms, used_ms, value) VALUES ('spotify_artist_radio:ar-Anchor Band', unixepoch() * 1000, unixepoch() * 1000, ?1)", [json!(named).to_string()]).unwrap();
    drop(c);
    let radio = artist_radio(&s).await;
    let mut songs = ids(&radio.songs);
    songs.sort();
    named.sort();
    assert_eq!(songs, named);
    assert_eq!(pages_read(&s.spotify).await, 0);
}

async fn playlist(s: &Setup) {
    let body = json!({"id": "pl", "name": "List", "owner": "tester", "readonly": false, "songCount": 1, "changed": "2026-01-01T00:00:00Z", "entry": [{"id": "thin", "title": "Thin Seed"}]});
    let mut header = body.clone();
    header.as_object_mut().unwrap().remove("entry");
    {
        let mut st = s.server.state.lock().unwrap();
        st.canned.insert("getPlaylist:pl".into(), json!({"playlist": body}));
        st.canned.insert("getPlaylists".into(), json!({"playlists": {"playlist": [header]}}));
    }
    Syncer::new(s.server.read_only_client(), s.library.clone(), SyncOptions::default()).refresh_playlist("pl").await.unwrap();
}

async fn batch(s: &Setup, reader: Option<Arc<SpotifyLibrary>>, state: &std::sync::Mutex<Option<navia_core::recommend::Recommender>>) -> Vec<String> {
    navia_core::recommend::batch_for_playlist_with(&s.server.read_only_client(), &s.library, reader, "pl", state).await.into_iter().map(|s| s.id).collect()
}

#[tokio::test]
async fn recommended_comes_from_spotifys_extender_with_the_whole_playlist_and_refresh_pages_on() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    extender_answers(&s.spotify, &[("sp-r2", "Real Two", "Real B"), ("sp-x", "Not Here", "Stranger"), ("sp-o3", "Other 3", "Act 3")]).await;
    playlist(&s).await;
    let state = std::sync::Mutex::new(None);
    assert_eq!(batch(&s, Some(s.reader.clone()), &state).await, ["r2", "o3"], "the extender's order, library songs only");
    let asked = s.spotify.received_requests().await.unwrap_or_default();
    let body: serde_json::Value = asked.iter().find(|r| r.url.path().contains("extendp")).unwrap().body_json().unwrap();
    assert_eq!(body["trackIDs"], json!(["sp-thin"]), "the playlist's songs as the seed");
    assert!(!s.server.state.lock().unwrap().calls.iter().any(|c| c == "getSimilarSongs2"), "the server isn't asked");
    batch(&s, Some(s.reader.clone()), &state).await;
    let pages: Vec<serde_json::Value> = s.spotify.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.path().contains("extendp")).map(|r| r.body_json().unwrap()).collect();
    assert!(pages.len() >= 2 && pages[1]["trackIDs"] == json!(["sp-thin"]) && pages[1]["trackSkipIDs"].as_array().unwrap().len() == 3, "Refresh skips what came before: {pages:?}");
}

#[tokio::test]
async fn recommended_falls_back_to_the_server_when_the_switch_is_off_or_spotify_gives_nothing() {
    let s = setup(false).await;
    radio_answers(&s.spotify, 200).await;
    extender_answers(&s.spotify, &[("sp-r2", "Real Two", "Real B")]).await;
    playlist(&s).await;
    let off = batch(&s, Some(s.reader.clone()), &std::sync::Mutex::new(None)).await;
    assert_eq!(off, ["r1"], "the server's similar songs");
    assert_eq!(extends_asked(&s.spotify).await, 0);
    let quiet = setup(true).await;
    extender_answers(&quiet.spotify, &[]).await;
    radio_answers(&quiet.spotify, 200).await;
    playlist(&quiet).await;
    assert_eq!(batch(&quiet, Some(quiet.reader.clone()), &std::sync::Mutex::new(None)).await, ["r1"], "Spotify answered nothing");
}

#[tokio::test]
async fn a_cold_playlist_asks_the_extender_once_a_few_songs_are_known_and_looks_up_the_rest_after() {
    let s = setup(true).await;
    extender_answers(&s.spotify, &[("sp-r2", "Real Two", "Real B")]).await;
    for i in 0..8 {
        let hit = json!({"data": {"searchV2": {"tracksV2": {"items": [{"item": {"data": common::spotify::track(&format!("sp-o{i}"), &format!("Other {i}"), &format!("Act {i}"))}}]}}}});
        let names = move |r: &wiremock::Request| r.url.query_pairs().any(|(k, v)| k == "variables" && v.contains(&format!("Act {i}")));
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "searchTracks")).and(names).respond_with(ResponseTemplate::new(200).set_body_json(hit)).mount(&s.spotify).await;
    }
    let entries: Vec<serde_json::Value> = (0..8).map(|i| common::spotify::entry(&format!("o{i}"), &format!("Other {i}"), &format!("Act {i}"))).collect();
    let body = json!({"id": "pl", "name": "List", "owner": "tester", "readonly": false, "songCount": 8, "changed": "2026-01-01T00:00:00Z", "entry": entries});
    let mut header = body.clone();
    header.as_object_mut().unwrap().remove("entry");
    {
        let mut st = s.server.state.lock().unwrap();
        st.canned.insert("getPlaylist:pl".into(), json!({"playlist": body}));
        st.canned.insert("getPlaylists".into(), json!({"playlists": {"playlist": [header]}}));
    }
    Syncer::new(s.server.read_only_client(), s.library.clone(), SyncOptions::default()).refresh_playlist("pl").await.unwrap();
    let seeds = |r: &wiremock::Request| r.body_json::<serde_json::Value>().unwrap()["trackIDs"].clone();

    assert_eq!(batch(&s, Some(s.reader.clone()), &std::sync::Mutex::new(None)).await, ["r2"]);
    let first = s.spotify.received_requests().await.unwrap_or_default().into_iter().find(|r| r.url.path().contains("extendp")).unwrap();
    assert_eq!(seeds(&first), json!(["sp-o7", "sp-o6", "sp-o5", "sp-o4", "sp-o3"]), "the newest songs, asked once enough are known");
    for _ in 0..100 {
        if (0..8).all(|i| navia_core::engine::spotify_src::kept_track_id(&s.library, &format!("o{i}")).is_some()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(searches(&s.spotify).await, 8, "the rest looked up after the batch, each song once");

    batch(&s, Some(s.reader.clone()), &std::sync::Mutex::new(None)).await;
    let last = s.spotify.received_requests().await.unwrap_or_default().into_iter().filter(|r| r.url.path().contains("extendp")).last().unwrap();
    assert_eq!(seeds(&last).as_array().unwrap().len(), 8, "the next visit sends the whole playlist");
    assert_eq!(searches(&s.spotify).await, 8, "and looks nothing up again");
}

async fn searches(s: &MockServer) -> usize {
    s.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.query().is_some_and(|q| q.contains("searchTracks"))).count()
}
