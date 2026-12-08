//! keeping imported playlists and Liked Songs in sync while Navia is open. signed in to Spotify,
//! one push socket brings each change to a synced playlist or to Liked Songs moments after it
//! happens, a revision check at launch and after a dropped socket catches up on what was missed,
//! and while the socket can't connect that check repeats every [`FALLBACK_EVERY`]. playlists with
//! no push (Deezer, or Spotify while signed out) refresh when the apps ask, at launch and when the
//! window comes to the front, at most once in [`LINKED_EVERY`]. every sync goes through
//! [`sync_playlist`], which keeps the revision the playlist reflects, so a push of an edit Navia
//! sent itself costs nothing.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::liked_sync::{self, LikedError, LikedMode, LikedReport, Pass};
use super::spotify_library::{LibraryError, SpotifyLibrary};
use super::sync::{self, SourceInfo, UpdateError, UpdateReport};
use super::{Service, Spotify, auto_sync};
use crate::deezer::{Deezer, automatic};
use crate::library::Library;
use crate::library::sync::Syncer;

pub const APRESOLVE: &str = "https://apresolve.spotify.com/?type=dealer-g2";
/// used when apresolve doesn't answer.
const DEALER_FALLBACK: &str = "dealer.g2.spotify.com:443";
const PING_EVERY: Duration = Duration::from_secs(30);
/// a socket that heard nothing (not even a pong) this long is gone.
const SILENT_FOR: Duration = Duration::from_secs(75);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// a socket is replaced by a new one with a fresh token this long after it opened, before the
/// token runs out, the new one opens first, so no push is missed.
const RENEW_AFTER: Duration = Duration::from_secs(50 * 60);
const BACKOFF_MIN: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(300);
/// while the socket can't connect, the revision check runs this often.
pub const FALLBACK_EVERY: Duration = Duration::from_secs(5 * 60);
/// a new socket gets no pushes for about this long after it opens (measured: changes 0.3 and 1.5 s
/// after connecting never came, from 3 s on all did), so the catch-up that covers it runs after.
const WARM_UP: Duration = Duration::from_secs(5);
/// pushes for one playlist within this time sync once.
const PUSH_SETTLE: Duration = Duration::from_secs(2);
/// a playlist with no push is read again at most this often when the apps ask.
pub const LINKED_EVERY: Duration = Duration::from_secs(10 * 60);
/// how long a signed-out loop waits before looking again, if nothing wakes it.
const SIGNED_OUT_WAIT: Duration = Duration::from_secs(60);
/// how often the push looks at the offline switch, which has no wake of its own.
const OFFLINE_CHECK: Duration = Duration::from_secs(2);

/// what hears the syncs that ran on their own.
pub trait LiveSink: Send + Sync {
    fn playlist_synced(&self, playlist_id: &str, result: &Result<UpdateReport, UpdateError>);
    fn liked_merged(&self, result: &Result<LikedReport, LikedError>);
    /// the push socket opened or closed.
    fn connected(&self, on: bool);
}

/// what a sync needs, shared by the push task and the apps' own calls.
#[derive(Clone)]
pub struct LiveContext {
    pub db: Library,
    pub syncer: Syncer,
    pub deezer: &'static Deezer,
    pub lib: Arc<SpotifyLibrary>,
    /// a reader for one sync (reading through the account when signed in).
    pub reader: Arc<dyn Fn() -> Option<Spotify> + Send + Sync>,
    pub form: bool,
    pub sink: Arc<dyn LiveSink>,
    /// apresolve, or a fixed `ws://host/` socket address in tests.
    pub dealer: Dealer,
}

#[derive(Clone, Debug)]
pub enum Dealer {
    Resolve(String),
    Fixed(String),
}

