mod common;

use std::time::Duration;

use common::spotify::{Setup, account_reader, autoplay_answers, autoplays_asked, ids, radio_answers, radios_asked, setup};
use navia_core::autoplay::{Answers, Ask, Autoplay, Externals, Taken, answer, fetch_answers_with};
use navia_core::deezer::Deezer;
use navia_core::engine::{self, AutoplayMode};

async fn ask(s: &Setup, seed: &str) -> navia_core::autoplay::Answers {
    let dz = Deezer::new("http://127.0.0.1:9").with_timing(Duration::from_millis(1), Duration::from_millis(50));
    let ext = Externals { deezer: &dz, spotify: Some(s.reader.clone()) };
    fetch_answers_with(&s.server.read_only_client(), &s.library, ext, &[seed.to_string()], engine::mode(&s.library)).await
}

#[tokio::test]
async fn a_seeds_spotify_radio_is_matched_and_kept_for_a_day_without_an_account() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    let answers = ask(&s, "thin").await;
    assert_eq!(ids(&answers.spotify), ["r2"], "the seed itself and songs the library lacks drop out");
    let radio = engine::list_from(Some(&s.library), &[s.library.song("thin").unwrap().unwrap()], answers, 50);
    assert!(radio.iter().any(|x| x.id == "r2"), "{:?}", ids(&radio));
    assert_eq!(ids(&ask(&s, "thin").await.spotify), ["r2"]);
    assert_eq!(radios_asked(&s.spotify).await, 1);
    let asked = s.spotify.received_requests().await.unwrap_or_default();
    assert!(asked.iter().any(|r| r.url.path().starts_with("/embed/")) && !asked.iter().any(|r| r.url.path() == "/api/token"), "the embed page's token, no sign-in");
}

#[tokio::test]
async fn the_servers_similar_songs_are_not_asked_when_spotify_answers() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    let answers = ask(&s, "full").await;
    assert!(answers.similar.iter().all(Vec::is_empty), "{:?}", answers.similar);
    assert!(ids(&answers.spotify).contains(&"r2"), "{:?}", ids(&answers.spotify));
    assert!(!s.server.state.lock().unwrap().calls.iter().any(|c| c == "getSimilarSongs2"));
}

#[tokio::test]
async fn spotify_is_asked_only_with_the_switch_on_and_in_the_navia_mode() {
    let s = setup(false).await;
    radio_answers(&s.spotify, 200).await;
    let off = ask(&s, "thin").await;
    assert!(off.spotify.is_empty(), "switch off");
    assert_eq!(ids(&off.similar[0]), ["r1"], "the server's similar songs instead");
    navia_core::deezer::set_setting(&s.library, Some(true)).unwrap();
    engine::set_mode(&s.library, AutoplayMode::Server).unwrap();
    assert!(ask(&s, "thin").await.spotify.is_empty(), "Server mode");
    assert!(s.spotify.received_requests().await.unwrap_or_default().is_empty());
}

#[tokio::test]
async fn a_failing_spotify_falls_back_to_the_server_and_is_asked_again_later() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 500).await;
    let answers = ask(&s, "thin").await;
    assert!(answers.spotify.is_empty());
    assert_eq!(ids(&answers.similar[0]), ["r1"], "Spotify and Deezer gave nothing, so the server answers");
    assert!(!engine::list_from(Some(&s.library), &[s.library.song("thin").unwrap().unwrap()], answers, 50).is_empty());
    ask(&s, "thin").await;
    let searches = s.spotify.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.query().is_some_and(|q| q.contains("searchTracks"))).count();
    assert!(searches >= 2, "not kept: asked again ({searches})");
}

#[tokio::test]
async fn a_song_tagged_in_another_script_is_found_by_its_isrc() {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, ResponseTemplate};
    let s = setup(true).await;
    let native = serde_json::json!({"data": {"searchV2": {"tracksV2": {"items": [{"item": {"data": common::spotify::track("sp-jp", "真夜中のシード", "アンカー・バンド")}}]}}}});
    let by_isrc = |r: &wiremock::Request| r.url.query().is_some_and(|q| q.contains("JPTEST0000001"));
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "searchTracks")).and(by_isrc).respond_with(ResponseTemplate::new(200).set_body_json(native)).with_priority(1).mount(&s.spotify).await;
    let thin = s.library.song("thin").unwrap().unwrap();
    assert_eq!(engine::spotify_src::track_id(&s.library, &s.reader, &thin).await, Some(Some("sp-jp".to_string())));
}

