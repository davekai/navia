
mod common;

use std::time::Duration;

use common::spotify::{ids, radio_answers, radios_asked, setup, Setup};
use navia_core::autoplay::{Externals, fetch_answers_with};
use navia_core::deezer::Deezer;
use navia_core::engine::{self, AutoplayMode, spotify_src};
use navia_core::listenbrainz::ListenBrainz;

async fn ask(s: &Setup, seed: &str) -> navia_core::autoplay::Answers {
    let dz = Deezer::new("http://127.0.0.1:9").with_timing(Duration::from_millis(1), Duration::from_millis(50));
    let lb = ListenBrainz::new("http://127.0.0.1:9").with_pace(Duration::from_millis(1));
    let ext = Externals { deezer: &dz, listenbrainz: &lb, spotify: Some(s.reader.clone()) };
    fetch_answers_with(&s.server.read_only_client(), &s.library, ext, &[seed.to_string()], AutoplayMode::Navia).await
}

#[tokio::test]
async fn a_seeds_spotify_radio_is_matched_and_kept_for_a_day() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    let answers = ask(&s, "thin").await;
    assert_eq!(ids(&answers.spotify), ["r2"], "the seed itself and songs the library lacks drop out");
    let radio = engine::list_from(Some(&s.library), &[s.library.song("thin").unwrap().unwrap()], answers, 50);
    assert!(radio.iter().any(|x| x.id == "r2"), "{:?}", ids(&radio));
    assert_eq!(ids(&ask(&s, "thin").await.spotify), ["r2"]);
    assert_eq!(radios_asked(&s.spotify).await, 1);
}

#[tokio::test]
async fn spotify_is_asked_as_a_full_source_when_connected() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    let answers = ask(&s, "full").await;
    assert_eq!(answers.similar[0].len(), 20, "the other sources are enough on their own");
    assert!(ids(&answers.spotify).contains(&"r2"), "Spotify is asked all the same: {:?}", ids(&answers.spotify));
    let radio = engine::list_from(Some(&s.library), &[s.library.song("full").unwrap().unwrap()], answers, 50);
    assert!(radio.iter().any(|x| x.id == "r2"), "{:?}", ids(&radio));
    assert_eq!(radios_asked(&s.spotify).await, 1);
}

#[tokio::test]
async fn spotify_is_asked_only_connected_on_and_in_the_navia_mode() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 200).await;
    spotify_src::set_setting(&s.library, Some(false)).unwrap();
    assert!(ask(&s, "thin").await.spotify.is_empty(), "switch off");
    spotify_src::set_setting(&s.library, Some(true)).unwrap();
    engine::set_mode(&s.library, AutoplayMode::Server).unwrap();
    assert!(ask(&s, "thin").await.spotify.is_empty(), "Server mode");
    assert_eq!(radios_asked(&s.spotify).await, 0);
    let signed_out = setup(false).await;
    radio_answers(&signed_out.spotify, 200).await;
    assert!(ask(&signed_out, "thin").await.spotify.is_empty(), "no account");
    assert!(signed_out.spotify.received_requests().await.unwrap_or_default().is_empty());
}

#[tokio::test]
async fn a_failing_spotify_plays_the_other_sources_and_is_asked_again_later() {
    let s = setup(true).await;
    radio_answers(&s.spotify, 500).await;
    let answers = ask(&s, "thin").await;
    assert!(answers.spotify.is_empty());
    assert_eq!(ids(&answers.similar[0]), ["r1"], "the server's answer is unchanged");
    assert!(!engine::list_from(Some(&s.library), &[s.library.song("thin").unwrap().unwrap()], answers, 50).is_empty());
    ask(&s, "thin").await;
    let searches = s.spotify.received_requests().await.unwrap_or_default().iter().filter(|r| r.url.query().is_some_and(|q| q.contains("searchTracks"))).count();
    assert!(searches >= 2, "not kept: asked again ({searches})");
}
