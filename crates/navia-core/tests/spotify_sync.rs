
mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use common::{FakeServer, FakeSong, State, song};
use futures_util::{SinkExt, StreamExt};
use navia_core::audio::airplay::SecretStore;
use navia_core::deezer::Deezer;
use navia_core::library::sync::{SyncOptions, Syncer};
use navia_core::library::{Library, LibraryConfig};
use navia_core::playlist_import::liked_sync::{self, LikedError, LikedMode, LikedReport, Pass};
use navia_core::playlist_import::live::{self, Dealer, LiveContext, LiveSink};
use navia_core::playlist_import::spotify_library::SpotifyLibrary;
use navia_core::playlist_import::spotify_sync;
use navia_core::playlist_import::sync::{self as sources, Keep, Record, UpdateError, UpdateReport};
use navia_core::playlist_import::{Service, SourcePlaylist, Spotify, two_way};
use navia_core::spotify_connect::SpotifyAccount;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

struct OneSecret;
impl SecretStore for OneSecret {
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

const CATALOG: &[(&str, &str, &str, u32)] = &[
    ("sDreams", "Dreams", "Fleetwood Mac", 257),
    ("sChain", "The Chain", "Fleetwood Mac", 270),
    ("sAfrica", "Africa", "TOTO", 296),
    ("sTake", "Take on Me", "a-ha", 226),
    ("sX", "A Song Nobody Has", "Nobody", 200),
    ("sY", "Another Unknown", "Nobody", 180),
];

fn track(id: &str) -> Value {
    let (_, title, artist, secs) = CATALOG.iter().find(|c| c.0 == id).unwrap();
    json!({"__typename": "Track", "uri": format!("spotify:track:{id}"), "name": title, "artists": {"items": [{"profile": {"name": artist}}]},
           "albumOfTrack": {"name": "", "uri": ""}, "trackDuration": {"totalMilliseconds": secs * 1000}, "duration": {"totalMilliseconds": secs * 1000}})
}

#[derive(Default)]
struct Held {
    list: Vec<(String, String)>,
    next: usize,
    revision: u32,
    likes: Vec<String>,
    /// likes served before the read comes back empty.
    likes_served: Option<usize>,
    likes_total_missing: bool,
}

type Remote = Arc<Mutex<Held>>;

fn held(list: &[&str]) -> Remote {
    let list: Vec<(String, String)> = list.iter().enumerate().map(|(i, t)| (format!("u{}", i + 1), t.to_string())).collect();
    let next = list.len();
    Arc::new(Mutex::new(Held { list, next, revision: 1, ..Default::default() }))
}

fn revision_text(n: u32) -> String {
    let mut r = n.to_be_bytes().to_vec();
    r.extend([9u8; 20]);
    base64::engine::general_purpose::STANDARD.encode(r)
}

fn place(list: &[(String, String)], p: &Value) -> usize {
    let uid = p["fromUid"].as_str().unwrap_or_default();
    let at = || list.iter().position(|(u, _)| u == uid).expect("anchor uid");
    match p["moveType"].as_str().unwrap() {
        "TOP_OF_PLAYLIST" => 0,
        "BOTTOM_OF_PLAYLIST" => list.len(),
        "AFTER_UID" => at() + 1,
        "BEFORE_UID" => at(),
        other => panic!("{other}"),
    }
}

async fn spotify(remote: Remote) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/api/token")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_token": "a", "expires_in": 3600}))).mount(&server).await;
    let read = remote.clone();
    let remote_for_meta = remote.clone();
    Mock::given(method("GET")).and(path("/pathfinder/v1/query"))
        .respond_with(move |r: &Request| {
            let q = |k: &str| r.url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned()).unwrap_or_default();
            let vars: Value = serde_json::from_str(&q("variables")).unwrap();
            match q("operationName").as_str() {
                "fetchPlaylist" => {
                    let list = read.lock().unwrap().list.clone();
                    let from = vars["offset"].as_u64().unwrap() as usize;
                    let items: Vec<Value> = list.iter().skip(from).take(100).map(|(uid, id)| json!({"uid": uid, "itemV2": {"data": track(id)}})).collect();
                    ResponseTemplate::new(200).set_body_json(json!({"data": {"playlistV2": {"__typename": "Playlist", "name": "Road", "currentUserCapabilities": {"canEditItems": true}, "content": {"totalCount": list.len(), "items": items}}}}))
                }
                "searchTracks" => {
                    let term = vars["searchTerm"].as_str().unwrap();
                    let hits: Vec<&str> = match term {
                        "isrc:USSM19801941" => vec!["sAfrica"],
                        t if t.to_lowercase().contains("take on me") => vec!["sTake"],
                        _ => vec![],
                    };
                    let items: Vec<Value> = hits.iter().map(|id| json!({"item": {"data": track(id)}})).collect();
                    ResponseTemplate::new(200).set_body_json(json!({"data": {"searchV2": {"tracksV2": {"items": items}}}}))
                }
                "fetchLibraryTracks" => {
                    let (likes, served, missing) = {
                        let h = read.lock().unwrap();
                        (h.likes.clone(), h.likes_served.unwrap_or(usize::MAX), h.likes_total_missing)
                    };
                    let from = vars["offset"].as_u64().unwrap() as usize;
                    let items: Vec<Value> = likes.iter().take(served).skip(from).take(50).map(|id| json!({"track": {"_uri": format!("spotify:track:{id}"), "data": track(id)}})).collect();
                    let mut tracks = json!({"totalCount": likes.len(), "items": items});
                    if missing {
                        tracks.as_object_mut().unwrap().remove("totalCount");
                    }
                    ResponseTemplate::new(200).set_body_json(json!({"data": {"me": {"library": {"tracks": tracks}}}}))
                }
                other => panic!("unexpected query {other}"),
            }
        })
        .mount(&server).await;
    Mock::given(method("POST")).and(path("/pathfinder/v2/query"))
        .respond_with(move |r: &Request| {
            let body: Value = serde_json::from_slice(&r.body).unwrap();
            let v = &body["variables"];
            let mut held = remote.lock().unwrap();
            let Held { list, next, revision, likes, .. } = &mut *held;
            let uris: Vec<String> = v["libraryItemUris"].as_array().into_iter().flatten().map(|u| u.as_str().unwrap().trim_start_matches("spotify:track:").to_string()).collect();
            match body["operationName"].as_str().unwrap() {
                "addToLibrary" => {
                    for id in uris.into_iter().rev() {
                        likes.retain(|l| *l != id);
                        likes.insert(0, id);
                    }
                    return ResponseTemplate::new(200).set_body_json(json!({"data": {}}));
                }
                "removeFromLibrary" => {
                    likes.retain(|l| !uris.contains(l));
                    return ResponseTemplate::new(200).set_body_json(json!({"data": {}}));
                }
                _ => *revision += 1,
            }
            match body["operationName"].as_str().unwrap() {
                "addToPlaylist" => {
                    let at = place(list, &v["newPosition"]);
                    for (n, uri) in v["playlistItemUris"].as_array().unwrap().iter().enumerate() {
                        *next += 1;
                        list.insert(at + n, (format!("u{next}"), uri.as_str().unwrap().trim_start_matches("spotify:track:").to_string()));
                    }
                }
                "removeFromPlaylist" => {
                    let gone: Vec<&str> = v["uids"].as_array().unwrap().iter().map(|u| u.as_str().unwrap()).collect();
                    list.retain(|(u, _)| !gone.contains(&u.as_str()));
                }
                "moveItemsInPlaylist" => {
                    let uid = v["uids"][0].as_str().unwrap();
                    let from = list.iter().position(|(u, _)| u == uid).unwrap();
                    let item = list.remove(from);
                    let at = place(list, &v["newPosition"]);
                    list.insert(at, item);
                }
                other => panic!("unexpected edit {other}"),
            }
            ResponseTemplate::new(200).set_body_json(json!({"data": {}}))
        })
        .mount(&server).await;
    let meta = read_meta(remote_for_meta);
    Mock::given(method("GET")).and(path_regex(r"^/playlist/v2/playlist/[^/]+/metadata$")).respond_with(meta).mount(&server).await;
    server
}