#[tokio::test]
async fn a_short_offer_adds_the_previous_songs_radio_kept_first() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    ask(&s, "full").await;
    assert_eq!(radios_asked(&s.spotify).await, 1);
    let dz = Deezer::new("http://127.0.0.1:9").with_timing(Duration::from_millis(1), Duration::from_millis(50));
    let ext = Externals { deezer: &dz, spotify: Some(s.reader.clone()) };
    let answers = fetch_answers_with(&s.server.read_only_client(), &s.library, ext, &["thin".to_string(), "full".to_string()], AutoplayMode::Navia).await;
    assert_eq!(ids(&answers.spotify), ["r2"]);
    assert!(ids(&answers.previous).contains(&"r2"), "{:?}", ids(&answers.previous));
    assert_eq!(radios_asked(&s.spotify).await, 2, "the lead's radio only: the previous song's was kept");
}

/// the setup's library as the account's Autoplay names it, between songs the library lacks.
const CATALOG: &[(&str, &str, &str)] = &[
    ("sp-r1", "Real One", "Real A"), ("sp-x1", "Not Here", "Stranger"), ("sp-r2", "Real Two", "Real B"),
    ("sp-o0", "Other 0", "Act 0"), ("sp-x2", "Nor Here", "Stranger"), ("sp-o1", "Other 1", "Act 1"),
    ("sp-o2", "Other 2", "Act 2"), ("sp-o3", "Other 3", "Act 3"), ("sp-o4", "Other 4", "Act 4"),
    ("sp-o5", "Other 5", "Act 5"), ("sp-o6", "Other 6", "Act 6"), ("sp-o7", "Other 7", "Act 7"),
    ("sp-o8", "Other 8", "Act 8"), ("sp-o9", "Other 9", "Act 9"), ("sp-o10", "Other 10", "Act 10"),
];

async fn ask_with(s: &Setup, account: &std::sync::Arc<navia_core::playlist_import::spotify_library::SpotifyLibrary>, ask: &Ask) -> Answers {
    let dz = Deezer::new("http://127.0.0.1:9").with_timing(Duration::from_millis(1), Duration::from_millis(50));
    let ext = Externals { deezer: &dz, spotify: Some(s.reader.clone()) };
    answer(&s.server.read_only_client(), &s.library, ext, Some(account.clone()), ask).await
}

fn ask_for(seed: &str) -> Ask {
    Ask::of(&[seed.to_string()], AutoplayMode::Navia, Duration::ZERO)
}

#[tokio::test]
async fn a_connected_accounts_autoplay_takes_the_radios_place_and_reads_on_while_the_library_has_few_of_its_songs() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    autoplay_answers(&s.spotify, CATALOG, 3).await;
    let account = account_reader(&s.spotify, &s.library, 200).await;
    let answers = ask_with(&s, &account, &ask_for("thin")).await;
    assert_eq!(ids(&answers.spotify), ["r1", "r2", "o0", "o1", "o2", "o3", "o4", "o5", "o6", "o7"], "four pages of three, what the library has");
    let asked = autoplays_asked(&s.spotify).await;
    assert_eq!(asked.len(), engine::spotify_src::STATION_PAGES);
    assert_eq!(asked[0], ["sp-thin"]);
    assert_eq!(asked[1], ["sp-r1", "sp-x1", "sp-r2", "sp-thin"], "the next page leaves out the one before");
    assert_eq!(radios_asked(&s.spotify).await, 0);
    assert_eq!(engine::spotify_src::kept(&s.library, "thin"), None, "never kept as the song's radio");
}

