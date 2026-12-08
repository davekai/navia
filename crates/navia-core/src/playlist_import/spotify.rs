//! public Spotify playlists, read without a login. the embed page Spotify serves for any public
//! playlist has its name, owner, first 100 tracks and an anonymous token in its `__NEXT_DATA__`
//! state. with that token the whole list is paged, first through the web player's own query
//! (`fetchPlaylist`: albums, no ISRCs), then through the Web API (albums and ISRCs, but its shared
//! quota is often spent). a route that answers "too many requests" is skipped until its
//! Retry-After passes, remembered in the library's cache with the query's current hash, when every
//! route fails the embed's tracks are used and the result says why it's short. the token lives
//! only in memory, for one import, and is never logged.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::{ImportError, Service, Shortfall, SourcePlaylist, SourceTrack};
use crate::client::user_agent;
use crate::deezer::{store, stored};
use crate::library::Library;

pub const SPOTIFY_WEB: &str = "https://open.spotify.com";
pub const SPOTIFY_API: &str = "https://api.spotify.com";
pub const SPOTIFY_PARTNER: &str = "https://api-partner.spotify.com";
/// the source id that stands for the signed-in account's Liked Songs.
pub const LIKED_SONGS: &str = "liked";
const TIMEOUT: Duration = Duration::from_secs(10);
const STATE_START: &str = "<script id=\"__NEXT_DATA__\" type=\"application/json\">";
/// items asked for per page.
const PAGE: usize = 100;
/// pages read at most (10,000 songs).
const PAGES: usize = 100;
/// between two pages.
const PACE: Duration = Duration::from_millis(250);
/// a token this close to expiring is fetched again.
const TOKEN_MARGIN: Duration = Duration::from_secs(60);
/// the longest a "too many requests" keeps a route skipped.
const LIMIT_MAX_MS: i64 = 86_400_000;
const ITEM_FIELDS: &str = "items(track(id,name,duration_ms,type,is_local,artists(name),album(id,name),external_ids(isrc))),total,next";
/// the web player's persisted query for a playlist page, as of its bundle in November 2026, the
/// current one is read from the bundle when this one is refused.
const FETCH_PLAYLIST_HASH: &str = "21ea11a6ac75a5f3e01fd365d29c18e0a4a8b7dc09f89bbb5d73910190c6acaf";
const HASH_KEY: &str = "spotify:query:fetchPlaylist";
const ROUTE_PREFIX: &str = "spotify:route:";

/// the embed page's anonymous token, Debug never shows it.
struct Token {
    value: String,
    good_until: Instant,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

/// one import's reader, dropped with it, token and all.
pub struct Spotify {
    web: String,
    api: String,
    partner: String,
    http: reqwest::Client,
    token: Mutex<Option<Token>>,
    db: Option<Library>,
    /// the signed-in account, which also reads private playlists and Liked Songs.
    account: Option<std::sync::Arc<super::spotify_library::SpotifyLibrary>>,
}

impl std::fmt::Debug for Spotify {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Spotify").field("web", &self.web).field("api", &self.api).field("partner", &self.partner).finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// the web player's `fetchPlaylist` query.
    Player,
    WebApi,
}

impl Route {
    fn key(self) -> String {
        format!("{ROUTE_PREFIX}{}", match self {
            Route::Player => "player",
            Route::WebApi => "web_api",
        })
    }
}

/// why a route stopped, any of them falls through to the next.
#[derive(Debug, PartialEq)]
enum Stop {
    /// "too many requests", until then (Unix ms) when it said.
    Limited(Option<i64>),
    Refused(u16),
    NoToken,
    /// the persisted query's hash is no longer known.
    StaleQuery,
    Shape(String),
    Connection,
}

/// what a route read: tracks, items seen (episodes and local files count but aren't tracks), the total.
struct Read {
    tracks: Vec<SourceTrack>,
    seen: u32,
    total: u32,
    description: Option<String>,
    pictures: Pictures,
}

/// the playlist's largest image and its owner's picture, as links.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pictures {
    pub cover: Option<String>,
    pub owner: Option<String>,
}

/// the widest of a list of image sources, one without a width counts as the smallest, and of equals the first.
pub(super) fn widest(sources: Option<&Value>) -> Option<String> {
    let list = sources?.as_array()?;
    list.iter().rev().filter_map(|i| Some((i.get("width").and_then(Value::as_u64).unwrap_or(0), i.get("url")?.as_str()?))).max_by_key(|(w, _)| *w).map(|(_, u)| u.to_string())
}

/// the pictures in a `fetchPlaylist` answer's playlist.
pub(super) fn player_pictures(playlist: &Value) -> Pictures {
    Pictures { cover: widest(playlist.pointer("/images/items/0/sources")), owner: widest(playlist.pointer("/ownerV2/data/avatar/sources")) }
}

fn now_ms() -> i64 {
    crate::engine::playlog::now_ms()
}

fn retry_at(response: &reqwest::Response) -> Option<i64> {
    let secs: i64 = response.headers().get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim().parse().ok()?;
    Some(now_ms() + (secs.max(0) * 1000).min(LIMIT_MAX_MS))
}

impl Spotify {
    /// `db` keeps the query hash and which routes are limited between imports.
    pub fn new(web: &str, api: &str, partner: &str, db: Option<Library>) -> Result<Self, ImportError> {
        let http = reqwest::Client::builder().user_agent(user_agent()).timeout(TIMEOUT).build().map_err(|e| ImportError::Connection(e.to_string()))?;
        let trim = |s: &str| s.trim_end_matches('/').to_string();
        Ok(Self { web: trim(web), api: trim(api), partner: trim(partner), http, token: Mutex::new(None), db, account: None })
    }