/// each account's own, keyed by [`account_key`]: a switch never carries one account's state to another.
#[derive(Default)]
struct State {
    /// one sync of a playlist at a time, from the revision read before it to the one stored after.
    locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// when each playlist with no push was last read.
    linked: HashMap<String, Instant>,
    /// likes pushed and not merged yet.
    likes: HashMap<String, Vec<(String, bool)>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

/// the account's library file, with `id` after it when given.
fn account_key(cx: &LiveContext, id: &str) -> String {
    format!("{}\n{id}", cx.db.path().display())
}

fn lock_of(cx: &LiveContext, playlist_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    STATE.lock().unwrap().locks.entry(account_key(cx, playlist_id)).or_default().clone()
}

fn pushable(cx: &LiveContext, info: &SourceInfo) -> bool {
    info.service == Service::Spotify && cx.lib.signed_in()
}

/// syncs one imported playlist (one way or both) and keeps the revision it now reflects.
pub async fn sync_playlist(cx: &LiveContext, playlist_id: &str) -> Result<UpdateReport, UpdateError> {
    let lock = lock_of(cx, playlist_id);
    let _held = lock.lock().await;
    sync_locked(cx, playlist_id).await
}

async fn sync_locked(cx: &LiveContext, playlist_id: &str) -> Result<UpdateReport, UpdateError> {
    let info = sync::source_info(&cx.db, playlist_id).ok_or(UpdateError::NotImported)?;
    let before = if pushable(cx, &info) { cx.lib.revision(&info.source_id).await.ok() } else { None };
    let reader = (cx.reader)().ok_or(UpdateError::SignedOut)?;
    let result = sync::update(&cx.syncer, &cx.db, cx.deezer, &reader, playlist_id, cx.form, |_| {}).await;
    if let (Ok(report), Some(before)) = (&result, before) {
        // only edits Navia sent since: the newest revision, anyone else's edit too: the one read
        // before, so the next push or check reads it.
        let kept = match report.remote_calls {
            0 => before,
            n => match cx.lib.revision(&info.source_id).await {
                Ok(after) if after == before.wrapping_add(n as u32) => after,
                _ => before,
            },
        };
        let _ = sync::set_revision(&cx.db, playlist_id, Some(kept));
    }
    cx.sink.playlist_synced(playlist_id, &result);
    result
}

/// after an edit here: the sync a few seconds after the last edit of a burst, for a two-way
/// playlist. `None` when it wasn't one, or a later edit took over.
pub async fn after_edit(cx: &LiveContext, playlist_id: &str) -> Option<Result<UpdateReport, UpdateError>> {
    if !cx.lib.signed_in() || !auto_sync::two_way(&cx.db, playlist_id) || !auto_sync::settle_after_edit(playlist_id).await {
        return None;
    }
    Some(automatic(sync_playlist(cx, playlist_id)).await)
}

/// after the favorites changed here: with Liked Songs two-way, the merge a few seconds after the
/// last change of a burst.
pub async fn after_favorite(cx: &LiveContext) -> Option<Result<LikedReport, LikedError>> {
    if !cx.lib.signed_in() || liked_sync::mode(&cx.db) != LikedMode::TwoWay || !auto_sync::settle_after_edit(liked_sync::LOCK).await {
        return None;
    }
    Some(automatic(merge_liked(cx, Pass::Local)).await)
}

pub async fn merge_liked(cx: &LiveContext, pass: Pass) -> Result<LikedReport, LikedError> {
    let result = liked_sync::merge(&cx.syncer, &cx.db, cx.deezer, &cx.lib, pass).await;
    cx.sink.liked_merged(&result);
    result
}

/// synced playlists with no push (Deezer, or Spotify while signed out), each at most once in
/// [`LINKED_EVERY`]: for launch and the window coming to the front.
pub async fn refresh_linked(cx: &LiveContext) {
    for info in sync::synced(&cx.db) {
        if pushable(cx, &info) || (info.service == Service::Spotify && info.source_id == super::spotify::LIKED_SONGS) {
            continue;
        }
        let due = {
            let mut s = STATE.lock().unwrap();
            let key = account_key(cx, &info.playlist_id);
            let due = s.linked.get(&key).is_none_or(|at| at.elapsed() >= LINKED_EVERY);
            if due {
                s.linked.insert(key, Instant::now());
            }
            due
        };
        if due {
            let _ = automatic(sync_playlist(cx, &info.playlist_id)).await;
        }
    }
}

/// the synced Spotify playlists whose revision moved since they last synced, and Liked Songs: at
/// launch, after a dropped socket, and as the fallback while it can't connect.
pub async fn catch_up(cx: &LiveContext) -> Result<(), LibraryError> {
    if cx.lib.offline() {
        return Ok(());
    }
    automatic(catch_up_now(cx)).await
}

async fn catch_up_now(cx: &LiveContext) -> Result<(), LibraryError> {
    for info in sync::synced(&cx.db).into_iter().filter(|i| pushable(cx, i) && i.source_id != super::spotify::LIKED_SONGS) {
        let lock = lock_of(cx, &info.playlist_id);
        let _held = lock.lock().await;
        let now = match cx.lib.revision(&info.source_id).await {
            Ok(r) => Some(r),
            Err(e @ (LibraryError::Busy { .. } | LibraryError::SignedOut)) => return Err(e),
            Err(_) => None,
        };
        if now.is_none() || now != sync::revision(&cx.db, &info.playlist_id) {
            let _ = sync_locked(cx, &info.playlist_id).await;
        }
    }
    if liked_sync::mode(&cx.db) != LikedMode::Off {
        if let Err(LikedError::Spotify(e @ (LibraryError::Busy { .. } | LibraryError::SignedOut))) = merge_liked(cx, Pass::Full).await {
            return Err(e);
        }
    }
    Ok(())
}

/// one playlist push, read from its protobuf: the revision counters and each op's kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaylistPush {
    pub new_revision: Option<u32>,
    pub parent_revision: Option<u32>,
    /// 2 add, 3 remove, 4 move, 5 item attributes, 6 list attributes.
    pub ops: Vec<u64>,
}

fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let (mut n, mut shift) = (0u64, 0);
    loop {
        let c = *b.get(*i)?;
        *i += 1;
        n |= u64::from(c & 0x7f) << shift;
        if c < 0x80 {
            return Some(n);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

/// (field, varint value or bytes) of one protobuf message, `None` if it doesn't parse.
fn fields(b: &[u8]) -> Option<Vec<(u64, Result<u64, &[u8]>)>> {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let key = varint(b, &mut i)?;
        let value = match key & 7 {
            0 => Ok(varint(b, &mut i)?),
            1 => {
                i += 8;
                Ok(0)
            }
            2 => {
                let len = varint(b, &mut i)? as usize;
                let v = b.get(i..i.checked_add(len)?)?;
                i += len;
                Err(v)
            }
            5 => {
                i += 4;
                Ok(0)
            }
            _ => return None,
        };
        out.push((key >> 3, value));
    }
    (i == b.len()).then_some(out)
}

fn counter(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

pub fn playlist_push(payload: &[u8]) -> Option<PlaylistPush> {
    let mut push = PlaylistPush::default();
    for (field, value) in fields(payload)? {
        match (field, value) {
            (2, Err(b)) => push.new_revision = counter(b),
            (3, Err(b)) => push.parent_revision = counter(b),
            (4, Err(op)) => push.ops.extend(fields(op)?.into_iter().find_map(|(f, v)| (f == 1).then_some(v.ok()).flatten())),
            _ => {}
        }
    }
    Some(push)
}

/// what the push changed, against the revision the playlist reflects.
#[derive(Debug, PartialEq, Eq)]
enum Pushed {
    /// already here (often Navia's own edit coming back).
    Known,
    /// changes nothing Navia keeps (a rename, for a one-way playlist also removals and moves):
    /// the new revision is kept with no read.
    Nothing(u32),
    Read,
}

fn judge(push: &PlaylistPush, kept: Option<u32>, two_way: bool) -> Pushed {
    match (push.new_revision, kept) {
        (Some(new), Some(kept)) if new <= kept => Pushed::Known,
        (Some(new), Some(kept)) if push.parent_revision == Some(kept) && !push.ops.is_empty() && push.ops.iter().all(|k| *k == 6 || (!two_way && matches!(k, 3 | 4 | 5))) => Pushed::Nothing(new),
        _ => Pushed::Read,
    }
}

async fn on_playlist_push(cx: LiveContext, playlist_id: String, push: PlaylistPush) {
    if !auto_sync::settle(&format!("push:{playlist_id}"), PUSH_SETTLE).await {
        return;
    }
    let lock = lock_of(&cx, &playlist_id);
    let _held = lock.lock().await;
    match judge(&push, sync::revision(&cx.db, &playlist_id), auto_sync::two_way(&cx.db, &playlist_id)) {
        Pushed::Known => {}
        Pushed::Nothing(new) => {
            let _ = sync::set_revision(&cx.db, &playlist_id, Some(new));
        }
        Pushed::Read => {
            let _ = sync_locked(&cx, &playlist_id).await;
        }
    }
}

async fn on_likes_push(cx: LiveContext, changes: Vec<(String, bool)>) {
    let key = account_key(&cx, "");
    STATE.lock().unwrap().likes.entry(key.clone()).or_default().extend(changes);
    if !auto_sync::settle("push:liked", PUSH_SETTLE).await {
        return;
    }
    let changes = STATE.lock().unwrap().likes.remove(&key).unwrap_or_default();
    if !changes.is_empty() && liked_sync::mode(&cx.db) != LikedMode::Off {
        let _ = merge_liked(&cx, Pass::Pushed(changes)).await;
    }
}

/// a dealer message: a synced playlist's push, or a likes change, handed to its own task.
fn on_message(cx: &LiveContext, text: &str) {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return };
    if m.get("type").and_then(Value::as_str) != Some("message") {
        return;
    }
    let uri = m.get("uri").and_then(Value::as_str).unwrap_or_default();
    let payloads: Vec<&str> = m.get("payloads").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    if let Some(id) = uri.strip_prefix("hm://playlist/v2/playlist/").filter(|id| !id.contains('/')) {
        let Some(info) = sync::imported_from(&cx.db, Service::Spotify, id).filter(|i| i.sync) else { return };
        let push = payloads.first().and_then(|p| base64::engine::general_purpose::STANDARD.decode(p).ok()).and_then(|b| playlist_push(&b)).unwrap_or_default();
        tokio::spawn(automatic(on_playlist_push(cx.clone(), info.playlist_id, push)));
    } else if uri.starts_with("hm://collection/collection/") && uri.ends_with("/json") {
        let changes: Vec<(String, bool)> = payloads.iter().flat_map(|p| liked_sync::pushed_changes(p)).collect();
        if !changes.is_empty() {
            tokio::spawn(automatic(on_likes_push(cx.clone(), changes)));
        }
    }
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn dealer_hosts(cx: &LiveContext) -> Vec<String> {
    match &cx.dealer {
        Dealer::Fixed(url) => vec![url.clone()],
        Dealer::Resolve(apresolve) => {
            let answer = async { reqwest::Client::new().get(apresolve).timeout(CONNECT_TIMEOUT).send().await.ok()?.json::<Value>().await.ok() }.await;
            let mut hosts: Vec<String> = answer.as_ref().and_then(|v| v.get("dealer-g2")).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(|h| format!("wss://{}/", h.trim_end_matches(":443"))).collect();
            hosts.push(format!("wss://{}/", DEALER_FALLBACK.trim_end_matches(":443")));
            hosts
        }
    }
}

fn tls() -> Option<Arc<rustls::ClientConfig>> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().ok()?.with_platform_verifier().ok()?.with_no_client_auth();
    Some(Arc::new(config))
}

/// a socket that said hello, errors never carry the address, which holds the token.
async fn connect(cx: &LiveContext) -> Result<Socket, LibraryError> {
    let token = cx.lib.access_token().await?;
    for host in dealer_hosts(cx).await.into_iter().take(3) {
        let Ok(mut url) = url::Url::parse(&host) else { continue };
        url.query_pairs_mut().append_pair("access_token", &token);
        let Ok(mut request) = url.as_str().into_client_request() else { continue };
        if let Ok(origin) = "https://open.spotify.com".parse() {
            request.headers_mut().insert("Origin", origin);
        }
        if let Ok(agent) = super::spotify_library::WEB_PLAYER_AGENT.parse() {
            request.headers_mut().insert("User-Agent", agent);
        }
        let connector = if url.scheme() == "wss" { tls().map(tokio_tungstenite::Connector::Rustls) } else { Some(tokio_tungstenite::Connector::Plain) };
        let connect = tokio_tungstenite::connect_async_tls_with_config(request, None, false, connector);
        match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
            Ok(Ok((mut ws, _))) => {
                // the first message names the connection, anything else isn't the dealer.
                if let Ok(Some(Ok(Message::Text(text)))) = tokio::time::timeout(CONNECT_TIMEOUT, ws.next()).await
                    && text.contains("hm://pusher/v1/connections/")
                {
                    return Ok(ws);
                }
            }
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(r))) if r.status().as_u16() == 401 => {
                cx.lib.forget_access().await;
                return Err(LibraryError::Refused(401));
            }
            _ => {}
        }
        tracing::debug!("spotify push: no socket at one dealer host");
    }
    Err(LibraryError::Connection("no push socket".into()))
}