fn read_meta(remote: Remote) -> impl Fn(&Request) -> ResponseTemplate {
    move |_: &Request| ResponseTemplate::new(200).set_body_json(json!({"revision": revision_text(remote.lock().unwrap().revision), "length": 0}))
}

fn library_songs() -> Vec<FakeSong> {
    let s = |id: &str, title: &str, artist: &str, album: &str, secs: i64, extra: Value| {
        let mut f = song(id, title, artist, album, "1");
        let mut e = json!({"duration": secs, "suffix": "mp3", "bitRate": 320});
        e.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
        f.extra = e;
        f
    };
    vec![
        s("fm1", "Dreams", "Fleetwood Mac", "Rumours", 257, json!({})),
        s("fm3", "The Chain", "Fleetwood Mac", "Rumours", 270, json!({})),
        s("t1", "Africa", "Toto", "Toto IV", 295, json!({"isrc": ["USSM19801941"]})),
        s("ah1", "Take On Me", "a-ha", "Hunting High and Low", 225, json!({})),
        s("lo1", "Only Here", "Local Band", "Demo", 150, json!({})),
    ]
}

fn ids(remote: &Remote) -> Vec<String> {
    remote.lock().unwrap().list.iter().map(|(_, id)| id.clone()).collect()
}

fn no_deezer() -> Deezer {
    Deezer::new("http://127.0.0.1:9").with_timing(Duration::from_millis(1), Duration::from_millis(200))
}