    pub fn account(&self) -> Option<&super::spotify_library::SpotifyLibrary> {
        self.account.as_deref()
    }

    /// reads through the signed-in account first.
    pub fn with_account(mut self, account: std::sync::Arc<super::spotify_library::SpotifyLibrary>) -> Self {
        self.account = Some(account);
        self
    }

    /// the playlist or Liked Songs through the signed-in account, `None` to read it without one.
    async fn account_playlist(&self, id: &str) -> Option<Result<SourcePlaylist, ImportError>> {
        use super::spotify_library::LibraryError;
        let account = self.account.as_ref()?;
        let shortfall = |e: LibraryError| match e {
            LibraryError::Busy { retry_at_ms } => ImportError::Connection(format!("Spotify asked to wait until {retry_at_ms}")),
            e => ImportError::Connection(e.to_string()),
        };
        if id == LIKED_SONGS {
            return Some(account.liked_songs().await.map_err(shortfall).map(|read| SourcePlaylist {
                service: Service::Spotify,
                id: id.to_string(),
                title: "Liked Songs".into(),
                creator: String::new(),
                description: String::new(),
                total: read.total,
                picture: None,
                owner_picture: None,
                truncated: (read.tracks.len() as u32) < read.total,
                shortfall: ((read.tracks.len() as u32) < read.total).then_some(Shortfall::Unavailable),
                tracks: read.tracks,
            }));
        }
        match account.playlist(id).await {
            Ok(p) => {
                // the anonymous read can't open a private playlist, so only when the account's answer had none.
                let pictures = if p.pictures.cover.is_some() { p.pictures.clone() } else { self.pictures(id).await };
                Some(Ok(SourcePlaylist {
                    service: Service::Spotify,
                    id: id.to_string(),
                    title: p.name,
                    creator: p.owner_name,
                    description: unescape(&strip_tags(&p.description)).trim().to_string(),
                    total: p.total.max(p.items.len() as u32),
                    picture: pictures.cover,
                    owner_picture: pictures.owner,
                    truncated: p.seen < p.total,
                    shortfall: (p.seen < p.total).then_some(Shortfall::Unavailable),
                    tracks: p.items.into_iter().map(|i| i.track).collect(),
                }))
            }
            Err(e) => {
                tracing::info!("signed-in read not used: {e}");
                None
            }
        }
    }

    async fn page(&self, path: &str) -> Result<String, ImportError> {
        self.get_text(&format!("{}{path}", self.web)).await
    }

    async fn get_text(&self, url: &str) -> Result<String, ImportError> {
        let response = self.http.get(url).send().await.map_err(|e| ImportError::Connection(e.without_url().to_string()))?;
        match response.status().as_u16() {
            200 => response.text().await.map_err(|e| ImportError::Connection(e.without_url().to_string())),
            404 | 410 => Err(ImportError::NotFound),
            code => Err(ImportError::Connection(format!("Spotify answered HTTP {code}"))),
        }
    }

    /// a token good for another minute, from the embed page again when the kept one is spent.
    async fn token(&self, id: &str, renew: bool) -> Option<String> {
        let mut held = self.token.lock().await;
        if renew || held.as_ref().is_none_or(|t| Instant::now() + TOKEN_MARGIN >= t.good_until) {
            *held = None;
            let html = self.page(&format!("/embed/playlist/{id}")).await.ok()?;
            *held = read_token(&html);
        }
        held.as_ref().map(|t| t.value.clone())
    }

    fn limited_until(&self, route: Route) -> Option<i64> {
        let (_, until) = stored(self.db.as_ref()?, &route.key())?;
        until.parse::<i64>().ok().filter(|u| *u > now_ms())
    }

    fn note_route(&self, route: Route, limited_until: Option<i64>) {
        if let Some(db) = &self.db {
            store(db, &route.key(), &limited_until.unwrap_or(0).to_string(), now_ms());
        }
    }

    pub async fn playlist(&self, id: &str) -> Result<SourcePlaylist, ImportError> {
        if let Some(read) = self.account_playlist(id).await {
            return read;
        }
        let embed = self.page(&format!("/embed/playlist/{id}")).await?;
        let mut playlist = read_embed(&embed, id)?;
        *self.token.lock().await = read_token(&embed);
        let mut limited: Option<Option<i64>> = None;
        for route in [Route::Player, Route::WebApi] {
            if let Some(until) = self.limited_until(route) {
                limited = Some(Some(until));
                continue;
            }
            let read = match route {
                Route::Player => self.player_tracks(id).await,
                Route::WebApi => self.api_tracks(id).await,
            };
            match read {
                Ok(read) if read.seen > 0 => {
                    self.note_route(route, None);
                    playlist.truncated = read.seen < read.total;
                    playlist.total = read.total.max(read.tracks.len() as u32);
                    playlist.tracks = read.tracks;
                    if let Some(d) = read.description.filter(|d| !d.is_empty()) {
                        playlist.description = d;
                    }
                    playlist.picture = read.pictures.cover.or(playlist.picture);
                    playlist.owner_picture = read.pictures.owner;
                    playlist.shortfall = playlist.truncated.then_some(Shortfall::Unavailable);
                    return Ok(playlist);
                }
                Ok(_) => {}
                Err(Stop::Limited(until)) => {
                    self.note_route(route, Some(until.unwrap_or_else(|| now_ms() + 60_000)));
                    limited = Some(until);
                }
                Err(stop) => tracing::info!("Spotify route {route:?} not used: {stop:?}"),
            }
        }
        // only the embed's first tracks: the page's meta tells how many there are.
        if let Ok(page) = self.page(&format!("/playlist/{id}")).await {
            let meta = read_meta(&page);
            playlist.description = meta.description.unwrap_or_default();
            if let Some(total) = meta.total {
                playlist.total = total.max(playlist.tracks.len() as u32);
            }
        }
        playlist.truncated = (playlist.tracks.len() as u32) < playlist.total;
        playlist.shortfall = playlist.truncated.then(|| match limited {
            Some(retry_at_ms) => Shortfall::Limited { retry_at_ms },
            None => Shortfall::Unavailable,
        });
        Ok(playlist)
    }

