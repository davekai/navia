
mod common;

use std::collections::HashMap;
use std::time::Duration;

use common::{FakeServer, FakeSong, State, song};
use navia_core::deezer::{self, Deezer, UserAction};
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use navia_core::playlist_import::{self, Confidence, ImportError, Reason, Service, SourceTrack, Spotify, TrackMatch};
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const DEEZER_FIXTURE: &str = include_str!("fixtures/deezer_playlist_867825522.json");
const SPOTIFY_EMBED: &str = include_str!("fixtures/spotify_embed_playlist.html");
const SPOTIFY_PAGE: &str = include_str!("fixtures/spotify_playlist_page.html");

fn listener() -> UserAction {
    UserAction::by_listener()
}

fn fake_deezer(server: &MockServer) -> Deezer {
    Deezer::new(server.uri()).with_timing(Duration::from_millis(1), Duration::from_secs(5))
}

async fn asked(server: &MockServer) -> Vec<String> {
    server.received_requests().await.unwrap().iter().map(|r| format!("{}?{}", r.url.path(), r.url.query().unwrap_or_default())).collect()
}

#[tokio::test]
async fn a_deezer_playlist_is_read_whole_across_pages() {
    let full: Value = serde_json::from_str(DEEZER_FIXTURE).unwrap();
    let all = full["tracks"]["data"].as_array().unwrap().clone();
    assert_eq!(all.len(), 100);
    let mut head = full.clone();
    head["tracks"]["data"] = json!(all[..40]);
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/playlist/867825522")).respond_with(ResponseTemplate::new(200).set_body_json(head)).mount(&server).await;
    Mock::given(method("GET"))
        .and(path("/playlist/867825522/tracks"))
        .and(query_param("index", "40"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": all[40..], "total": 100})))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/playlist/1")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"error": {"type": "DataException", "message": "no data", "code": 800}}))).mount(&server).await;
    let dz = fake_deezer(&server);

    let p = playlist_import::fetch("https://www.deezer.com/fr/playlist/867825522?utm_source=x", None, &dz, listener()).await.unwrap();
    assert_eq!((p.service, p.title.as_str(), p.creator.as_str(), p.total, p.truncated), (Service::Deezer, "80s Hits", "Laeti - Deezer Pop Editor", 100, false));
    assert!(p.description.starts_with("Revivez"));
    assert_eq!(p.tracks.len(), 100);
    let ids: Vec<String> = all.iter().map(|t| t["id"].to_string()).collect();
    assert_eq!(p.tracks.iter().map(|t| t.id.clone()).collect::<Vec<_>>(), ids, "in the playlist's order");
    let africa = &p.tracks[0];
    assert_eq!((africa.title.as_str(), africa.artists.clone(), africa.album.as_str(), africa.duration_s, africa.isrc.as_deref()), ("Africa", vec!["Toto".to_string()], "Toto IV", Some(296), Some("USSM19801941")));
    assert_eq!(africa.album_id.as_deref(), Some("116670"));
    let requests = asked(&server).await.len();
    assert_eq!(requests, 2, "the playlist, then one page");

    let again = playlist_import::fetch("867825522", None, &dz, listener()).await.unwrap();
    assert_eq!(again, p);
    assert_eq!(asked(&server).await.len(), requests);

    assert_eq!(playlist_import::fetch("https://www.deezer.com/playlist/1", None, &dz, listener()).await.err(), Some(ImportError::NotFound));
    assert_eq!(playlist_import::fetch("https://www.deezer.com/album/116670", None, &dz, listener()).await.err(), Some(ImportError::BadLink));
    assert_eq!(asked(&server).await.len(), requests + 1, "a bad link asks nothing");
}

#[tokio::test]
async fn a_spotify_playlist_is_read_from_its_public_pages() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/embed/playlist/37i9dQZF1DX4UtSsGT1Sbe")).respond_with(ResponseTemplate::new(200).set_body_string(SPOTIFY_EMBED)).mount(&server).await;
    Mock::given(method("GET")).and(path("/playlist/37i9dQZF1DX4UtSsGT1Sbe")).respond_with(ResponseTemplate::new(200).set_body_string(SPOTIFY_PAGE)).mount(&server).await;
    let dz = Deezer::new("http://127.0.0.1:9");
    let p = playlist_import::fetch_with("https://open.spotify.com/playlist/37i9dQZF1DX4UtSsGT1Sbe?si=abc", &dz, &Spotify::new(&server.uri(), &server.uri(), &server.uri(), None).unwrap(), listener()).await.unwrap();
    assert_eq!((p.service, p.title.as_str(), p.total, p.truncated), (Service::Spotify, "All Out 80s", 150, true));
    assert_eq!(p.tracks.len(), 7);
    assert!(p.tracks.iter().all(|t| t.isrc.is_none() && t.album.is_empty()), "the embed has no ISRCs or albums");
    let changed = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("<html><body>new layout</body></html>")).mount(&changed).await;
    assert!(matches!(playlist_import::fetch_with("spotify:playlist:37i9dQZF1DX4UtSsGT1Sbe", &dz, &Spotify::new(&changed.uri(), &changed.uri(), &changed.uri(), None).unwrap(), listener()).await, Err(ImportError::Unreadable(_))));
}

