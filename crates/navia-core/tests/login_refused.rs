
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use wiremock::matchers::path_regex;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use navia_core::artwork::{ArtworkCache, ArtworkConfig};
use navia_core::audio::stream::{HttpFetcher, HttpStream, StreamConfig};
use navia_core::client::{Client, ClientConfig, Credentials, StreamOptions, WritePolicy};

fn png() -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 40, 40, 255])).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

struct Server(Arc<Mutex<Vec<String>>>);

impl Respond for Server {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut pairs: Vec<(String, String)> = request.url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        pairs.extend(url::form_urlencoded::parse(&request.body).map(|(k, v)| (k.into_owned(), v.into_owned())));
        let endpoint = request.url.path().rsplit('/').next().unwrap_or_default().to_string();
        let Some(user) = pairs.iter().find(|(k, _)| k == "u").map(|(_, v)| v.clone()) else {
            return ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": {"status": "ok", "version": "1.16.1", "openSubsonic": true, "openSubsonicExtensions": []}}));
        };
        self.0.lock().unwrap().push(user.clone());
        let reply = ResponseTemplate::new(200).set_delay(Duration::from_millis(150));
        if user == "stale" {
            return reply.set_body_json(json!({"subsonic-response": {"status": "failed", "version": "1.16.1", "error": {"code": 40, "message": "Wrong username or password"}}}));
        }
        match endpoint.as_str() {
            "getCoverArt" => reply.set_body_raw(png(), "image/png"),
            "stream" => reply.set_body_raw(vec![0u8; 4096], "audio/flac"),
            _ => reply.set_body_json(json!({"subsonic-response": {"status": "ok", "version": "1.16.1", "musicFolders": {"musicFolder": []}}})),
        }
    }
}

fn client(server: &MockServer, user: &str) -> Client {
    Client::new(ClientConfig::new(server.uri(), Credentials::new(user, "pw"))).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_login_reaches_the_server_once_and_a_new_login_flows() {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let server = MockServer::start().await;
    Mock::given(path_regex(r"^/rest/.*$")).respond_with(Server(sent.clone())).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();

    let stale = client(&server, "stale");
    let artwork = ArtworkCache::new(stale.clone(), ArtworkConfig { dir: dir.path().join("stale"), max_bytes: 1 << 20 }).unwrap();
    let stream_url = stale.stream_url("s1", &StreamOptions::default()).unwrap();
    let fetcher = HttpFetcher::new().unwrap().with_form_post(stale.form_post());
    let stream = tokio::task::spawn_blocking(move || HttpStream::open(&fetcher, stream_url, StreamConfig::default()).map(|_| ()));
    let mut reads = Vec::new();
    for _ in 0..4 {
        let c = stale.clone();
        reads.push(tokio::spawn(async move { c.ping().await.map(|_| ()) }));
        let c = stale.clone();
        reads.push(tokio::spawn(async move { c.music_folders().await.map(|_| ()) }));
    }
    let ids: Vec<String> = (0..4).map(|i| format!("al-{i}")).collect();
    let covers: Vec<_> = ids.iter().map(|id| artwork.cover(id, Some(300))).collect();
    for result in futures_util::future::join_all(covers).await {
        assert!(result.unwrap_err().is_auth_failure());
    }
    for read in reads {
        assert!(read.await.unwrap().unwrap_err().is_auth_failure());
    }
    assert!(stream.await.unwrap().unwrap_err().is_auth_failure());
    assert!(stale.login_refused());
    assert_eq!(*sent.lock().unwrap(), ["stale"], "only the first request carried the refused login");

    let writer = stale.copy_with_policy(WritePolicy::Allowed).unwrap();
    assert!(matches!(writer.scrobble("s1", true, None).await, Err(navia_core::Error::LoginRefused { .. })));
    assert!(stale.stream_url("s1", &StreamOptions::default()).is_err());
    assert_eq!(sent.lock().unwrap().len(), 1);

    let fresh = client(&server, "fresh");
    let artwork = ArtworkCache::new(fresh.clone(), ArtworkConfig { dir: dir.path().join("fresh"), max_bytes: 1 << 20 }).unwrap();
    let (ping, folders, cover) = tokio::join!(fresh.ping(), fresh.music_folders(), artwork.cover("al-1", Some(300)));
    ping.unwrap();
    folders.unwrap();
    cover.unwrap();
    assert!(!fresh.login_refused());
    assert_eq!(sent.lock().unwrap().iter().filter(|u| *u == "fresh").count(), 3);
}

/// refuses the first login it sees, as a lockout window or a server error answered with 40 does.
struct RefusesOnce(Arc<Mutex<Vec<String>>>);

impl Respond for RefusesOnce {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let endpoint = request.url.path().rsplit('/').next().unwrap_or_default().to_string();
        if !request.url.query_pairs().any(|(k, _)| k == "u") && !String::from_utf8_lossy(&request.body).contains("u=") {
            return ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": {"status": "ok", "version": "1.16.1", "openSubsonic": true, "openSubsonicExtensions": []}}));
        }
        let mut sent = self.0.lock().unwrap();
        sent.push(endpoint);
        if sent.len() == 1 {
            return ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": {"status": "failed", "version": "1.16.1", "error": {"code": 40, "message": "Wrong username or password"}}}));
        }
        ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": {"status": "ok", "version": "1.16.1", "musicFolders": {"musicFolder": []}}}))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_checks_a_refused_login_once_and_recovers() {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let server = MockServer::start().await;
    Mock::given(path_regex(r"^/rest/.*$")).respond_with(RefusesOnce(sent.clone())).mount(&server).await;
    let client = client(&server, "friend");

    assert!(client.check().await.unwrap_err().is_auth_failure());
    assert!(matches!(client.check().await, Err(navia_core::Error::LoginRefused { .. })), "a refusal latches until a retry");
    assert_eq!(sent.lock().unwrap().len(), 1);

    client.recheck_login();
    client.check().await.unwrap();
    client.music_folders().await.unwrap();
    assert!(!client.login_refused());
    assert_eq!(*sent.lock().unwrap(), ["ping", "ping", "getMusicFolders"]);
}