    fn known_hash(&self) -> String {
        self.db.as_ref().and_then(|db| stored(db, HASH_KEY)).map(|(_, h)| h).filter(|h| is_hash(h)).unwrap_or_else(|| FETCH_PLAYLIST_HASH.to_string())
    }

    /// the current hash of the playlist query, from the web player's script bundles.
    async fn discover_hash(&self) -> Option<String> {
        let html = self.page("/").await.ok()?;
        for src in bundle_sources(&html, &self.web) {
            let Ok(js) = self.get_text(&src).await else { continue };
            if let Some(hash) = query_hash(&js) {
                if let Some(db) = &self.db {
                    store(db, HASH_KEY, &hash, now_ms());
                }
                return Some(hash);
            }
        }
        None
    }

    /// the playlist's image and its owner's picture, from one one-song read of the web player's
    /// query, empty when Spotify won't say. reads no further and never looks for a new query hash.
    pub async fn pictures(&self, id: &str) -> Pictures {
        let Some(token) = self.token(id, false).await else { return Pictures::default() };
        let Ok(response) = self.player_page(id, 0, 1, &token, &self.known_hash()).await else { return Pictures::default() };
        if response.status().as_u16() != 200 {
            return Pictures::default();
        }
        let Ok(body) = response.json::<Value>().await else { return Pictures::default() };
        body.pointer("/data/playlistV2").map(player_pictures).unwrap_or_default()
    }

    async fn player_page(&self, id: &str, offset: usize, limit: usize, token: &str, hash: &str) -> Result<reqwest::Response, Stop> {
        let mut url = url::Url::parse(&format!("{}/pathfinder/v1/query", self.partner)).map_err(|e| Stop::Shape(e.to_string()))?;
        let variables = json!({"uri": format!("spotify:playlist:{id}"), "offset": offset, "limit": limit, "enableWatchFeedEntrypoint": false}).to_string();
        let extensions = json!({"persistedQuery": {"version": 1, "sha256Hash": hash}}).to_string();
        url.query_pairs_mut().extend_pairs([("operationName", "fetchPlaylist"), ("variables", variables.as_str()), ("extensions", extensions.as_str())]);
        self.http.get(url).bearer_auth(token).send().await.map_err(|_| Stop::Connection)
    }

    /// every item through the web player's own query.
    async fn player_tracks(&self, id: &str) -> Result<Read, Stop> {
        let mut out = Read { tracks: Vec::new(), seen: 0, total: 0, description: None, pictures: Pictures::default() };
        let mut hash = self.known_hash();
        let (mut renewed, mut rediscovered) = (false, false);
        let mut pages = 0;
        while pages < PAGES {
            let token = self.token(id, false).await.ok_or(Stop::NoToken)?;
            if pages > 0 {
                tokio::time::sleep(PACE).await;
            }
            let response = self.player_page(id, out.seen as usize, PAGE, &token, &hash).await?;
            let status = response.status().as_u16();
            match status {
                200 | 400 | 412 => {}
                401 if !renewed => {
                    renewed = true;
                    self.token(id, true).await.ok_or(Stop::NoToken)?;
                    continue;
                }
                429 => return Err(Stop::Limited(retry_at(&response))),
                code => return Err(Stop::Refused(code)),
            }
            let body: Value = response.json().await.map_err(|e| Stop::Shape(e.without_url().to_string()))?;
            if stale_query(&body) {
                if rediscovered {
                    return Err(Stop::StaleQuery);
                }
                rediscovered = true;
                hash = self.discover_hash().await.ok_or(Stop::StaleQuery)?;
                continue;
            }
            if status != 200 {
                return Err(Stop::Refused(status));
            }
            let playlist = body.pointer("/data/playlistV2").ok_or_else(|| Stop::Shape("no playlist".into()))?;
            let content = playlist.get("content").ok_or_else(|| Stop::Shape("no content".into()))?;
            let items = content.get("items").and_then(Value::as_array).ok_or_else(|| Stop::Shape("no items".into()))?;
            out.total = content.get("totalCount").and_then(Value::as_u64).map_or(out.total, |t| t as u32);
            if out.seen == 0 {
                out.pictures = player_pictures(playlist);
            }
            if out.description.is_none() {
                out.description = playlist.get("description").and_then(Value::as_str).map(|d| unescape(&strip_tags(d)).trim().to_string());
            }
            out.seen += items.len() as u32;
            out.tracks.extend(items.iter().filter_map(player_track));
            pages += 1;
            if items.is_empty() || out.seen >= out.total {
                break;
            }
        }
        Ok(out)
    }