fn hit(id: i64, title: &str, artist: &str, album: &str, secs: u64, isrc: Option<&str>) -> Value {
    json!({"id": id, "title": title, "duration": secs, "isrc": isrc, "artist": {"name": artist}, "album": {"id": 1, "title": album}})
}

#[tokio::test]
async fn spotify_tracks_get_an_isrc_only_from_a_hit_that_agrees() {
    let (_server, _dir, db) = fixture_library().await;
    deezer::set_setting(&db, Some(false)).unwrap();
    let dz_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search/track"))
        .and(query_param("q", "Eurythmics sweet dreams"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            hit(10, "Sweet Dreams (Are Made of This)", "Eurythmics", "Greatest Hits", 290, Some("GBLONGER0001")),
            hit(11, "Sweet Dreams (Are Made of This) (Hot Remix)", "Eurythmics", "Remixes", 216, Some("GBREMIX00001")),
            hit(12, "Sweet Dreams (Are Made of This) (2005 Remaster)", "Eurythmics", "Sweet Dreams", 216, Some("GBARL0300589")),
        ]})))
        .mount(&dz_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/search/track"))
        .and(query_param("q", "a-ha take on me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [hit(20, "Take On Me", "Weezer", "Teal", 225, Some("USXX0000001")), hit(21, "Take On Me (Karaoke)", "Karaoke Hits", "K", 225, Some("USXX0000002"))]})))
        .mount(&dz_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/search/track"))
        .and(query_param("q", "Toto africa"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [hit(30, "Africa", "Toto", "Toto IV", 295, None)]})))
        .mount(&dz_server)
        .await;
    Mock::given(method("GET")).and(path("/track/30")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 30, "isrc": "USSM19801941"}))).mount(&dz_server).await;
    let dz = fake_deezer(&dz_server);
    let track = |id: &str, title: &str, artist: &str, secs: u32| SourceTrack { id: id.into(), title: title.into(), artists: vec![artist.into()], duration_s: Some(secs), ..Default::default() };
    let mut tracks = vec![
        track("sp1", "Sweet Dreams (Are Made of This) - 2005 Remaster", "Eurythmics, Annie Lennox, Dave Stewart", 217),
        track("sp2", "Take On Me", "a-ha", 225),
        SourceTrack { album: "Toto IV".into(), ..track("sp3", "Africa", "Toto", 296) },
    ];
    let mut lookups = Vec::new();
    let (found, report) = playlist_import::match_playlist(&db, &dz, Service::Spotify, &mut tracks, listener(), |p| {
        if let playlist_import::Progress::Lookups { done, of } = p {
            lookups.push((done, of));
        }
    })
    .await;
    assert_eq!((report.asked, report.found, report.not_needed, report.left_out, report.stopped.clone()), (2, 1, 1, 0, None), "Africa matched exactly by name, album and length: not looked up");
    assert_eq!(lookups.last(), Some(&(2, 2)));
    assert_eq!(tracks.iter().map(|t| t.isrc.as_deref()).collect::<Vec<_>>(), [Some("GBARL0300589"), None, None]);
    assert_eq!(deezer::gate(&db), deezer::Gate::Off, "the switch stays off");
    let before = asked(&dz_server).await.len();
    let mut again: Vec<SourceTrack> = tracks.iter().map(|t| SourceTrack { isrc: None, ..t.clone() }).collect();
    playlist_import::match_playlist(&db, &dz, Service::Spotify, &mut again, listener(), |_| {}).await;
    assert_eq!(again, tracks);
    assert_eq!(asked(&dz_server).await.len(), before);
    assert_eq!(found[0].found.as_ref().map(|c| (c.song.id.as_str(), c.reason)), Some(("eu1", Reason::Isrc)));
}