/// how a socket's session ended.
enum End {
    /// it dropped or went quiet: catch up once a new one is open.
    Dropped,
    SignedOut,
    Stopped,
}

async fn session(cx: &LiveContext, mut ws: Socket, stop: &Notify) -> End {
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut heard = Instant::now();
    let mut renew_at = tokio::time::Instant::now() + RENEW_AFTER;
    let mut offline_check = tokio::time::interval(OFFLINE_CHECK);
    loop {
        tokio::select! {
            _ = stop.notified() => {
                let _ = ws.close(None).await;
                return End::Stopped;
            }
            _ = offline_check.tick() => {
                if cx.lib.offline() {
                    let _ = ws.close(None).await;
                    return End::Dropped;
                }
            }
            msg = ws.next() => match msg {
                Some(Ok(Message::Text(text))) => {
                    heard = Instant::now();
                    on_message(cx, &text);
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return End::Dropped,
                Some(Ok(_)) => heard = Instant::now(),
            },
            _ = ping.tick() => {
                if !cx.lib.signed_in() {
                    let _ = ws.close(None).await;
                    return End::SignedOut;
                }
                if heard.elapsed() > SILENT_FOR || ws.send(Message::text(r#"{"type":"ping"}"#)).await.is_err() {
                    return End::Dropped;
                }
            }
            _ = tokio::time::sleep_until(renew_at) => {
                match connect(cx).await {
                    Ok(fresh) => {
                        let _ = ws.close(None).await;
                        ws = fresh;
                        heard = Instant::now();
                        renew_at = tokio::time::Instant::now() + RENEW_AFTER;
                        catch_up_after_warm_up(cx);
                    }
                    Err(_) => renew_at = tokio::time::Instant::now() + PING_EVERY,
                }
            }
        }
    }
}

/// the catch-up for a socket that just opened, once it gets pushes.
fn catch_up_after_warm_up(cx: &LiveContext) {
    let cx = cx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(WARM_UP).await;
        let _ = catch_up(&cx).await;
    });
}