    /// every item through the Web API.
    async fn api_tracks(&self, id: &str) -> Result<Read, Stop> {
        let mut out = Read { tracks: Vec::new(), seen: 0, total: 0, description: None, pictures: Pictures::default() };
        let mut renewed = false;
        let mut pages = 0;
        while pages < PAGES {
            let token = self.token(id, false).await.ok_or(Stop::NoToken)?;
            if pages > 0 {
                tokio::time::sleep(PACE).await;
            }
            let mut url = url::Url::parse(&format!("{}/v1/playlists/{id}/tracks", self.api)).map_err(|e| Stop::Shape(e.to_string()))?;
            let offset = out.seen.to_string();
            url.query_pairs_mut().extend_pairs([("offset", offset.as_str()), ("limit", "100"), ("fields", ITEM_FIELDS), ("additional_types", "track")]);
            let response = self.http.get(url).bearer_auth(&token).send().await.map_err(|_| Stop::Connection)?;
            match response.status().as_u16() {
                200 => {}
                401 if !renewed => {
                    renewed = true;
                    self.token(id, true).await.ok_or(Stop::NoToken)?;
                    continue;
                }
                429 => return Err(Stop::Limited(retry_at(&response))),
                code => return Err(Stop::Refused(code)),
            }
            let body: Value = response.json().await.map_err(|e| Stop::Shape(e.without_url().to_string()))?;
            let items = body.get("items").and_then(Value::as_array).ok_or_else(|| Stop::Shape("no items".into()))?;
            out.total = body.get("total").and_then(Value::as_u64).map_or(out.total, |t| t as u32);
            out.seen += items.len() as u32;
            out.tracks.extend(items.iter().filter_map(api_track));
            pages += 1;
            if body.get("next").is_none_or(Value::is_null) || items.is_empty() {
                break;
            }
        }
        Ok(out)
    }
}