fn library_songs() -> Vec<FakeSong> {
    let s = |id: &str, title: &str, artist: &str, album: &str, secs: i64, extra: Value| {
        let mut f = song(id, title, artist, album, "1");
        let mut e = json!({"duration": secs, "suffix": "mp3", "bitRate": 320});
        e.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
        f.extra = e;
        f
    };
    let none = json!({});
    vec![
        s("fm1", "Dreams", "Fleetwood Mac", "Rumours", 257, json!({"isrc": ["USWB10400001"]})),
        s("fm2", "Go Your Own Way", "Fleetwood Mac", "Rumours", 223, none.clone()),
        s("fm3", "The Chain", "Fleetwood Mac", "Rumours", 270, none.clone()),
        s("fm4", "Don't Stop", "Fleetwood Mac", "Rumours", 192, none.clone()),
        s("c1", "Dreams", "Fleetwood Mac", "Now 80s", 257, none.clone()),
        s("c2", "Take On Me", "a-ha", "Now 80s", 225, none.clone()),
        s("ah1", "Take On Me", "a-ha", "Hunting High and Low", 225, json!({"suffix": "flac", "bitDepth": 16, "samplingRate": 44100, "bitRate": 900})),
        s("ah2", "Take On Me", "a-ha", "Hunting High and Low (Deluxe Edition)", 225, none.clone()),
        s("eu1", "Sweet Dreams (Are Made of This) (Remastered Version)", "Eurythmics", "Sweet Dreams (Are Made Of This)", 216, json!({"isrc": ["GBARL0300589"]})),
        s("eu2", "Sweet Dreams (Are Made Of This) (Hot Remix / Remastered Version)", "Eurythmics", "Sweet Dreams (Are Made Of This)", 319, json!({"isrc": ["GBARL0300597"]})),
        s("eu3", "Love Is a Stranger (Remastered Version)", "Eurythmics", "Sweet Dreams (Are Made Of This)", 223, none.clone()),
        s("gm1", "Careless Whisper", "George Michael", "Make It Big", 392, none.clone()),
        s("gm2", "Careless Whisper - Extended Mix", "George Michael", "Careless Whisper EP", 390, none.clone()),
        s("q1", "Bohemian Rhapsody - Remastered 2011", "Queen", "A Night at the Opera (2011 Remaster)", 355, none.clone()),
        s("q2", "Bohemian Rhapsody (Live Aid)", "Queen", "Live Aid", 150, none.clone()),
        s("dp1", "Get Lucky (feat. Pharrell Williams & Nile Rodgers)", "Daft Punk", "Random Access Memories", 369, none.clone()),
        s("dp2", "Get Lucky (Radio Edit) [feat. Pharrell Williams & Nile Rodgers]", "Daft Punk", "Get Lucky", 248, none.clone()),
        s("nv1", "Lithium (Live)", "Nirvana", "MTV Unplugged in New York", 257, none.clone()),
        s("ly1", "Layla - Acoustic", "Derek & The Dominos", "Layla Sessions", 423, none.clone()),
        s("t1", "Africa", "Toto", "Toto IV", 295, json!({"isrc": ["USSM19801941"]})),
    ]
}

async fn fixture_library() -> (FakeServer, tempfile::TempDir, Library) {
    let mut album_extra = HashMap::new();
    album_extra.insert("al-Now 80s".to_string(), json!({"isCompilation": true, "artist": "Various Artists"}));
    let state = State { folders: vec![("1".into(), "Music".into())], open_subsonic: true, last_scan: Some("2026-01-01T00:00:00Z".into()), songs: library_songs(), album_extra, ..Default::default() };
    let server = FakeServer::start(state).await;
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    Syncer::new(server.client(), library.clone(), SyncOptions::default()).full_sync(&|_| {}).await.unwrap();
    (server, dir, library)
}

struct Case {
    track: SourceTrack,
    want: Option<&'static str>,
    why: &'static str,
}

fn case(title: &str, artist: &str, album: &str, secs: u32, isrc: Option<&str>, want: Option<&'static str>, why: &'static str) -> Case {
    Case { track: SourceTrack { id: title.into(), title: title.into(), artists: vec![artist.into()], album: album.into(), duration_s: Some(secs), isrc: isrc.map(str::to_string), ..Default::default() }, want, why }
}

fn cases() -> Vec<Case> {
    let mut list = vec![
        case("Dreams - 2004 Remaster", "Fleetwood Mac", "Rumours (Super Deluxe)", 257, Some("USWB10400001"), Some("fm1"), "ISRC"),
        case("Go Your Own Way - 2004 Remaster", "Fleetwood Mac", "Rumours (Super Deluxe)", 224, None, Some("fm2"), "remaster note"),
        case("The Chain", "Fleetwood Mac", "Rumours", 271, None, Some("fm3"), "plain"),
        case("Take On Me", "a-ha", "Now That's What I Call 80s", 225, None, Some("ah1"), "original over compilation, then quality"),
        case("Sweet Dreams (Are Made of This) - 2005 Remaster", "Eurythmics, Annie Lennox, Dave Stewart", "", 216, None, Some("eu1"), "not the remix"),
        case("Careless Whisper", "George Michael", "The Final", 300, None, None, "only extended cuts here"),
        case("Careless Whisper (Extended Mix)", "George Michael", "Make It Big", 391, None, Some("gm1"), "the extended cut, same album"),
        case("Bohemian Rhapsody", "Queen", "A Night At The Opera", 354, None, Some("q1"), "studio over live"),
        case("Bohemian Rhapsody - Live Aid", "Queen", "Live Aid", 151, None, Some("q2"), "live wanted"),
        case("Get Lucky (Radio Edit) [feat. Pharrell Williams and Nile Rodgers]", "Daft Punk", "Get Lucky", 248, None, Some("dp2"), "radio edit"),
        case("Don't Stop - Single Version", "Fleetwood Mac", "Greatest Hits", 165, None, Some("fm4"), "single version 27 s shorter"),
        case("Lithium", "Nirvana", "Nevermind", 257, None, None, "only a live take"),
        case("Layla", "Derek & The Dominos", "Layla and Other Assorted Love Songs", 423, None, None, "only an acoustic take"),
        case("Africa - Sped Up", "Toto", "Africa (Sped Up)", 230, None, None, "sped up"),
        case("Africa", "TOTO", "Toto IV", 296, Some("USSM19801941"), Some("t1"), "ISRC, artist case"),
        case("Dreams", "Fleetwood Mac", "Now 80s", 257, None, Some("c1"), "the same compilation"),
    ];
    for (title, secs, want) in [("Love Is A Stranger", 223, "eu3"), ("Sweet Dreams", 216, "eu1")] {
        let mut c = case(title, "Eurythmics", "Sweet Dreams (Are Made Of This)", secs, None, Some(want), "album context");
        c.track.album_id = Some("dz-album-1".into());
        list.push(c);
    }
    list
}