#[tokio::test]
async fn asking_again_in_the_same_queue_brings_other_songs_and_another_queue_starts_over() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    autoplay_answers(&s.spotify, CATALOG, 2).await;
    let account = account_reader(&s.spotify, &s.library, 200).await;
    let thin = Taken::of(&s.library.song("thin").unwrap().unwrap());
    let mut a = Autoplay::new();
    a.attach(s.library.clone());
    a.set_context(1, 1, ["thin"].into_iter());
    const ROWS: usize = 6;
    let offer = async |a: &mut Autoplay| -> Vec<String> {
        let mut ask = a.next_ask(Some("thin"), std::slice::from_ref(&thin)).expect("an ask");
        ask.wait = Duration::ZERO;
        let answers = ask_with(&s, &account, &ask).await;
        a.finish_answers(ask, answers);
        let rows = a.songs(std::slice::from_ref(&thin), ROWS).into_iter().map(|s| s.id).collect();
        a.on_show();
        rows
    };
    let first = offer(&mut a).await;
    assert!(first.contains(&"r1".to_string()) && first.len() == ROWS, "{first:?}");
    a.refresh(Some("thin"));
    let second = offer(&mut a).await;
    assert!(second.len() == ROWS && second.iter().all(|id| !first.contains(id)), "{first:?} then {second:?}");
    let again = autoplays_asked(&s.spotify).await;
    for known in ["sp-r1", "sp-x1"] {
        assert!(again[engine::spotify_src::STATION_PAGES].contains(&known.to_string()), "{again:?}");
    }
    // the same song as another queue, after a relaunch: what was suggested is left out there too
    let mut b = Autoplay::new();
    b.attach(s.library.clone());
    b.set_context(2, 2, ["thin"].into_iter());
    let asked = autoplays_asked(&s.spotify).await.len();
    let third = offer(&mut b).await;
    let left_out = &autoplays_asked(&s.spotify).await[asked];
    assert!(left_out.contains(&"sp-r1".to_string()), "{left_out:?}");
    assert_eq!(third[..5], ["o10", "r1", "r2", "o0", "o1"], "the only one not suggested yet, then the longest ago: {third:?}");
}

#[tokio::test]
async fn a_small_library_gets_back_what_fits_before_anything_that_fits_less() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    // six of the library's songs fit, and the account names nothing else it has
    let fitting = &CATALOG[..9];
    autoplay_answers(&s.spotify, fitting, 5).await;
    let account = account_reader(&s.spotify, &s.library, 200).await;
    let thin = Taken::of(&s.library.song("thin").unwrap().unwrap());
    let fits = ["r1", "r2", "o0", "o1", "o2", "o3", "o4"];
    let mut last: Vec<String> = Vec::new();
    for queue in 1..4 {
        let mut a = Autoplay::new();
        a.attach(s.library.clone());
        a.set_context(queue, queue, ["thin"].into_iter());
        let mut ask = a.next_ask(Some("thin"), std::slice::from_ref(&thin)).unwrap();
        ask.wait = Duration::ZERO;
        let answers = ask_with(&s, &account, &ask).await;
        a.finish_answers(ask, answers);
        let rows: Vec<String> = a.songs(std::slice::from_ref(&thin), fits.len()).into_iter().map(|s| s.id).collect();
        a.on_show();
        assert!(rows.iter().all(|id| fits.contains(&id.as_str())), "queue {queue}: {rows:?}");
        assert_eq!(rows.len(), fits.len());
        if queue > 1 {
            assert_eq!(rows, last, "the longest ago first, so in the same turn");
        }
        last = rows;
    }
}

#[tokio::test]
async fn an_account_that_is_signed_out_or_limited_leaves_the_radio() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    autoplay_answers(&s.spotify, CATALOG, 3).await;
    let refused = account_reader(&s.spotify, &s.library, 400).await;
    assert_eq!(ids(&ask_with(&s, &refused, &ask_for("thin")).await.spotify), ["r2"], "signed out");

    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    use wiremock::matchers::{method, path_regex};
    wiremock::Mock::given(method("GET")).and(path_regex("^/radio-apollo/")).respond_with(wiremock::ResponseTemplate::new(429).insert_header("retry-after", "60")).mount(&s.spotify).await;
    let account = account_reader(&s.spotify, &s.library, 200).await;
    for _ in 0..2 {
        assert_eq!(ids(&ask_with(&s, &account, &ask_for("thin")).await.spotify), ["r2"], "limited");
    }
    assert_eq!(autoplays_asked(&s.spotify).await.len(), 1, "not asked again before Spotify said so");
}