pub(crate) fn is_hash(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// a persisted-query error: the hash changed with a new web player.
pub(crate) fn stale_query(body: &Value) -> bool {
    body.get("errors").and_then(Value::as_array).is_some_and(|errors| {
        errors.iter().any(|e| {
            let text = e.to_string().to_ascii_lowercase();
            text.contains("persistedquery") || text.contains("persisted query")
        })
    })
}

/// the web player's script bundles named in a page, on Spotify's CDN or the page's own host.
pub(crate) fn bundle_sources(html: &str, web: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("src=\"") {
        rest = &rest[at + 5..];
        let Some(end) = rest.find('"') else { break };
        let src = &rest[..end];
        let host = url::Url::parse(src).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        let web_host = url::Url::parse(web).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        let ours = host.ends_with("spotifycdn.com") || host == web_host;
        if ours && src.ends_with(".js") && src.contains("web-player") && !src.contains("vendor~") && !src.contains("encore~") && !out.iter().any(|s| s == src) {
            out.push(src.to_string());
        }
        rest = &rest[end..];
    }
    out
}

/// where a chunk the bundle at `bundle_url` loads on demand lives: webpack names it in one map
/// (`<id>:"<name>"`) and its content hash in another (`<id>:"<8 hex>"`, the stylesheet's too),
/// next to the bundle. every candidate is listed, the stylesheet's hash simply isn't found.
pub(crate) fn chunk_sources(js: &str, bundle_url: &str, name: &str) -> Vec<String> {
    let Some(dir) = bundle_url.rfind('/').map(|at| &bundle_url[..=at]) else { return Vec::new() };
    let mark = format!(":\"{name}\"");
    let mut out = Vec::new();
    let mut ids = Vec::new();
    for (at, _) in js.match_indices(&mark) {
        let id: String = js[..at].chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    for id in ids {
        let key = format!("{id}:\"");
        for (at, _) in js.match_indices(&key) {
            let before = js[..at].chars().next_back();
            if before.is_some_and(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            let start = at + key.len();
            let Some(hex) = js.get(start..start + 9) else { continue };
            let (hex, close) = hex.split_at(8);
            if close == "\"" && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                let src = format!("{dir}{name}.{hex}.js");
                if !out.contains(&src) {
                    out.push(src);
                }
            }
        }
    }
    out
}

/// the playlist query's hash in a script bundle.
fn query_hash(js: &str) -> Option<String> {
    operation_hash(js, "fetchPlaylist")
}

/// any web player operation's hash in a script bundle (`"<op>","query"` or `"mutation"`).
pub(crate) fn operation_hash(js: &str, op: &str) -> Option<String> {
    let at = ["query", "mutation"].iter().find_map(|kind| {
        let mark = format!("\"{op}\",\"{kind}\",\"");
        js.find(&mark).map(|at| at + mark.len())
    })?;
    let hash = js.get(at..at + 64)?;
    is_hash(hash).then(|| hash.to_string())
}

/// one web player playlist item as a track, episodes and other kinds are left out.
fn player_track(item: &Value) -> Option<SourceTrack> {
    track_data(item.pointer("/itemV2/data")?)
}

/// a web player `Track` (a playlist item's, Liked Songs' or a search result's) as a track.
pub(crate) fn track_data(t: &Value) -> Option<SourceTrack> {
    if t.get("__typename").and_then(Value::as_str) != Some("Track") {
        return None;
    }
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let title = text(t.get("name"));
    if title.is_empty() {
        return None;
    }
    let uri = text(t.get("uri"));
    let album = t.get("albumOfTrack");
    let album_uri = text(album.and_then(|a| a.get("uri")));
    Some(SourceTrack {
        id: uri.strip_prefix("spotify:track:").unwrap_or(&uri).to_string(),
        title,
        artists: t.pointer("/artists/items").and_then(Value::as_array).map(|a| a.iter().map(|a| text(a.pointer("/profile/name"))).filter(|n| !n.is_empty()).collect()).unwrap_or_default(),
        album: text(album.and_then(|a| a.get("name"))),
        album_id: Some(album_uri.strip_prefix("spotify:album:").unwrap_or(&album_uri).to_string()).filter(|i| !i.is_empty()),
        duration_s: t.pointer("/trackDuration/totalMilliseconds").or_else(|| t.pointer("/duration/totalMilliseconds")).and_then(Value::as_u64).map(|ms| ((ms + 500) / 1000) as u32),
        isrc: None,
    })
}

/// one Web API playlist item as a track, local files and episodes are left out.
fn api_track(item: &Value) -> Option<SourceTrack> {
    let t = item.get("track").filter(|t| t.is_object())?;
    if t.get("type").and_then(Value::as_str).is_some_and(|k| k != "track") || t.get("is_local").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let title = text(t.get("name"));
    if title.is_empty() {
        return None;
    }
    let album = t.get("album");
    Some(SourceTrack {
        id: text(t.get("id")),
        title,
        artists: t.get("artists").and_then(Value::as_array).map(|a| a.iter().map(|a| text(a.get("name"))).filter(|n| !n.is_empty()).collect()).unwrap_or_default(),
        album: text(album.and_then(|a| a.get("name"))),
        album_id: Some(text(album.and_then(|a| a.get("id")))).filter(|i| !i.is_empty()),
        duration_s: t.get("duration_ms").and_then(Value::as_u64).map(|ms| ((ms + 500) / 1000) as u32),
        isrc: Some(text(t.pointer("/external_ids/isrc")).to_ascii_uppercase()).filter(|i| !i.is_empty()),
    })
}

/// the anonymous token in an embed page's state, with how long it's good for.
fn read_token(html: &str) -> Option<Token> {
    let state = state(html).ok()?;
    let session = state.pointer("/props/pageProps/state/settings/session")?;
    let value = session.get("accessToken").and_then(Value::as_str).filter(|t| !t.is_empty())?.to_string();
    let expires_ms = session.get("accessTokenExpirationTimestampMs").and_then(Value::as_i64).unwrap_or(0);
    let left_ms = expires_ms - crate::engine::playlog::now_ms();
    if left_ms <= 0 {
        return None;
    }
    Some(Token { value, good_until: Instant::now() + Duration::from_millis(left_ms as u64) })
}

fn state(html: &str) -> Result<Value, ImportError> {
    let start = html.find(STATE_START).ok_or_else(|| ImportError::Unreadable("no page state".into()))? + STATE_START.len();
    let len = html[start..].find("</script>").ok_or_else(|| ImportError::Unreadable("page state cut short".into()))?;
    serde_json::from_str(&html[start..start + len]).map_err(|e| ImportError::Unreadable(e.to_string()))
}

/// the playlist and its first tracks from an embed page.
pub(crate) fn read_embed(html: &str, id: &str) -> Result<SourcePlaylist, ImportError> {
    let state = state(html)?;
    let props = state.pointer("/props/pageProps").ok_or_else(|| ImportError::Unreadable("no page props".into()))?;
    if props.get("status").and_then(Value::as_u64).is_some_and(|s| s == 404 || s == 410) {
        return Err(ImportError::NotFound);
    }
    let entity = props.pointer("/state/data/entity").ok_or_else(|| ImportError::Unreadable("no playlist in the page".into()))?;
    if entity.get("type").and_then(Value::as_str).is_some_and(|t| t != "playlist") {
        return Err(ImportError::Unreadable("not a playlist".into()));
    }
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let list = entity.get("trackList").and_then(Value::as_array).ok_or_else(|| ImportError::Unreadable("no track list".into()))?;
    let tracks: Vec<SourceTrack> = list
        .iter()
        .filter(|t| t.get("entityType").and_then(Value::as_str).is_none_or(|e| e == "track"))
        .filter_map(|t| {
            let title = text(t, "title");
            let uri = text(t, "uri");
            let track_id = uri.strip_prefix("spotify:track:").unwrap_or(&uri).to_string();
            (!title.is_empty()).then(|| SourceTrack {
                id: track_id,
                title,
                // artists are joined by a comma and a no-break space, so a comma inside a name stays.
                artists: text(t, "subtitle").split(",\u{a0}").map(str::trim).filter(|a| !a.is_empty()).map(str::to_string).collect(),
                duration_s: t.get("duration").and_then(Value::as_u64).map(|ms| ((ms + 500) / 1000) as u32),
                ..Default::default()
            })
        })
        .collect();
    let name = Some(text(entity, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| text(entity, "title"));
    let picture = widest(entity.pointer("/coverArt/sources"));
    Ok(SourcePlaylist {
        service: Service::Spotify,
        id: id.to_string(),
        title: name,
        creator: text(entity, "subtitle"),
        description: String::new(),
        total: tracks.len() as u32,
        picture,
        owner_picture: None,
        truncated: false,
        shortfall: None,
        tracks,
    })
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Meta {
    pub description: Option<String>,
    pub total: Option<u32>,
}

/// a meta tag's content by its `name` or `property`.
fn meta_content<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    for attr in ["name", "property"] {
        let needle = format!("{attr}=\"{name}\"");
        let mut from = 0;
        while let Some(at) = html[from..].find(&needle) {
            let at = from + at;
            let tag_start = html[..at].rfind('<')?;
            let tag_end = at + html[at..].find('>')?;
            let tag = &html[tag_start..tag_end];
            if tag.starts_with("<meta")
                && let Some(c) = tag.find("content=\"")
            {
                let rest = &tag[c + 9..];
                return rest.find('"').map(|end| &rest[..end]);
            }
            from = tag_end;
        }
    }
    None
}

/// text without its HTML tags (playlist descriptions can hold links).
pub(crate) fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    for c in text.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

pub(crate) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// the description and the track count from the playlist page. a playlist without a description
/// gets a generated "Playlist · owner · N items" line, which isn't kept.
pub(crate) fn read_meta(html: &str) -> Meta {
    let description = meta_content(html, "description")
        .or_else(|| meta_content(html, "og:description"))
        .map(unescape)
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty() && !d.starts_with("Playlist · "));
    let total = meta_content(html, "music:song_count").and_then(|n| n.trim().parse().ok());
    Meta { description, total }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMBED: &str = include_str!("../../tests/fixtures/spotify_embed_playlist.html");
    const PAGE: &str = include_str!("../../tests/fixtures/spotify_playlist_page.html");

    #[test]
    fn a_chunk_loaded_on_demand_is_found_next_to_its_bundle() {
        // webpack's two maps, as the web player's bundle names them: chunk names and content hashes (js, then css).
        let js = r#"u.u=e=>""+(({1872:"xpui-routes-playlist",4406:"xpui-routes-search"})[e]||e)+"."+({1872:"0badc0de",14406:"ffffffff",4406:"a8b10392"})[e]+".js",u.miniCssF=e=>""+(({4406:"xpui-routes-search"})[e]||e)+"."+({4406:"5353a796"})[e]+".css""#;
        let found = chunk_sources(js, "https://open.spotifycdn.com/cdn/build/web-player/web-player.43d8a89b.js", "xpui-routes-search");
        assert_eq!(found, ["https://open.spotifycdn.com/cdn/build/web-player/xpui-routes-search.a8b10392.js", "https://open.spotifycdn.com/cdn/build/web-player/xpui-routes-search.5353a796.js"]);
    }

    #[test]
    fn reads_the_embed_state() {
        let p = read_embed(EMBED, "37i9dQZF1DX4UtSsGT1Sbe").unwrap();
        assert_eq!((p.title.as_str(), p.creator.as_str(), p.service), ("All Out 80s", "Spotify", Service::Spotify));
        assert!(p.tracks.len() >= 5, "{}", p.tracks.len());
        let sweet = p.tracks.iter().find(|t| t.title.starts_with("Sweet Dreams")).expect("Sweet Dreams in the fixture");
        assert_eq!(sweet.artists, ["Eurythmics", "Annie Lennox", "Dave Stewart"]);
        assert!(sweet.duration_s.is_some_and(|d| (200..240).contains(&d)));
        assert_eq!(sweet.id.len(), 22);
        assert!(!EMBED.contains("accessToken\":\"B"), "the fixture holds no token");
    }

    #[test]
    fn reads_the_page_meta() {
        let meta = read_meta(PAGE);
        assert_eq!(meta, Meta { description: Some("The biggest songs of the 1980s. Cover: Michael Jackson".into()), total: Some(150) });
        assert_eq!(read_meta("<meta name=\"description\" content=\"Playlist · Someone · 12 items · 3 saves\"/>").description, None);
        assert_eq!(unescape("Rock &amp; Roll &#x27;80s&#39; &quot;hits&quot; & more"), "Rock & Roll '80s' \"hits\" & more");
    }

    #[test]
    fn a_missing_or_changed_page_is_typed() {
        let missing = format!("{STATE_START}{{\"props\":{{\"pageProps\":{{\"status\":404,\"title\":\"Page not found\"}}}}}}</script>");
        assert_eq!(read_embed(&missing, "x").err(), Some(ImportError::NotFound));
        assert!(matches!(read_embed("<html>nothing</html>", "x"), Err(ImportError::Unreadable(_))));
        let changed = format!("{STATE_START}{{\"props\":{{\"pageProps\":{{\"state\":{{\"data\":{{}}}}}}}}}}</script>");
        assert!(matches!(read_embed(&changed, "x"), Err(ImportError::Unreadable(_))));
    }

    #[tokio::test]
    async fn the_track_count_from_the_page_marks_a_truncated_read() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/embed/playlist/37i9dQZF1DX4UtSsGT1Sbe")).respond_with(ResponseTemplate::new(200).set_body_string(EMBED)).mount(&server).await;
        Mock::given(method("GET")).and(path("/playlist/37i9dQZF1DX4UtSsGT1Sbe")).respond_with(ResponseTemplate::new(200).set_body_string(PAGE)).mount(&server).await;
        let p = Spotify::new(&server.uri(), &server.uri(), &server.uri(), None).unwrap().playlist("37i9dQZF1DX4UtSsGT1Sbe").await.unwrap();
        assert_eq!((p.total, p.truncated), (150, true));
        assert_eq!(p.description, "The biggest songs of the 1980s. Cover: Michael Jackson");
        assert_eq!(Spotify::new(&server.uri(), &server.uri(), &server.uri(), None).unwrap().playlist("0000000000000000000000").await.err(), Some(ImportError::NotFound));
    }

    const ID: &str = "37i9dQZF1DX4UtSsGT1Sbe";

    fn embed_with(token: &str) -> String {
        let with = format!("\"accessToken\": \"{token}\", \"accessTokenExpirationTimestampMs\": 99999999999999");
        let out = EMBED.replace("\"accessToken\": \"REDACTED\", \"accessTokenExpirationTimestampMs\": 0", &with);
        assert_ne!(out, EMBED);
        out
    }

    fn item(i: usize) -> serde_json::Value {
        serde_json::json!({"track": {"id": format!("t{i}"), "name": format!("Song {i}"), "type": "track", "duration_ms": 200_400, "artists": [{"name": "Main"}, {"name": "Guest"}], "album": {"id": "al1", "name": "The Album"}, "external_ids": {"isrc": format!("usxx{i:07}")}}})
    }

    async fn api_server(embed: &str) -> wiremock::MockServer {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path(format!("/embed/playlist/{ID}"))).respond_with(ResponseTemplate::new(200).set_body_string(embed)).mount(&server).await;
        Mock::given(method("GET")).and(path(format!("/playlist/{ID}"))).respond_with(ResponseTemplate::new(200).set_body_string(PAGE)).mount(&server).await;
        server
    }

    #[tokio::test]
    async fn the_token_pages_the_whole_list_with_albums_and_isrcs() {
        use wiremock::matchers::{header, method, path, query_param};
        use wiremock::{Mock, ResponseTemplate};
        let server = api_server(&embed_with("test-token")).await;
        let tracks = format!("/v1/playlists/{ID}/tracks");
        let first: Vec<_> = (0..100).map(item).collect();
        let second: Vec<_> = (100..150).map(item).collect();
        Mock::given(method("GET")).and(path(tracks.clone())).and(query_param("offset", "0")).and(header("authorization", "Bearer test-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"items": first, "total": 150, "next": "more"}))).mount(&server).await;
        let mut tail = second.clone();
        tail.push(serde_json::json!({"track": {"id": "ep", "name": "A Podcast", "type": "episode"}}));
        tail.push(serde_json::json!({"track": null}));
        Mock::given(method("GET")).and(path(tracks)).and(query_param("offset", "100")).and(header("authorization", "Bearer test-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"items": tail, "total": 152, "next": null}))).mount(&server).await;
        let p = Spotify::new(&server.uri(), &server.uri(), &server.uri(), None).unwrap().playlist(ID).await.unwrap();
        assert_eq!((p.tracks.len(), p.total, p.truncated), (150, 152, false));
        let t = &p.tracks[120];
        assert_eq!((t.id.as_str(), t.album.as_str(), t.album_id.as_deref(), t.isrc.as_deref(), t.duration_s), ("t120", "The Album", Some("al1"), Some("USXX0000120"), Some(200)));
        assert_eq!(t.artists, ["Main", "Guest"]);
    }

    #[tokio::test]
    async fn a_refusing_api_falls_back_to_the_embed() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};
        let server = api_server(&embed_with("test-token")).await;
        Mock::given(method("GET")).and(path(format!("/v1/playlists/{ID}/tracks"))).respond_with(ResponseTemplate::new(429).insert_header("retry-after", "70000").set_body_json(serde_json::json!({"error": {"status": 429, "message": "Too many requests"}}))).mount(&server).await;
        let p = Spotify::new(&server.uri(), &server.uri(), &server.uri(), None).unwrap().playlist(ID).await.unwrap();
        assert_eq!((p.tracks.len(), p.total, p.truncated), (7, 150, true));
        let asked = server.received_requests().await.unwrap().iter().filter(|r| r.url.path().starts_with("/v1/")).count();
        assert_eq!(asked, 1, "a refusal isn't retried");
    }

    #[tokio::test]
    async fn an_expired_token_is_fetched_again_once() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let embed = format!("/embed/playlist/{ID}");
        Mock::given(method("GET")).and(path(embed.clone())).respond_with(ResponseTemplate::new(200).set_body_string(embed_with("old-token"))).up_to_n_times(1).mount(&server).await;
        Mock::given(method("GET")).and(path(embed)).respond_with(ResponseTemplate::new(200).set_body_string(embed_with("new-token"))).mount(&server).await;
        let tracks = format!("/v1/playlists/{ID}/tracks");
        Mock::given(method("GET")).and(path(tracks.clone())).and(header("authorization", "Bearer old-token")).respond_with(ResponseTemplate::new(401)).mount(&server).await;
        Mock::given(method("GET")).and(path(tracks)).and(header("authorization", "Bearer new-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"items": [item(1), item(2)], "total": 2, "next": null}))).mount(&server).await;
        let p = Spotify::new(&server.uri(), &server.uri(), &server.uri(), None).unwrap().playlist(ID).await.unwrap();
        assert_eq!((p.tracks.len(), p.truncated), (2, false));
        assert_eq!(format!("{:?}", read_token(&embed_with("secret-value")).unwrap()), "Token(..)");
    }

    const PLAYER_PAGE: &str = include_str!("../../tests/fixtures/spotify_pathfinder_page.json");

    /// a web player answer holding items `from..to` of `total`, made from the real page's first item.
    fn player_answer(from: usize, to: usize, total: usize) -> serde_json::Value {
        let real: serde_json::Value = serde_json::from_str(PLAYER_PAGE).unwrap();
        let template = real.pointer("/data/playlistV2/content/items/0").unwrap().clone();
        let items: Vec<serde_json::Value> = (from..to)
            .map(|i| {
                let mut item = template.clone();
                item["itemV2"]["data"]["uri"] = json!(format!("spotify:track:t{i}"));
                item["itemV2"]["data"]["name"] = json!(format!("Song {i}"));
                item
            })
            .collect();
        let mut out = real.clone();
        out["data"]["playlistV2"]["content"]["items"] = json!(items);
        out["data"]["playlistV2"]["content"]["totalCount"] = json!(total);
        out
    }

    fn variable(r: &wiremock::Request, name: &str) -> Option<serde_json::Value> {
        let vars = r.url.query_pairs().find(|(k, _)| k == "variables")?.1.into_owned();
        serde_json::from_str::<serde_json::Value>(&vars).ok()?.get(name).cloned()
    }

    fn hash_of(r: &wiremock::Request) -> String {
        let ext = r.url.query_pairs().find(|(k, _)| k == "extensions").map(|(_, v)| v.into_owned()).unwrap_or_default();
        serde_json::from_str::<serde_json::Value>(&ext).ok().and_then(|e| e.pointer("/persistedQuery/sha256Hash").and_then(|h| h.as_str()).map(str::to_string)).unwrap_or_default()
    }

    #[test]
    fn the_real_player_page_reads_as_tracks() {
        let real: serde_json::Value = serde_json::from_str(PLAYER_PAGE).unwrap();
        let items = real.pointer("/data/playlistV2/content/items").unwrap().as_array().unwrap();
        let t = player_track(&items[0]).unwrap();
        assert_eq!((t.title.as_str(), t.artists.clone(), t.album.as_str(), t.duration_s, t.isrc.clone()), ("Never Tear Us Apart", vec!["INXS".to_string()], "Kick (Remastered 2011)", Some(185), None));
        assert_eq!((t.id.len(), t.album_id.as_ref().map(String::len)), (22, Some(22)));
        assert!(!PLAYER_PAGE.contains("BQ"), "no token in the fixture");
        let js = format!("x=1;new a.l(\"fetchPlaylist\",\"query\",\"{}\",null),b", "ab".repeat(32));
        assert_eq!(query_hash(&js), Some("ab".repeat(32)));
        assert_eq!(query_hash("new a.l(\"fetchPlaylist\",\"query\",\"short\""), None);
        let html = r#"<script src="https://open.spotifycdn.com/cdn/build/web-player/vendor~web-player.1.js"></script><script src="https://open.spotifycdn.com/cdn/build/web-player/web-player.2.js"></script><script src="https://evil.example/web-player.js"></script>"#;
        assert_eq!(bundle_sources(html, SPOTIFY_WEB), ["https://open.spotifycdn.com/cdn/build/web-player/web-player.2.js"]);
        assert_eq!(strip_tags("Hits <a href=\"spotify:playlist:x\">More</a> &amp; more"), "Hits More &amp; more");
    }

    #[tokio::test]
    async fn the_player_query_pages_the_whole_list_first() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};
        let server = api_server(&embed_with("test-token")).await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(|r: &wiremock::Request| variable(r, "offset") == Some(json!(0)))
            .respond_with(ResponseTemplate::new(200).set_body_json(player_answer(0, 100, 150))).mount(&server).await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(|r: &wiremock::Request| variable(r, "offset") == Some(json!(100)))
            .respond_with(ResponseTemplate::new(200).set_body_json(player_answer(100, 150, 150))).mount(&server).await;
        let p = Spotify::new(&server.uri(), &server.uri(), &server.uri(), None).unwrap().playlist(ID).await.unwrap();
        assert_eq!((p.tracks.len(), p.total, p.truncated, p.shortfall), (150, 150, false, None));
        assert_eq!((p.tracks[120].id.as_str(), p.tracks[120].album.as_str()), ("t120", "Kick (Remastered 2011)"));
        assert_eq!(p.description, "The biggest songs of the 1980s. Cover: Michael Jackson");
        let asked: Vec<String> = server.received_requests().await.unwrap().iter().map(|r| r.url.path().to_string()).collect();
        assert!(!asked.iter().any(|p| p.starts_with("/v1/")), "the Web API isn't needed");
        let auth = server.received_requests().await.unwrap().iter().filter(|r| r.url.path() == "/pathfinder/v1/query").all(|r| r.headers.get("authorization").and_then(|h| h.to_str().ok()) == Some("Bearer test-token"));
        assert!(auth);
    }

    #[tokio::test]
    async fn a_new_query_hash_is_read_from_the_player_bundle() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};
        let server = api_server(&embed_with("test-token")).await;
        let fresh = "cd".repeat(32);
        let page = format!("<html><script src=\"{}/cdn/build/web-player/web-player.9.js\"></script></html>", server.uri());
        Mock::given(method("GET")).and(path("/")).respond_with(ResponseTemplate::new(200).set_body_string(page)).mount(&server).await;
        Mock::given(method("GET")).and(path("/cdn/build/web-player/web-player.9.js")).respond_with(ResponseTemplate::new(200).set_body_string(format!("a;new x.l(\"fetchPlaylist\",\"query\",\"{fresh}\",null);"))).mount(&server).await;
        let f = fresh.clone();
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(move |r: &wiremock::Request| hash_of(r) == f)
            .respond_with(ResponseTemplate::new(200).set_body_json(player_answer(0, 3, 3))).mount(&server).await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"errors": [{"message": "PersistedQueryNotFound", "extensions": {"code": "PERSISTED_QUERY_NOT_FOUND"}}]}))).mount(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let db = Library::open(&crate::library::LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
        let p = Spotify::new(&server.uri(), &server.uri(), &server.uri(), Some(db.clone())).unwrap().playlist(ID).await.unwrap();
        assert_eq!((p.tracks.len(), p.truncated), (3, false));
        assert_eq!(stored(&db, HASH_KEY).map(|(_, h)| h), Some(fresh), "kept for the next import");
    }

    #[tokio::test]
    async fn a_limited_route_is_skipped_until_its_retry_after() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};
        let server = api_server(&embed_with("test-token")).await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).respond_with(ResponseTemplate::new(429).insert_header("retry-after", "3600")).mount(&server).await;
        Mock::given(method("GET")).and(path(format!("/v1/playlists/{ID}/tracks"))).respond_with(ResponseTemplate::new(429).insert_header("retry-after", "70444")).mount(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let db = Library::open(&crate::library::LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
        let reader = || Spotify::new(&server.uri(), &server.uri(), &server.uri(), Some(db.clone())).unwrap();
        let p = reader().playlist(ID).await.unwrap();
        assert_eq!((p.tracks.len(), p.total, p.truncated), (7, 150, true));
        let Some(Shortfall::Limited { retry_at_ms: Some(at) }) = p.shortfall else { panic!("{:?}", p.shortfall) };
        assert!(at > now_ms() + 70_000_000, "the later of the two");
        assert_eq!(route_calls(&server).await, 2);
        let again = reader().playlist(ID).await.unwrap();
        assert_eq!(again.tracks.len(), 7);
        assert_eq!(route_calls(&server).await, 2, "both routes skipped while limited");
    }

    async fn route_calls(server: &wiremock::MockServer) -> usize {
        server.received_requests().await.unwrap().iter().filter(|r| r.url.path().starts_with("/v1/") || r.url.path().starts_with("/pathfinder")).count()
    }
}