#[tokio::test(flavor = "multi_thread")]
async fn matching_scores_on_the_fixture() {
    let (_server, _dir, db) = fixture_library().await;
    let cases = cases();
    let tracks: Vec<SourceTrack> = cases.iter().map(|c| c.track.clone()).collect();
    let mut heard: Vec<usize> = Vec::new();
    let found = playlist_import::match_tracks(&db, &tracks, |i, _| heard.push(i));
    assert_eq!(heard[..tracks.len()], (0..tracks.len()).collect::<Vec<_>>(), "every track heard in order first");
    let (mut right, mut wrong, mut missed, mut unsure) = (0, 0, 0, 0);
    for (c, m) in cases.iter().zip(&found) {
        let got = m.found.as_ref().filter(|f| f.confidence >= Confidence::Likely).map(|f| f.song.id.as_str());
        let verdict = match (c.want, got) {
            (w, g) if w == g => {
                right += 1;
                "ok"
            }
            (Some(_), None) => {
                missed += 1;
                "MISSED"
            }
            _ => {
                wrong += 1;
                "WRONG"
            }
        };
        unsure += usize::from(m.confidence() == Some(Confidence::Unsure));
        println!("{verdict:6} {:58} want {:5} got {:5} {:?} ({})", c.track.title, c.want.unwrap_or("-"), got.unwrap_or("-"), m.found.as_ref().map(|f| (f.confidence, f.reason)), c.why);
    }
    println!("found {right} of {}, wrong {wrong}, missed {missed}, unsure {unsure}", cases.len());
    assert_eq!((wrong, missed), (0, 0));
    let reason = |i: usize| found[i].found.as_ref().map(|f| f.reason);
    assert_eq!(reason(0), Some(Reason::Isrc));
    assert_eq!(reason(cases.len() - 1), Some(Reason::AlbumContext));
}