/// the push task while Navia is open, `wake` after a sign-in, `stop` at quit.
pub struct LiveHandle {
    pub wake: Arc<Notify>,
    stop: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl LiveHandle {
    pub fn stop(&self) {
        self.stop.notify_one();
        self.task.abort();
    }
}

pub fn spawn(rt: &tokio::runtime::Handle, cx: LiveContext) -> LiveHandle {
    let (wake, stop) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let task = rt.spawn(run(cx, wake.clone(), stop.clone()));
    LiveHandle { wake, stop, task }
}

async fn run(cx: LiveContext, wake: Arc<Notify>, stop: Arc<Notify>) {
    let mut backoff = BACKOFF_MIN;
    let mut checked: Option<Instant> = None;
    loop {
        if cx.lib.offline() {
            cx.sink.connected(false);
            tokio::select! {
                _ = stop.notified() => return,
                _ = tokio::time::sleep(OFFLINE_CHECK) => {}
            }
            continue;
        }
        if !cx.lib.signed_in() {
            cx.sink.connected(false);
            tokio::select! {
                _ = wake.notified() => {}
                _ = stop.notified() => return,
                _ = tokio::time::sleep(SIGNED_OUT_WAIT) => {}
            }
            continue;
        }
        match connect(&cx).await {
            Ok(ws) => {
                backoff = BACKOFF_MIN;
                cx.sink.connected(true);
                // every new socket missed what changed while there was none, and its own first seconds.
                catch_up_after_warm_up(&cx);
                checked = Some(Instant::now());
                let end = session(&cx, ws, &stop).await;
                cx.sink.connected(false);
                if let End::Stopped = end {
                    return;
                }
            }
            Err(e) => {
                if checked.is_none_or(|at| at.elapsed() >= FALLBACK_EVERY) {
                    checked = Some(Instant::now());
                    match catch_up(&cx).await {
                        Ok(()) => {}
                        Err(LibraryError::Busy { retry_at_ms }) => backoff = backoff.max(Duration::from_millis((retry_at_ms - crate::engine::playlog::now_ms()).max(0) as u64)),
                        Err(_) => {}
                    }
                }
                if let LibraryError::Busy { retry_at_ms } = e {
                    backoff = backoff.max(Duration::from_millis((retry_at_ms - crate::engine::playlog::now_ms()).max(0) as u64));
                }
                tokio::select! {
                    _ = stop.notified() => return,
                    _ = wake.notified() => {}
                    _ = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(field: u64, v: &[u8]) -> Vec<u8> {
        let mut out = vec![((field << 3) | 2) as u8, v.len() as u8];
        out.extend_from_slice(v);
        out
    }

    fn revision(n: u32) -> Vec<u8> {
        let mut r = n.to_be_bytes().to_vec();
        r.extend([7u8; 20]);
        r
    }

    fn op(kind: u8) -> Vec<u8> {
        bytes(4, &[0x08, kind])
    }

    #[test]
    fn a_push_gives_its_revisions_and_ops() {
        let mut p = bytes(1, b"spotify:playlist:abc");
        p.extend(bytes(2, &revision(5)));
        p.extend(bytes(3, &revision(4)));
        p.extend(op(2));
        p.extend(op(3));
        p.extend([0x48, 0x01]);
        assert_eq!(playlist_push(&p), Some(PlaylistPush { new_revision: Some(5), parent_revision: Some(4), ops: vec![2, 3] }));
        assert_eq!(playlist_push(&[0x0a, 0x09]), None);
    }

    #[test]
    fn pushes_are_read_only_when_they_change_something() {
        let push = |new, parent, ops: &[u64]| PlaylistPush { new_revision: Some(new), parent_revision: Some(parent), ops: ops.to_vec() };
        assert_eq!(judge(&push(5, 4, &[2]), Some(5), true), Pushed::Known, "Navia's own edit coming back");
        assert_eq!(judge(&push(5, 4, &[6]), Some(4), true), Pushed::Nothing(5), "a rename");
        assert_eq!(judge(&push(5, 4, &[3]), Some(4), false), Pushed::Nothing(5), "one way keeps removed songs");
        assert_eq!(judge(&push(5, 4, &[3]), Some(4), true), Pushed::Read);
        assert_eq!(judge(&push(6, 5, &[6]), Some(4), true), Pushed::Read, "a push was missed");
        assert_eq!(judge(&push(5, 4, &[2]), None, false), Pushed::Read);
        assert_eq!(judge(&PlaylistPush { new_revision: Some(9), ..Default::default() }, Some(4), false), Pushed::Read, "no ops: a followed playlist");
    }
}