fn account(sp: &MockServer, db: &Library) -> SpotifyLibrary {
    let account = Arc::new(SpotifyAccount::new(&sp.uri(), Some(Arc::new(OneSecret)), "a"));
    SpotifyLibrary::new(account, &sp.uri(), &sp.uri(), Some(db.clone())).with_spclient(&sp.uri())
}

async fn library() -> (FakeServer, tempfile::TempDir, Library, Syncer) {
    let state = State { folders: vec![("1".into(), "Music".into())], open_subsonic: true, last_scan: Some("2026-01-01T00:00:00Z".into()), songs: library_songs(), ..Default::default() };
    let server = FakeServer::start(state).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    let syncer = Syncer::new(server.client(), db.clone(), SyncOptions::default());
    syncer.full_sync(&|_| {}).await.unwrap();
    (server, dir, db, syncer)
}

fn playlist_songs(db: &Library, id: &str) -> Vec<String> {
    db.playlist(id).unwrap().unwrap().entry.into_iter().map(|s| s.id).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_way_sync_round_trip() {
    let (_server, _dir, db, syncer) = library().await;
    let remote = held(&["sDreams", "sX"]);
    let sp = spotify(remote.clone()).await;
    let lib = account(&sp, &db);
    let deezer = no_deezer();

    let id = syncer.create_playlist_with("Road", &["fm1".into(), "t1".into()], true).await.unwrap().unwrap();
    let source = SourcePlaylist { service: Service::Spotify, id: "sp1".into(), title: "Road".into(), creator: "Me".into(), description: String::new(), total: 2, picture: None, owner_picture: None, tracks: Vec::new(), truncated: false, shortfall: None };
    sources::record(&db, &Record { playlist_id: &id, source: &source, owner_picture: None, profile_id: None, sync: true }).unwrap();
    two_way::set_two_way(&db, &id, true).unwrap();

    let first = spotify_sync::sync(&syncer, &db, &deezer, &lib, &id, true, |_| {}).await.unwrap();
    assert_eq!((first.to_spotify.added, first.to_navia.added, first.missing.len(), first.navia_only, first.remote_calls), (1, 0, 1, 0, 1), "{first:?}");
    assert_eq!(first.spotify_lookups, (1, 1), "Africa found on Spotify by its ISRC");
    assert_eq!(ids(&remote), ["sDreams", "sX", "sAfrica"]);
    assert_eq!(playlist_songs(&db, &id), ["fm1", "t1"]);
    let base = two_way::base(&db, &id);
    assert_eq!(base.iter().map(|e| (e.remote_id.as_deref(), e.song_id.as_deref())).collect::<Vec<_>>(), [(Some("sDreams"), Some("fm1")), (Some("sX"), None), (Some("sAfrica"), Some("t1"))]);
    let rows = two_way::rows(&base, &playlist_songs(&db, &id));
    assert!(matches!(&rows[1], two_way::Row::Missing(e) if e.title == "A Song Nobody Has"), "the missing song keeps its place");

    let plan = spotify_sync::sync(&syncer, &db, &deezer, &lib, &id, true, |_| {}).await.unwrap();
    assert!(plan.changes_nothing() && plan.remote_calls == 0, "{plan:?}");

    remote.lock().unwrap().list.insert(0, ("u9".into(), "sChain".into()));
    syncer.add_to_playlist(&id, &["ah1".into(), "lo1".into()], true).await.unwrap();
    two_way::hide_placeholder(&db, &id, "sX").unwrap();
    let plan = spotify_sync::sync(&syncer, &db, &deezer, &lib, &id, true, |_| {}).await.unwrap();
    assert_eq!((plan.to_spotify.added, plan.to_spotify.removed, plan.to_navia.added, plan.navia_only), (1, 1, 1, 1), "{plan:?}");
    assert_eq!(ids(&remote), ["sChain", "sDreams", "sAfrica", "sTake"]);
    assert_eq!(playlist_songs(&db, &id), ["fm3", "fm1", "t1", "ah1", "lo1"]);

    let now = playlist_songs(&db, &id);
    syncer.remove_from_playlist(&id, &now, &[0, 1, 2], true).await.unwrap();
    let plan = spotify_sync::sync(&syncer, &db, &deezer, &lib, &id, true, |_| {}).await.unwrap();
    assert_eq!(plan.to_spotify.removed, 3, "{plan:?}");
    assert_eq!(ids(&remote), ["sTake"]);
    assert_eq!(playlist_songs(&db, &id), ["ah1", "lo1"]);
}

async fn imported(keep: Keep) -> (FakeServer, tempfile::TempDir, Library, Syncer, Remote, MockServer, Arc<SpotifyLibrary>, String) {
    let (server, dir, db, syncer) = library().await;
    let remote = held(&["sDreams", "sChain", "sX", "sTake"]);
    let sp = spotify(remote.clone()).await;
    let reader = Spotify::new(&sp.uri(), &sp.uri(), &sp.uri(), None).unwrap().with_account(Arc::new(account(&sp, &db)));
    let done = sources::import_whole(&syncer, &db, &no_deezer(), &reader, Service::Spotify, "sp1", None, keep, true, |_| {}).await.unwrap();
    let id = done.playlist_id.expect("imported");
    let lib = Arc::new(account(&sp, &db));
    (server, dir, db, syncer, remote, sp, lib, id)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_two_way_import_starts_from_what_it_imported() {
    let (_server, _dir, db, syncer, remote, _sp, lib, id) = imported(Keep::TwoWay).await;
    let deezer = no_deezer();
    assert_eq!(playlist_songs(&db, &id), ["fm1", "fm3", "ah1"]);
    assert_eq!(two_way::pair_state(&db, &id), Some(two_way::PairState { two_way: true }));
    assert!(matches!(&two_way::rows(&two_way::base(&db, &id), &playlist_songs(&db, &id))[2], two_way::Row::Missing(e) if e.title == "A Song Nobody Has"));

    let plan = spotify_sync::sync(&syncer, &db, &deezer, &lib, &id, true, |_| {}).await.unwrap();
    assert!(plan.changes_nothing(), "{plan:?}");

    syncer.remove_from_playlist(&id, &playlist_songs(&db, &id), &[1], true).await.unwrap();
    let plan = spotify_sync::sync(&syncer, &db, &deezer, &lib, &id, true, |_| {}).await.unwrap();
    assert_eq!((plan.to_spotify.removed, plan.to_navia.added), (1, 0), "{plan:?}");
    assert_eq!(ids(&remote), ["sDreams", "sX", "sTake"]);
    assert_eq!(playlist_songs(&db, &id), ["fm1", "ah1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_before_the_first_sync_still_reaches_spotify() {
    let (_server, _dir, db, syncer, remote, _sp, lib, id) = imported(Keep::TwoWay).await;
    syncer.remove_from_playlist(&id, &playlist_songs(&db, &id), &[1], true).await.unwrap();
    let first = spotify_sync::sync(&syncer, &db, &no_deezer(), &lib, &id, true, |_| {}).await.unwrap();
    assert_eq!((first.to_spotify.removed, first.to_navia.added), (1, 0), "the removal, not The Chain coming back: {first:?}");
    assert_eq!(ids(&remote), ["sDreams", "sX", "sTake"]);
    assert_eq!(playlist_songs(&db, &id), ["fm1", "ah1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_way_to_two_way_takes_spotifys_whole_list_back() {
    let (_server, _dir, db, syncer, remote, _sp, lib, id) = imported(Keep::Sync).await;
    let deezer = no_deezer();
    assert_eq!(playlist_songs(&db, &id), ["fm1", "fm3", "ah1"]);
    syncer.remove_from_playlist(&id, &playlist_songs(&db, &id), &[1], true).await.unwrap();
    syncer.add_to_playlist(&id, &["t1".into()], true).await.unwrap();

    two_way::set_two_way(&db, &id, true).unwrap();
    let plan = spotify_sync::sync(&syncer, &db, &deezer, &lib, &id, true, |_| {}).await.unwrap();
    assert_eq!((plan.to_navia.added, plan.to_spotify.added, plan.to_spotify.removed), (1, 1, 0), "{plan:?}");
    let now = playlist_songs(&db, &id);
    assert!(now.contains(&"fm3".to_string()) && now.contains(&"t1".to_string()), "The Chain back, Africa kept: {now:?}");
    assert!(ids(&remote).contains(&"sAfrica".to_string()), "Africa sent to Spotify");
    assert_eq!(ids(&remote).len(), 5);

    let at = playlist_songs(&db, &id).iter().position(|s| s == "fm3").unwrap();
    syncer.remove_from_playlist(&id, &playlist_songs(&db, &id), &[at], true).await.unwrap();
    spotify_sync::sync(&syncer, &db, &deezer, &lib, &id, true, |_| {}).await.unwrap();
    assert!(!ids(&remote).contains(&"sChain".to_string()));
}

#[derive(Default)]
struct Heard {
    playlists: AtomicUsize,
    liked: Mutex<Vec<Result<LikedReport, LikedError>>>,
}

impl LiveSink for Heard {
    fn playlist_synced(&self, _: &str, _: &Result<UpdateReport, UpdateError>) {
        self.playlists.fetch_add(1, Ordering::SeqCst);
    }
    fn liked_merged(&self, result: &Result<LikedReport, LikedError>) {
        self.liked.lock().unwrap().push(result.clone());
    }
    fn connected(&self, _: bool) {}
}

fn context(db: &Library, syncer: &Syncer, sp: &MockServer, lib: Arc<SpotifyLibrary>, sink: Arc<Heard>, dealer: String) -> LiveContext {
    let (uri, reader_lib) = (sp.uri(), lib.clone());
    LiveContext {
        db: db.clone(),
        syncer: syncer.clone(),
        deezer: Box::leak(Box::new(no_deezer())),
        lib,
        reader: Arc::new(move || Spotify::new(&uri, &uri, &uri, None).ok().map(|s| s.with_account(reader_lib.clone()))),
        form: true,
        sink,
        dealer: Dealer::Fixed(dealer),
    }
}

fn push_text(id: &str, new: u32, parent: u32, ops: &[u8]) -> String {
    let field = |f: u8, v: &[u8]| {
        let mut out = vec![(f << 3) | 2, v.len() as u8];
        out.extend_from_slice(v);
        out
    };
    let rev = |n: u32| {
        let mut r = n.to_be_bytes().to_vec();
        r.extend([9u8; 20]);
        r
    };
    let mut p = field(1, format!("spotify:playlist:{id}").as_bytes());
    p.extend(field(2, &rev(new)));
    p.extend(field(3, &rev(parent)));
    for k in ops {
        p.extend(field(4, &[0x08, *k]));
    }
    json!({"type": "message", "uri": format!("hm://playlist/v2/playlist/{id}"), "headers": {}, "payloads": [base64::engine::general_purpose::STANDARD.encode(p)]}).to_string()
}

async fn until(what: impl Fn() -> bool) -> bool {
    for _ in 0..100 {
        if what() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn pushes_sync_what_changed_and_skip_navias_own_edits() {
    let (_server, _dir, db, syncer, remote, sp, lib, id) = imported(Keep::TwoWay).await;
    let heard = Arc::new(Heard::default());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dealer = format!("ws://{}/", listener.local_addr().unwrap());
    let (send, mut outbox) = tokio::sync::mpsc::unbounded_channel::<String>();
    let connected = Arc::new(AtomicUsize::new(0));
    let opened = connected.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        ws.send(Message::text(json!({"type": "message", "uri": "hm://pusher/v1/connections/abc", "headers": {"Spotify-Connection-Id": "abc"}}).to_string())).await.unwrap();
        opened.fetch_add(1, Ordering::SeqCst);
        loop {
            tokio::select! {
                out = outbox.recv() => match out {
                    Some(text) => ws.send(Message::text(text)).await.unwrap(),
                    None => return,
                },
                incoming = ws.next() => if let Some(Ok(Message::Text(t))) = incoming {
                    if t.contains("ping") {
                        let _ = ws.send(Message::text(r#"{"type":"pong"}"#)).await;
                    }
                },
            }
        }
    });

    let cx = context(&db, &syncer, &sp, lib, heard.clone(), dealer);
    syncer.remove_from_playlist(&id, &playlist_songs(&db, &id), &[1], true).await.unwrap();
    live::sync_playlist(&cx, &id).await.unwrap();
    let kept = remote.lock().unwrap().revision;
    assert_eq!(sources::revision(&db, &id), Some(kept));
    assert_eq!(ids(&remote), ["sDreams", "sX", "sTake"]);
    let before = heard.playlists.load(Ordering::SeqCst);

    let handle = live::spawn(&tokio::runtime::Handle::current(), cx.clone());
    assert!(until(|| connected.load(Ordering::SeqCst) == 1).await, "socket opened");
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(heard.playlists.load(Ordering::SeqCst), before, "nothing moved since the last sync");

    send.send(push_text("sp1", kept, kept - 1, &[3])).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(heard.playlists.load(Ordering::SeqCst), before);

    remote.lock().unwrap().revision = kept + 1;
    send.send(push_text("sp1", kept + 1, kept, &[6])).unwrap();
    assert!(until(|| sources::revision(&db, &id) == Some(kept + 1)).await);
    assert_eq!(heard.playlists.load(Ordering::SeqCst), before);

    {
        let mut h = remote.lock().unwrap();
        h.list.insert(0, ("u50".into(), "sChain".into()));
        h.revision = kept + 2;
    }
    send.send(push_text("sp1", kept + 2, kept + 1, &[2])).unwrap();
    assert!(until(|| playlist_songs(&db, &id).first().map(String::as_str) == Some("fm3")).await, "The Chain arrived: {:?}", playlist_songs(&db, &id));
    assert_eq!(heard.playlists.load(Ordering::SeqCst), before + 1);
    assert_eq!(sources::revision(&db, &id), Some(kept + 2));
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn liked_songs_merge_with_the_favorites() {
    let (server, _dir, db, syncer) = library().await;
    server.state.lock().unwrap().starred_songs = Some(vec!["ah1".into()]);
    let remote = held(&[]);
    remote.lock().unwrap().likes = vec!["sDreams".into(), "sX".into()];
    let sp = spotify(remote.clone()).await;
    let lib = account(&sp, &db);
    let deezer = no_deezer();
    let stars = || {
        let mut s = server.state.lock().unwrap().starred_songs.clone().unwrap();
        s.sort();
        s
    };
    let likes = || remote.lock().unwrap().likes.clone();

    assert_eq!(liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Full).await, Err(LikedError::Off));

    let once = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Once).await.unwrap();
    assert_eq!((once.starred, once.not_in_library, once.liked), (1, 1, 0), "{once:?}");
    assert_eq!(stars(), ["ah1", "fm1"]);
    assert!(liked_sync::agreed(&db).is_empty(), "once keeps nothing");

    liked_sync::set_mode(&db, LikedMode::TwoWay).unwrap();
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Full).await.unwrap();
    assert_eq!((r.starred, r.liked, r.unstarred, r.unliked), (0, 1, 0, 0), "{r:?}");
    assert_eq!(likes(), ["sTake", "sDreams", "sX"]);

    server.state.lock().unwrap().starred_songs.as_mut().unwrap().retain(|s| s != "fm1");
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Local).await.unwrap();
    assert_eq!(r.unliked, 1, "{r:?}");
    assert_eq!(likes(), ["sTake", "sX"]);

    remote.lock().unwrap().likes.insert(0, "sChain".into());
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Pushed(vec![("sChain".into(), false)])).await.unwrap();
    assert_eq!(r.starred, 1, "{r:?}");
    assert_eq!(stars(), ["ah1", "fm3"]);

    remote.lock().unwrap().likes.retain(|l| l != "sTake");
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Pushed(vec![("sTake".into(), true)])).await.unwrap();
    assert_eq!(r.unstarred, 1, "{r:?}");
    assert_eq!(stars(), ["fm3"]);

    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Pushed(vec![("sDreams".into(), true)])).await.unwrap();
    assert_eq!(r, LikedReport::default());

    liked_sync::set_mode(&db, LikedMode::Sync).unwrap();
    remote.lock().unwrap().likes.retain(|l| l != "sChain");
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Full).await.unwrap();
    assert_eq!((r.unstarred, r.unliked, r.liked), (0, 0, 0), "{r:?}");
    assert_eq!(stars(), ["fm3"]);
}

/// four favorites paired with four likes, merged two-way.
async fn two_way_likes() -> (FakeServer, tempfile::TempDir, Library, Syncer, Remote, MockServer, SpotifyLibrary) {
    let (server, dir, db, syncer) = library().await;
    server.state.lock().unwrap().starred_songs = Some(vec!["fm1".into(), "fm3".into(), "t1".into(), "ah1".into()]);
    let remote = held(&[]);
    remote.lock().unwrap().likes = vec!["sDreams".into(), "sChain".into(), "sAfrica".into(), "sTake".into()];
    let sp = spotify(remote.clone()).await;
    let lib = account(&sp, &db);
    liked_sync::set_mode(&db, LikedMode::TwoWay).unwrap();
    let r = liked_sync::merge(&syncer, &db, &no_deezer(), &lib, Pass::Full).await.unwrap();
    assert_eq!((r.starred, r.liked, r.unliked), (0, 0, 0), "{r:?}");
    assert_eq!(liked_sync::agreed(&db).iter().filter(|(r, s)| r.is_some() && s.is_some()).count(), 4);
    (server, dir, db, syncer, remote, sp, lib)
}

#[tokio::test(flavor = "multi_thread")]
async fn favorites_missing_here_never_unlike_on_spotify() {
    let (server, _dir, db, syncer, remote, _sp, lib) = two_way_likes().await;
    let deezer = no_deezer();
    let likes = || remote.lock().unwrap().likes.clone();
    let all = ["sDreams", "sChain", "sAfrica", "sTake"];

    // the server answers with no favorites at all (another account, a bad answer).
    let kept = server.state.lock().unwrap().starred_songs.replace(Vec::new()).unwrap();
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Local).await.unwrap();
    assert_eq!(r.unliked, 0, "{r:?}");
    assert_eq!(likes(), all);
    server.state.lock().unwrap().starred_songs = Some(kept);
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Full).await.unwrap();
    assert_eq!(r.unliked, 0, "favorites back, nothing to send: {r:?}");
    assert_eq!(likes(), all);

    // two favorites leave the library, as after a resync that hasn't refilled them yet.
    server.state.lock().unwrap().songs.retain(|s| s.id != "fm1" && s.id != "fm3");
    server.state.lock().unwrap().last_scan = Some("2026-02-01T00:00:00Z".into());
    syncer.full_sync(&|_| {}).await.unwrap();
    assert!(db.song("fm1").unwrap().is_none());
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Full).await.unwrap();
    assert_eq!(r.unliked, 0, "{r:?}");
    assert_eq!(likes(), all);

    // a real unstar here unlikes that one song.
    syncer.set_songs_starred(&["t1".to_string()], false).await.unwrap();
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Local).await.unwrap();
    assert_eq!(r.unliked, 1, "{r:?}");
    assert_eq!(likes(), ["sDreams", "sChain", "sTake"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_short_likes_read_unstars_nothing() {
    let (server, _dir, db, syncer, remote, _sp, lib) = two_way_likes().await;
    let deezer = no_deezer();
    let stars = || server.state.lock().unwrap().starred_songs.clone().unwrap().len();

    // an empty page before the total is reached.
    remote.lock().unwrap().likes_served = Some(2);
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Full).await.unwrap();
    assert_eq!(r.unstarred, 0, "{r:?}");
    // no total reported.
    remote.lock().unwrap().likes_total_missing = true;
    let r = liked_sync::merge(&syncer, &db, &deezer, &lib, Pass::Full).await.unwrap();
    assert_eq!(r.unstarred, 0, "{r:?}");
    assert_eq!(stars(), 4);
    assert_eq!(liked_sync::agreed(&db).iter().filter(|(r, s)| r.is_some() && s.is_some()).count(), 4);
}

struct Refusing;
impl wiremock::Respond for Refusing {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({"subsonic-response": {"status": "failed", "version": "1.16.1", "error": {"code": 40, "message": "Wrong username or password"}}}))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unsure_library_sends_nothing_and_the_unlike_waits() {
    let (server, dir, db, syncer, remote, _sp, lib) = two_way_likes().await;
    let deezer = no_deezer();
    let likes = || remote.lock().unwrap().likes.clone();
    let all = ["sDreams", "sChain", "sAfrica", "sTake"];
    syncer.set_songs_starred(&["t1".to_string()], false).await.unwrap();

    let refusing = MockServer::start().await;
    Mock::given(path_regex(r"^/rest/.*$")).respond_with(Refusing).mount(&refusing).await;
    let stale = navia_core::client::Client::new(navia_core::client::ClientConfig::new(refusing.uri(), navia_core::client::Credentials::new("u", "old"))).unwrap();
    let refused = Syncer::new(stale.clone(), db.clone(), SyncOptions::default());
    assert!(liked_sync::merge(&refused, &db, &deezer, &lib, Pass::Local).await.is_err());
    assert!(stale.login_refused());
    assert_eq!(likes(), all);

    // reopened, the library hasn't matched the server yet.
    let reopened = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    let fresh = Syncer::new(server.client(), reopened.clone(), SyncOptions::default());
    let r = liked_sync::merge(&fresh, &reopened, &deezer, &lib, Pass::Local).await.unwrap();
    assert_eq!(r.unliked, 0, "{r:?}");
    assert_eq!(likes(), all);

    fresh.refresh(false, &|_| {}).await.unwrap();
    let r = liked_sync::merge(&fresh, &reopened, &deezer, &lib, Pass::Local).await.unwrap();
    assert_eq!(r.unliked, 1, "{r:?}");
    assert_eq!(likes(), ["sDreams", "sChain", "sTake"]);
}