#[test]
fn the_plan_takes_confident_songs_once_and_unsure_ones_when_chosen() {
    use navia_core::client::Song;
    use navia_core::playlist_import::Candidate;
    let m = |id: &str, confidence: Confidence| TrackMatch { found: Some(Candidate { rowid: 1, song: Song { id: id.into(), ..Default::default() }, confidence, reason: Reason::Isrc }), candidates: Vec::new() };
    let matches = vec![m("a", Confidence::Exact), m("b", Confidence::Likely), m("c", Confidence::Unsure), TrackMatch::default(), m("a", Confidence::Likely), m("d", Confidence::Unsure)];
    let plan = playlist_import::plan(" 80s Hits ", " Tubes ", true, &matches, &[5]);
    assert_eq!(plan.song_ids, ["a", "b", "d"]);
    assert_eq!((plan.name.as_str(), plan.description.as_str(), plan.exact, plan.likely, plan.unsure, plan.missing), ("80s Hits", "Tubes", 1, 2, 2, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn creating_sends_the_songs_then_the_details() {
    let (server, _dir, db) = fixture_library().await;
    let syncer = Syncer::new(server.client(), db.clone(), SyncOptions::default());
    let plan = playlist_import::ImportPlan { name: "80s Hits".into(), description: "Tubes".into(), public: true, song_ids: vec!["t1".into(), "fm1".into()], exact: 2, likely: 0, unsure: 0, missing: 0 };
    let id = playlist_import::create(&syncer, &plan, true).await.unwrap().unwrap();
    let st = server.state.lock().unwrap();
    assert_eq!(st.playlist_creates, [("POST".to_string(), "80s Hits".to_string(), vec!["t1".to_string(), "fm1".to_string()])]);
    assert_eq!(st.playlist_updates.iter().map(|u| u.1.as_str()).collect::<Vec<_>>(), [id.as_str()], "name and songs first, then description and Public");
    drop(st);
    assert_eq!(db.playlist(&id).unwrap().unwrap().entry.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["t1", "fm1"]);
    let empty = playlist_import::ImportPlan { song_ids: Vec::new(), ..plan };
    assert!(playlist_import::create(&syncer, &empty, true).await.is_err());
    let read_only = Syncer::new(server.read_only_client(), db.clone(), SyncOptions::default());
    let again = playlist_import::ImportPlan { song_ids: vec!["t1".into()], ..empty };
    assert!(playlist_import::create(&read_only, &again, true).await.is_err());
    assert_eq!(server.state.lock().unwrap().playlist_creates.len(), 1);
}

async fn deezer_with(tracks: &[(i64, &str, &str, &str, u64, &str)]) -> MockServer {
    let server = MockServer::start().await;
    let data: Vec<Value> = tracks.iter().map(|(id, t, a, al, d, isrc)| json!({"id": id, "title": t, "duration": d, "isrc": isrc, "artist": {"name": a}, "album": {"id": 5, "title": al}})).collect();
    let body = json!({"id": 77, "title": "Road Mix", "description": "", "nb_tracks": data.len(), "creator": {"name": "Ann"}, "tracks": {"data": data}});
    Mock::given(method("GET")).and(path("/playlist/77")).respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
    server
}

#[tokio::test(flavor = "multi_thread")]
async fn a_synced_playlist_gets_only_new_songs_and_never_one_removed_by_hand() {
    use navia_core::playlist_import::sync;
    let (server, _dir, db) = fixture_library().await;
    let syncer = Syncer::new(server.client(), db.clone(), SyncOptions::default());
    let spotify = Spotify::new("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", None).unwrap();
    let first = deezer_with(&[(1, "Dreams", "Fleetwood Mac", "Rumours", 257, "USWB10400001"), (2, "Africa", "Toto", "Toto IV", 295, "USSM19801941"), (3, "Nowhere Song", "Nobody", "None", 200, "XX0000000001")]).await;
    let done = sync::import_whole(&syncer, &db, &fake_deezer(&first), &spotify, Service::Deezer, "77", Some(("ann", Some("https://img.example/ann.jpg"))), sync::Keep::Sync, true, |_| {}).await.unwrap();
    let id = done.playlist_id.clone().unwrap();
    assert_eq!((done.found, done.not_in_library), (2, 1));
    let info = sync::source_info(&db, &id).unwrap();
    assert_eq!((info.service, info.source_id.as_str(), info.owner_name.as_str(), info.owner_picture.as_deref(), info.profile_id.as_deref(), info.sync, info.handled), (Service::Deezer, "77", "Ann", Some("https://img.example/ann.jpg"), Some("ann"), true, 3));
    assert_eq!(sync::imported_from(&db, Service::Deezer, "77").map(|i| i.playlist_id), Some(id.clone()));
    let songs = |db: &Library| db.playlist(&id).unwrap().unwrap().entry.into_iter().map(|s| s.id).collect::<Vec<_>>();
    assert_eq!(songs(&db), ["fm1", "t1"]);

    syncer.remove_from_playlist(&id, &songs(&db), &[1], true).await.unwrap();
    let second = deezer_with(&[(4, "The Chain", "Fleetwood Mac", "Rumours", 270, ""), (2, "Africa", "Toto", "Toto IV", 295, "USSM19801941"), (1, "Dreams", "Fleetwood Mac", "Rumours", 257, "USWB10400001"), (5, "Gone Song", "Nobody", "None", 100, "")]).await;
    let report = sync::update(&syncer, &db, &fake_deezer(&second), &spotify, &id, true, |_| {}).await.unwrap();
    assert_eq!((report.new_on_source, report.added, report.not_in_library), (2, 1, 1));
    assert_eq!(songs(&db), ["fm1", "fm3"], "Africa stays removed");
    let again = sync::update(&syncer, &db, &fake_deezer(&second), &spotify, &id, true, |_| {}).await.unwrap();
    assert_eq!((again.new_on_source, again.added), (0, 0));
    assert_eq!(sync::source_info(&db, &id).unwrap().handled, 5);

    sync::set_sync(&db, &id, false).unwrap();
    assert!(sync::synced(&db).is_empty());
    assert_eq!(sync::imported(&db).len(), 1);

    let me = sync::LinkedProfile { service: "spotify".into(), id: "ann".into(), name: "Ann".into(), picture: None };
    sync::set_linked_profile(&db, Some(&me)).unwrap();
    assert_eq!(sync::linked_profile(&db), Some(me));
    sync::set_linked_profile(&db, None).unwrap();
    assert_eq!((sync::linked_profile(&db), sync::imported(&db).len()), (None, 1));
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot-a-real-picture";
const IMAGE_ROUTE: &str = r"^/api/playlist/[^/]+/image$";

async fn image_host() -> MockServer {
    let host = MockServer::start().await;
    Mock::given(method("GET")).and(path("/big.png")).respond_with(ResponseTemplate::new(200).set_body_bytes(PNG)).mount(&host).await;
    host
}

async fn image_route(server: &FakeServer, status: u16) {
    use wiremock::matchers::path_regex;
    Mock::given(method("POST")).and(path("/auth/login")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"token": "jwt"}))).mount(&server.server).await;
    Mock::given(method("POST")).and(path_regex(IMAGE_ROUTE)).respond_with(ResponseTemplate::new(status).set_body_string("{}")).mount(&server.server).await;
}

async fn uploads(server: &FakeServer) -> Vec<Vec<u8>> {
    let image = |p: &str| p.starts_with("/api/playlist/") && p.ends_with("/image");
    server.server.received_requests().await.unwrap().into_iter().filter(|r| r.method.as_str() == "POST" && image(r.url.path())).map(|r| r.body).collect()
}

async fn deezer_with_picture(picture: &str) -> MockServer {
    let server = MockServer::start().await;
    let body = json!({"id": 77, "title": "Road Mix", "description": "", "nb_tracks": 1, "creator": {"name": "Ann"}, "picture_big": "", "picture_xl": picture,
        "tracks": {"data": [{"id": 1, "title": "Dreams", "duration": 257, "isrc": "USWB10400001", "artist": {"name": "Fleetwood Mac"}, "album": {"id": 5, "title": "Rumours"}}]}});
    Mock::given(method("GET")).and(path("/playlist/77")).respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
    server
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_uploads_the_source_image_once_and_updates_leave_it() {
    use navia_core::playlist_import::{Cover, sync};
    let (server, _dir, db) = fixture_library().await;
    image_route(&server, 200).await;
    let host = image_host().await;
    let syncer = Syncer::new(server.client(), db.clone(), SyncOptions::default());
    let spotify = Spotify::new("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", None).unwrap();
    let deezer = deezer_with_picture(&format!("{}/big.png", host.uri())).await;
    let done = sync::import_whole(&syncer, &db, &fake_deezer(&deezer), &spotify, Service::Deezer, "77", None, sync::Keep::Sync, true, |_| {}).await.unwrap();
    assert_eq!(done.cover, Cover::Set);
    let sent = uploads(&server).await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].windows(PNG.len()).any(|w| w == PNG), "the downloaded image is what's uploaded");
    assert_eq!(host.received_requests().await.unwrap().len(), 1, "downloaded once");

    let id = done.playlist_id.unwrap();
    sync::update(&syncer, &db, &fake_deezer(&deezer), &spotify, &id, true, |_| {}).await.unwrap();
    assert_eq!(uploads(&server).await.len(), 1, "an update never touches the image");
    assert_eq!(host.received_requests().await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_import_succeeds_when_the_image_cannot_be_set() {
    use navia_core::playlist_import::{Cover, sync};
    let (server, _dir, db) = fixture_library().await;
    image_route(&server, 403).await;
    let host = image_host().await;
    let syncer = Syncer::new(server.client(), db.clone(), SyncOptions::default());
    let spotify = Spotify::new("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", None).unwrap();

    let deezer = deezer_with_picture(&format!("{}/big.png", host.uri())).await;
    let done = sync::import_whole(&syncer, &db, &fake_deezer(&deezer), &spotify, Service::Deezer, "77", None, sync::Keep::Once, true, |_| {}).await.unwrap();
    assert!(matches!(done.cover, Cover::Failed(_)), "{:?}", done.cover);
    let id = done.playlist_id.unwrap();
    assert!(db.playlist(&id).unwrap().is_some() && sync::source_info(&db, &id).is_some(), "the playlist is made and recorded");

    let deezer = deezer_with_picture(&format!("{}/gone.png", host.uri())).await;
    let done = sync::import_whole(&syncer, &db, &fake_deezer(&deezer), &spotify, Service::Deezer, "77", None, sync::Keep::Once, true, |_| {}).await.unwrap();
    assert!(matches!(&done.cover, Cover::Failed(why) if why.contains("Deezer")), "{:?}", done.cover);
    assert!(done.playlist_id.is_some());
    assert_eq!(uploads(&server).await.len(), 1, "only the first try reached the server");

    let deezer = deezer_with_picture("").await;
    let done = sync::import_whole(&syncer, &db, &fake_deezer(&deezer), &spotify, Service::Deezer, "77", None, sync::Keep::Once, true, |_| {}).await.unwrap();
    assert_eq!(done.cover, Cover::None);
    assert_eq!(uploads(&server).await.len(), 1);
}

const SPOTIFY_PLAYER_PAGE: &str = include_str!("fixtures/spotify_pathfinder_page.json");
const SPOTIFY_ID: &str = "37i9dQZF1DX4UtSsGT1Sbe";

async fn spotify_host() -> MockServer {
    let server = MockServer::start().await;
    let embed = SPOTIFY_EMBED.replace("\"accessToken\": \"REDACTED\", \"accessTokenExpirationTimestampMs\": 0", "\"accessToken\": \"test-token\", \"accessTokenExpirationTimestampMs\": 99999999999999");
    assert_ne!(embed, SPOTIFY_EMBED);
    Mock::given(method("GET")).and(path(format!("/embed/playlist/{SPOTIFY_ID}"))).respond_with(ResponseTemplate::new(200).set_body_string(embed)).mount(&server).await;
    let mut answer: Value = serde_json::from_str(SPOTIFY_PLAYER_PAGE).unwrap();
    answer["data"]["playlistV2"]["content"]["totalCount"] = json!(answer["data"]["playlistV2"]["content"]["items"].as_array().unwrap().len());
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).respond_with(ResponseTemplate::new(200).set_body_json(answer)).mount(&server).await;
    server
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spotify_read_has_the_owner_picture_and_the_largest_image() {
    let host = spotify_host().await;
    let spotify = Spotify::new(&host.uri(), &host.uri(), &host.uri(), None).unwrap();
    let p = spotify.playlist(SPOTIFY_ID).await.unwrap();
    assert_eq!(p.owner_picture.as_deref(), Some("https://i.scdn.co/image/ab6775700000ee8555c25988a6ac314394d3fbf5"), "the widest avatar");
    assert_eq!(p.picture.as_deref(), Some("https://i.scdn.co/image/ab67706f000000028c767aab2034bb8fafd33124"));
    let pictures = spotify.pictures(SPOTIFY_ID).await;
    assert_eq!(pictures.owner, p.owner_picture);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_recorded_without_an_owner_picture_gets_it_once() {
    use navia_core::playlist_import::sync::{self, Record};
    use navia_core::playlist_import::SourcePlaylist;
    let (server, _dir, db) = fixture_library().await;
    let syncer = Syncer::new(server.client(), db.clone(), SyncOptions::default());
    let id = syncer.create_playlist_with("All Out 80s", &["fm1".into()], true).await.unwrap().unwrap();
    let source = SourcePlaylist { service: Service::Spotify, id: SPOTIFY_ID.into(), title: "All Out 80s".into(), creator: "Spotify".into(), description: String::new(), total: 1, picture: None, owner_picture: None, tracks: Vec::new(), truncated: false, shortfall: None };
    sync::record(&db, &Record { playlist_id: &id, source: &source, owner_picture: None, profile_id: None, sync: false }).unwrap();
    assert_eq!(sync::source_info(&db, &id).unwrap().owner_picture, None);

    let host = spotify_host().await;
    let spotify = Spotify::new(&host.uri(), &host.uri(), &host.uri(), None).unwrap();
    let want = Some("https://i.scdn.co/image/ab6775700000ee8555c25988a6ac314394d3fbf5".to_string());
    assert_eq!(sync::fill_owner_picture(&db, &spotify, &id).await, want);
    assert_eq!(sync::source_info(&db, &id).unwrap().owner_picture, want);
    let asked = host.received_requests().await.unwrap().len();
    assert_eq!(sync::fill_owner_picture(&db, &spotify, &id).await, want);
    assert_eq!(host.received_requests().await.unwrap().len(), asked, "kept, not asked again");

    let with = SourcePlaylist { owner_picture: Some("https://img.example/owner.jpg".into()), ..source };
    sync::record(&db, &Record { playlist_id: &id, source: &with, owner_picture: Some("https://img.example/profile.jpg"), profile_id: Some("p"), sync: false }).unwrap();
    assert_eq!(sync::source_info(&db, &id).unwrap().owner_picture.as_deref(), Some("https://img.example/owner.jpg"));
}

#[test]
fn a_spotify_cover_is_tried_at_640_px_first() {
    assert_eq!(
        playlist_import::cover_links("https://i.scdn.co/image/ab67706f000000028c767aab2034bb8fafd33124"),
        ["https://i.scdn.co/image/ab67706f000000038c767aab2034bb8fafd33124", "https://i.scdn.co/image/ab67706f000000028c767aab2034bb8fafd33124"]
    );
    assert_eq!(
        playlist_import::cover_links("https://i.scdn.co/image/ab67616d00001e02aa"),
        ["https://i.scdn.co/image/ab67616d0000b273aa", "https://i.scdn.co/image/ab67616d00001e02aa"],
        "an album cover standing in for the playlist"
    );
    assert_eq!(playlist_import::cover_links("https://mosaic.scdn.co/300/aa bb"), ["https://mosaic.scdn.co/640/aa bb", "https://mosaic.scdn.co/300/aa bb"]);
    assert_eq!(playlist_import::cover_links("https://mosaic.scdn.co/640/aa").len(), 1);
    assert_eq!(playlist_import::cover_links("https://cdn-images.dzcdn.net/images/playlist/x/1000x1000.jpg").len(), 1);
}

async fn private_spotify(images: Value) -> MockServer {
    let sp = MockServer::start().await;
    Mock::given(method("POST")).and(path("/api/token")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_token": "a", "expires_in": 3600}))).mount(&sp).await;
    Mock::given(method("GET")).and(path("/embed/playlist/priv")).respond_with(ResponseTemplate::new(404)).mount(&sp).await;
    let item = json!({"uid": "u1", "itemV2": {"data": {"__typename": "Track", "uri": "spotify:track:sDreams", "name": "Dreams", "artists": {"items": [{"profile": {"name": "Fleetwood Mac"}}]},
        "albumOfTrack": {"name": "Rumours", "uri": "spotify:album:r"}, "trackDuration": {"totalMilliseconds": 257000}}}});
    let playlist = json!({"__typename": "Playlist", "name": "My Playlist", "description": "", "ownerV2": {"data": {"name": "dee", "avatar": {"sources": [{"url": "https://img.example/dee.jpg", "width": 300}]}}},
        "images": images, "currentUserCapabilities": {"canEditItems": true}, "content": {"totalCount": 1, "items": [item]}});
    Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "fetchPlaylist"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"playlistV2": playlist}}))).mount(&sp).await;
    sp
}

fn signed_in(sp: &MockServer, db: &Library) -> Spotify {
    use navia_core::playlist_import::spotify_library::SpotifyLibrary;
    use navia_core::spotify_connect::SpotifyAccount;
    let account = std::sync::Arc::new(SpotifyAccount::new(&sp.uri(), Some(std::sync::Arc::new(OneSecret)), "a"));
    let lib = std::sync::Arc::new(SpotifyLibrary::new(account, &sp.uri(), &sp.uri(), Some(db.clone())));
    Spotify::new(&sp.uri(), &sp.uri(), &sp.uri(), None).unwrap().with_account(lib)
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

#[tokio::test(flavor = "multi_thread")]
async fn a_private_playlist_read_through_the_account_keeps_its_grid_image() {
    use navia_core::playlist_import::{Cover, sync};
    let (server, _dir, db) = fixture_library().await;
    image_route(&server, 200).await;
    let host = image_host().await;
    let syncer = Syncer::new(server.client(), db.clone(), SyncOptions::default());
    let deezer = Deezer::new("http://127.0.0.1:9").with_timing(Duration::from_millis(1), Duration::from_millis(200));
    let grid = |big: &str| json!({"items": [{"sources": [{"url": big, "width": 640, "height": 640}, {"url": "https://img.example/300.jpg", "width": 300, "height": 300}, {"url": "https://img.example/60.jpg", "width": 60, "height": 60}]}]});
    let sp = private_spotify(grid(&format!("{}/big.png", host.uri()))).await;
    let spotify = signed_in(&sp, &db);

    let read = spotify.playlist("priv").await.unwrap();
    assert_eq!(read.picture, Some(format!("{}/big.png", host.uri())), "the widest of the account's answer");
    assert_eq!(read.owner_picture.as_deref(), Some("https://img.example/dee.jpg"));
    let embed_asked = |reqs: Vec<wiremock::Request>| reqs.iter().any(|r| r.url.path().starts_with("/embed/"));
    assert!(!embed_asked(sp.received_requests().await.unwrap()), "the anonymous pages aren't asked when the account had the image");

    let done = sync::import_whole(&syncer, &db, &deezer, &spotify, Service::Spotify, "priv", None, sync::Keep::Once, true, |_| {}).await.unwrap();
    assert!(done.playlist_id.is_some());
    assert_eq!(done.cover, Cover::Set);
    assert_eq!(uploads(&server).await.len(), 1);

    let sp = private_spotify(grid(&format!("{}/gone.png", host.uri()))).await;
    let done = sync::import_whole(&syncer, &db, &deezer, &signed_in(&sp, &db), Service::Spotify, "priv", None, sync::Keep::Once, true, |_| {}).await.unwrap();
    assert!(matches!(&done.cover, Cover::Failed(why) if why.contains("Spotify")), "{:?}", done.cover);

    let sp = private_spotify(json!({"items": []})).await;
    let done = sync::import_whole(&syncer, &db, &deezer, &signed_in(&sp, &db), Service::Spotify, "priv", None, sync::Keep::Once, true, |_| {}).await.unwrap();
    assert_eq!(done.cover, Cover::None);
    assert!(embed_asked(sp.received_requests().await.unwrap()), "the anonymous read is the fallback");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_playlists_own_cover_tiles_are_its_first_distinct_albums() {
    let (server, _dir, db) = fixture_library().await;
    let syncer = Syncer::new(server.client(), db.clone(), SyncOptions::default());
    let songs: Vec<String> = ["fm1", "fm2", "c1", "ah1", "fm3", "t1", "ly1"].iter().map(|s| s.to_string()).collect();
    let id = syncer.create_playlist_with("Tiles", &songs, true).await.unwrap().unwrap();
    assert_eq!(db.playlist_albums(&id, 4).unwrap(), ["al-Rumours", "al-Now 80s", "al-Hunting High and Low", "al-Toto IV"]);
    assert_eq!(db.playlist_albums(&id, 1).unwrap(), ["al-Rumours"]);
    assert!(db.playlist_albums("nothing", 4).unwrap().is_empty());
}
