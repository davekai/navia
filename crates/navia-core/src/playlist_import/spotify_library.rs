//! the signed-in account's library through the web player's own queries, with the access token from
//! [`SpotifyAccount`]: the user's playlists (private and followed too), Liked Songs, a playlist with
//! each item's uid, track search, and the three playlist edits two-way sync needs. requests are
//! paced, a 429 is remembered until its Retry-After and nothing is asked before then.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::SourceTrack;
use super::spotify::{LIMIT_MAX_MS, Pictures, bundle_sources, chunk_sources, is_hash, operation_hash, player_pictures, stale_query, strip_tags, track_data, unescape, widest};
use crate::deezer::{store, stored};
use crate::library::Library;
use crate::spotify_connect::{ConnectError, SpotifyAccount};

/// where the web player creates playlists and changes the user's list of them.
pub const SPCLIENT: &str = "https://spclient.wg.spotify.com";
/// the web player's own request shape, the signed-in queries were proven with these.
pub(crate) const WEB_PLAYER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";
const TIMEOUT: Duration = Duration::from_secs(15);
/// at least this long between two requests.
const PACE: Duration = Duration::from_millis(250);
const LIBRARY_PAGE: usize = 50;
const PLAYLIST_PAGE: usize = 100;
/// pages read at most for one list (10,000 playlist songs).
const PAGES: usize = 100;
#[derive(Clone, Debug, Default)]
pub struct LikedRead {
    pub tracks: Vec<SourceTrack>,
    /// as the service reports it, else how many were read.
    pub total: u32,
    /// every like the service counted was read.
    pub whole: bool,
}
const LIMIT_KEY: &str = "spotify:route:account";
const HASH_PREFIX: &str = "spotify:query:";

/// the web player's persisted queries when this was written, a newer one is read from its bundle.
const HASHES: &[(&str, &str)] = &[
    ("libraryV3", "390c78e5b951029bad359785e69b07b536a509c581cbcd0aded5e5067f187455"),
    ("fetchLibraryTracks", "087278b20b743578a6262c2b0b4bcd20d879c503cc359a2285baf083ef944240"),
    ("fetchPlaylist", "21ea11a6ac75a5f3e01fd365d29c18e0a4a8b7dc09f89bbb5d73910190c6acaf"),
    ("searchTracks", "b02683192a98dde7966b5e6655a79eeb62713eab703eda9902c932818dd52751"),
    ("searchDesktop", "dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc"),
    ("addToPlaylist", "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a"),
    ("moveItemsInPlaylist", "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a"),
    ("removeFromPlaylist", "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a"),
    ("profileAttributes", "08ffb4730af3746e04a8301396f20875dbbce10c75243803091a9274eacc8ac0"),
    ("addToLibrary", "896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148"),
    ("removeFromLibrary", "896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148"),
    ("queryArtistOverview", "eafb1620d783ece118e72fbfede2b0064483e029d3c1aafafa1c2de0e25a89e7"),
    ("decorateContextTracks", "383de00240775c39a6afe0b1055dc562b2a3930894201f9762f3fc32a74971c7"),
];

/// script chunks the web player loads only when a page opens, the only place some queries are.
const LAZY_CHUNKS: &[&str] = &["xpui-routes-search"];

/// songs an Autoplay ask can leave out: the address is refused at about 500.
const LEFT_OUT_MAX: usize = 400;
/// likes sent in one request at most.
const LIKE_BATCH: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LibraryError {
    #[error("not signed in to Spotify")]
    SignedOut,
    /// too many requests, nothing is asked before then (Unix ms).
    #[error("Spotify asked to wait")]
    Busy { retry_at_ms: i64 },
    #[error("Spotify answered HTTP {0}")]
    Refused(u16),
    /// a refusal with Spotify's own words.
    #[error("Spotify answered HTTP {status}: {message}")]
    Denied { status: u16, message: String },
    /// the web player's query changed and no new one was found.
    #[error("Spotify's web player changed")]
    StaleQuery,
    #[error("unexpected answer from Spotify: {0}")]
    Shape(String),
    #[error("couldn't reach Spotify: {0}")]
    Connection(String),
}

impl From<ConnectError> for LibraryError {
    fn from(e: ConnectError) -> Self {
        match e {
            ConnectError::SignedOut | ConnectError::Refused(_) => LibraryError::SignedOut,
            ConnectError::Busy(secs) => LibraryError::Busy { retry_at_ms: now_ms() + (secs as i64 * 1000).min(LIMIT_MAX_MS) },
            ConnectError::Http(code) => LibraryError::Connection(format!("sign-in renewal answered HTTP {code}")),
            e => LibraryError::Connection(e.to_string()),
        }
    }
}

/// a public playlist a search found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundPlaylist {
    /// the bare id, as in open.spotify.com/playlist/<id>.
    pub id: String,
    pub name: String,
    pub description: String,
    pub owner_name: String,
    pub picture: Option<String>,
    pub owner_picture: Option<String>,
}

fn found_playlist(d: &Value) -> Option<FoundPlaylist> {
    if d.get("__typename").and_then(Value::as_str) != Some("Playlist") {
        return None;
    }
    let text = |at: &str| unescape(d.pointer(at).and_then(Value::as_str).unwrap_or_default().trim());
    let id = bare(&text("/uri"), "playlist");
    let name = text("/name");
    if id.is_empty() || id.contains(':') || name.is_empty() {
        return None;
    }
    let pictures = player_pictures(d);
    Some(FoundPlaylist { id, name, description: unescape(&strip_tags(d.pointer("/description").and_then(Value::as_str).unwrap_or_default())).trim().to_string(), owner_name: text("/ownerV2/data/name"), picture: pictures.cover, owner_picture: pictures.owner })
}

/// a playlist in the user's library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountPlaylist {
    /// the bare id, as in open.spotify.com/playlist/<id>.
    pub id: String,
    pub name: String,
    pub description: String,
    pub owner_id: String,
    pub owner_name: String,
    pub owner_picture: Option<String>,
    pub picture: Option<String>,
    /// the user may change its songs: their own, or a collaborative one.
    pub editable: bool,
}

/// the signed-in account as the service shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountProfile {
    /// the user id, as in open.spotify.com/user/<id>.
    pub id: String,
    pub name: String,
    pub picture: Option<String>,
}

/// what the user's library holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountLibrary {
    pub playlists: Vec<AccountPlaylist>,
    /// how many Liked Songs, when the library lists them.
    pub liked_songs: Option<u32>,
}

/// one item of a playlist: the uid names this very entry (duplicates have their own).
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteItem {
    pub uid: String,
    pub track: SourceTrack,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtistOverview {
    pub top_tracks: Vec<SourceTrack>,
    pub similar: Vec<SimilarArtist>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SimilarArtist {
    /// bare Spotify artist id.
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RemotePlaylist {
    pub id: String,
    pub name: String,
    pub description: String,
    pub owner_name: String,
    pub editable: bool,
    /// its image (the service's own grid of album covers included) and its owner's picture.
    pub pictures: Pictures,
    /// songs the service says the playlist has.
    pub total: u32,
    /// items read, episodes and local files included, under `total` when the read stopped early.
    pub seen: u32,
    /// tracks only, in order.
    pub items: Vec<RemoteItem>,
}

impl RemotePlaylist {
    /// every item was read, so a merge may treat a missing song as removed.
    pub fn whole(&self) -> bool {
        self.seen >= self.total
    }
}

/// who can find a playlist on Spotify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visibility {
    pub public: bool,
    /// this account may make it public or private: only its owner can.
    pub can_change: bool,
}

/// the base permission levels of a private and a public playlist.
const PRIVATE_LEVEL: &str = "BLOCKED";
const PUBLIC_LEVEL: &str = "VIEWER";

/// where an added or moved song goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Top,
    Bottom,
    After(String),
    Before(String),
}

impl Place {
    fn value(&self) -> Value {
        match self {
            Place::Top => json!({"moveType": "TOP_OF_PLAYLIST", "fromUid": null}),
            Place::Bottom => json!({"moveType": "BOTTOM_OF_PLAYLIST", "fromUid": null}),
            Place::After(uid) => json!({"moveType": "AFTER_UID", "fromUid": uid}),
            Place::Before(uid) => json!({"moveType": "BEFORE_UID", "fromUid": uid}),
        }
    }
}

use crate::dates::now_ms;

fn bare(uri: &str, kind: &str) -> String {
    uri.strip_prefix(&format!("spotify:{kind}:")).unwrap_or(uri).to_string()
}

/// whose token the requests carry.
enum Access {
    Account(Arc<SpotifyAccount>),
    /// the token Spotify's embed pages hand anyone, so nothing is tied to a person.
    Anonymous(Mutex<Option<super::spotify::Token>>),
}

/// the embed page an anonymous token is read from: an editorial playlist that has stayed up for years.
const TOKEN_PAGE: &str = "/embed/playlist/37i9dQZF1DXcBWIGoYBM5M";
/// an anonymous token this close to expiring is fetched again.
const TOKEN_MARGIN: Duration = Duration::from_secs(60);

pub struct SpotifyLibrary {
    access: Access,
    partner: String,
    web: String,
    spclient: String,
    http: reqwest::Client,
    db: Option<Library>,
    last: Mutex<Option<Instant>>,
    limited_until: std::sync::Mutex<Option<i64>>,
    /// radios asked one at a time, the newest first.
    pub(crate) radios: crate::pacer::Turns,
}

impl std::fmt::Debug for SpotifyLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpotifyLibrary").field("partner", &self.partner).finish_non_exhaustive()
    }
}

impl SpotifyLibrary {
    /// `db` keeps the query hashes and a Retry-After between runs.
    pub fn new(account: Arc<SpotifyAccount>, partner: &str, web: &str, db: Option<Library>) -> Self {
        Self::with_access(Access::Account(account), partner, web, db)
    }

    /// a reader without an account, for what anyone may read: search, radios and public playlists.
    pub fn anonymous(partner: &str, web: &str, db: Option<Library>) -> Self {
        Self::with_access(Access::Anonymous(Mutex::new(None)), partner, web, db)
    }

    fn with_access(access: Access, partner: &str, web: &str, db: Option<Library>) -> Self {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::ACCEPT, reqwest::header::HeaderValue::from_static("application/json"));
        headers.insert("app-platform", reqwest::header::HeaderValue::from_static("WebPlayer"));
        let http = reqwest::Client::builder().user_agent(WEB_PLAYER_AGENT).default_headers(headers).timeout(TIMEOUT).build().unwrap_or_default();
        let limited_until = db.as_ref().and_then(|db| stored(db, LIMIT_KEY)).and_then(|(_, v)| v.parse().ok());
        Self { access, partner: partner.trim_end_matches('/').to_string(), web: web.trim_end_matches('/').to_string(), spclient: SPCLIENT.to_string(), http, db, last: Mutex::new(None), limited_until: std::sync::Mutex::new(limited_until), radios: crate::pacer::Turns::new(crate::engine::spotify_src::RADIO_GAP) }
    }

    pub fn with_spclient(mut self, spclient: &str) -> Self {
        self.spclient = spclient.trim_end_matches('/').to_string();
        self
    }

    async fn token(&self) -> Result<String, LibraryError> {
        match &self.access {
            Access::Account(account) => Ok(account.access_token().await?),
            Access::Anonymous(held) => {
                let mut held = held.lock().await;
                if held.as_ref().is_none_or(|t| Instant::now() + TOKEN_MARGIN >= t.good_until) {
                    let page = self.http.get(format!("{}{TOKEN_PAGE}", self.web)).header(reqwest::header::ACCEPT, "text/html").send().await.map_err(|e| LibraryError::Connection(e.without_url().to_string()))?;
                    if page.status().as_u16() == 429 {
                        return Err(self.limit(&page));
                    }
                    let html = page.text().await.map_err(|e| LibraryError::Connection(e.without_url().to_string()))?;
                    *held = super::spotify::read_token(&html);
                }
                held.as_ref().map(|t| t.value.clone()).ok_or_else(|| LibraryError::Shape("no anonymous token".into()))
            }
        }
    }

    async fn forget_token(&self) {
        match &self.access {
            Access::Account(account) => account.forget_access().await,
            Access::Anonymous(held) => *held.lock().await = None,
        }
    }

    fn hash(&self, op: &str) -> String {
        let known = HASHES.iter().find(|(name, _)| *name == op).map(|(_, h)| h.to_string()).unwrap_or_default();
        self.db.as_ref().and_then(|db| stored(db, &format!("{HASH_PREFIX}{op}"))).map(|(_, h)| h).filter(|h| is_hash(h)).unwrap_or(known)
    }

    fn check_limit(&self) -> Result<(), LibraryError> {
        match *self.limited_until.lock().unwrap() {
            Some(at) if at > now_ms() => Err(LibraryError::Busy { retry_at_ms: at }),
            _ => Ok(()),
        }
    }

    fn limit(&self, response: &reqwest::Response) -> LibraryError {
        let secs = crate::spotify_connect::retry_after_secs(response) as i64;
        let at = now_ms() + (secs * 1000).min(LIMIT_MAX_MS);
        *self.limited_until.lock().unwrap() = Some(at);
        if let Some(db) = &self.db {
            store(db, LIMIT_KEY, &at.to_string(), now_ms());
        }
        LibraryError::Busy { retry_at_ms: at }
    }

    async fn pace(&self) {
        let mut last = self.last.lock().await;
        if let Some(at) = *last {
            tokio::time::sleep_until(at + PACE).await;
        }
        *last = Some(Instant::now());
    }

    /// the current hash of `op`, from the web player's script bundles, then from the chunks
    /// they load on demand.
    async fn discover_hash(&self, op: &str) -> Option<String> {
        let html = self.http.get(format!("{}/", self.web)).send().await.ok()?.text().await.ok()?;
        let mut chunks = Vec::new();
        for src in bundle_sources(&html, &self.web) {
            let Ok(response) = self.http.get(&src).send().await else { continue };
            let Ok(js) = response.text().await else { continue };
            if let Some(hash) = operation_hash(&js, op) {
                return Some(self.keep_hash(op, hash));
            }
            for name in LAZY_CHUNKS {
                chunks.extend(chunk_sources(&js, &src, name).into_iter().filter(|c| !chunks.contains(c)).collect::<Vec<_>>());
            }
        }
        for src in chunks {
            let Ok(response) = self.http.get(&src).send().await else { continue };
            if !response.status().is_success() {
                continue;
            }
            let Ok(js) = response.text().await else { continue };
            if let Some(hash) = operation_hash(&js, op) {
                return Some(self.keep_hash(op, hash));
            }
        }
        None
    }

    fn keep_hash(&self, op: &str, hash: String) -> String {
        if let Some(db) = &self.db {
            store(db, &format!("{HASH_PREFIX}{op}"), &hash, now_ms());
        }
        hash
    }

    /// one query (GET) or edit (POST), renewing the token once on a 401 and the hash once when
    /// the web player moved on. answers `data`.
    async fn call(&self, op: &str, variables: Value, edit: bool) -> Result<Value, LibraryError> {
        self.check_limit()?;
        let (mut renewed, mut rediscovered) = (false, false);
        let mut hash = self.hash(op);
        loop {
            let token = self.token().await?;
            self.pace().await;
            let extensions = json!({"persistedQuery": {"version": 1, "sha256Hash": hash}});
            let request = if edit {
                let body = json!({"operationName": op, "variables": variables, "extensions": extensions});
                self.http.post(format!("{}/pathfinder/v2/query", self.partner)).json(&body)
            } else {
                let mut url = url::Url::parse(&format!("{}/pathfinder/v1/query", self.partner)).map_err(|e| LibraryError::Shape(e.to_string()))?;
                url.query_pairs_mut().extend_pairs([("operationName", op), ("variables", &variables.to_string()), ("extensions", &extensions.to_string())]);
                self.http.get(url)
            };
            let response = request.bearer_auth(&token).send().await.map_err(|e| LibraryError::Connection(e.without_url().to_string()))?;
            let status = response.status().as_u16();
            match status {
                200 | 400 | 412 => {}
                401 if !renewed => {
                    renewed = true;
                    self.forget_token().await;
                    continue;
                }
                401 => return Err(LibraryError::SignedOut),
                429 => return Err(self.limit(&response)),
                code => return Err(denied(code, response).await),
            }
            let body: Value = response.json().await.map_err(|e| LibraryError::Shape(e.without_url().to_string()))?;
            if stale_query(&body) {
                if rediscovered {
                    return Err(LibraryError::StaleQuery);
                }
                rediscovered = true;
                hash = self.discover_hash(op).await.ok_or(LibraryError::StaleQuery)?;
                continue;
            }
            if status != 200 {
                return Err(LibraryError::Refused(status));
            }
            if let Some(errors) = body.get("errors").and_then(Value::as_array).filter(|e| !e.is_empty()) {
                if body.get("data").is_none_or(Value::is_null) {
                    return Err(LibraryError::Shape(errors[0].get("message").and_then(Value::as_str).unwrap_or("error").chars().take(120).collect()));
                }
            }
            return Ok(body.get("data").cloned().unwrap_or(Value::Null));
        }
    }

    /// the playlists in the user's library (their own, collaborative and followed), folders
    /// flattened, and how many Liked Songs there are.
    pub async fn playlists(&self) -> Result<AccountLibrary, LibraryError> {
        let mut out = AccountLibrary::default();
        for page in 0..PAGES {
            let variables = json!({"filters": ["Playlists"], "order": null, "textFilter": null, "features": ["LIKED_SONGS"], "limit": LIBRARY_PAGE, "offset": page * LIBRARY_PAGE, "flatten": true, "expandedFolders": [], "folderUri": null, "includeFoldersWhenFlattening": false});
            let data = self.call("libraryV3", variables, false).await?;
            let lib = data.pointer("/me/libraryV3").ok_or_else(|| LibraryError::Shape("no library".into()))?;
            let items = lib.get("items").and_then(Value::as_array).ok_or_else(|| LibraryError::Shape("no items".into()))?;
            for d in items.iter().filter_map(|i| i.pointer("/item/data")) {
                if d.get("__typename").and_then(Value::as_str) == Some("PseudoPlaylist") && d.get("uri").and_then(Value::as_str).is_some_and(is_liked_songs) {
                    out.liked_songs = d.get("count").and_then(Value::as_u64).map(|c| c as u32);
                }
                out.playlists.extend(account_playlist(d));
            }
            let total = lib.get("totalCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            if items.is_empty() || (page + 1) * LIBRARY_PAGE >= total {
                break;
            }
        }
        Ok(out)
    }

    /// Liked Songs, newest first.
    pub async fn liked_songs(&self) -> Result<LikedRead, LibraryError> {
        self.liked_pages(PAGES).await
    }

    /// the newest likes: one page, for a like just pushed.
    pub async fn newest_likes(&self) -> Result<Vec<SourceTrack>, LibraryError> {
        self.liked_pages(1).await.map(|r| r.tracks)
    }

    async fn liked_pages(&self, pages: usize) -> Result<LikedRead, LibraryError> {
        let (mut out, mut total, mut seen) = (Vec::new(), None, 0usize);
        for _ in 0..pages {
            let data = self.call("fetchLibraryTracks", json!({"offset": seen, "limit": LIBRARY_PAGE}), false).await?;
            let tracks = data.pointer("/me/library/tracks").ok_or_else(|| LibraryError::Shape("no tracks".into()))?;
            let items = tracks.get("items").and_then(Value::as_array).ok_or_else(|| LibraryError::Shape("no items".into()))?;
            total = tracks.get("totalCount").and_then(Value::as_u64).map(|t| t as u32);
            seen += items.len();
            out.extend(items.iter().filter_map(|i| track_data(i.pointer("/track/data")?).map(|mut t| {
                if t.id.is_empty() {
                    t.id = bare(i.pointer("/track/_uri").and_then(Value::as_str).unwrap_or_default(), "track");
                }
                t
            })));
            if items.is_empty() || total.is_none_or(|t| seen >= t as usize) {
                break;
            }
        }
        Ok(LikedRead { tracks: out, total: total.unwrap_or(seen as u32), whole: total.is_some_and(|t| seen >= t as usize) })
    }

    /// a playlist with each item's uid, read whole (up to 10,000 items).
    pub async fn playlist(&self, id: &str) -> Result<RemotePlaylist, LibraryError> {
        let mut out = RemotePlaylist { id: id.to_string(), name: String::new(), description: String::new(), owner_name: String::new(), editable: false, pictures: Pictures::default(), total: 0, seen: 0, items: Vec::new() };
        for _ in 0..PAGES.max(1) {
            let variables = json!({"uri": format!("spotify:playlist:{id}"), "offset": out.seen, "limit": PLAYLIST_PAGE, "enableWatchFeedEntrypoint": false});
            let data = self.call("fetchPlaylist", variables, false).await?;
            let p = data.get("playlistV2").filter(|p| p.get("__typename").and_then(Value::as_str) != Some("NotFound")).ok_or(LibraryError::Refused(404))?;
            let content = p.get("content").ok_or_else(|| LibraryError::Shape("no content".into()))?;
            let items = content.get("items").and_then(Value::as_array).ok_or_else(|| LibraryError::Shape("no items".into()))?;
            if out.seen == 0 {
                let text = |at: &str| p.pointer(at).and_then(Value::as_str).unwrap_or_default().trim().to_string();
                out.name = text("/name");
                out.description = text("/description");
                out.owner_name = text("/ownerV2/data/name");
                out.editable = p.pointer("/currentUserCapabilities/canEditItems").and_then(Value::as_bool).unwrap_or(false);
                out.pictures = player_pictures(p);
            }
            out.total = content.get("totalCount").and_then(Value::as_u64).unwrap_or(0) as u32;
            out.seen += items.len() as u32;
            out.items.extend(items.iter().filter_map(|i| {
                let uid = i.get("uid").and_then(Value::as_str).filter(|u| !u.is_empty())?.to_string();
                Some(RemoteItem { uid, track: track_data(i.pointer("/itemV2/data")?)? })
            }));
            if items.is_empty() || out.seen >= out.total {
                break;
            }
        }
        Ok(out)
    }

    /// tracks for a search: `isrc:<code>` finds a recording by ISRC (the answer doesn't repeat it).
    pub async fn search(&self, words: &str, limit: usize) -> Result<Vec<SourceTrack>, LibraryError> {
        let variables = json!({"searchTerm": words, "offset": 0, "limit": limit, "numberOfTopResults": limit, "includeAudiobooks": false, "includePreReleases": false, "includeLocalConcertsField": false, "includeArtistHasConcertsField": false});
        let data = self.call("searchTracks", variables, false).await?;
        let items = data.pointer("/searchV2/tracksV2/items").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(items.iter().filter_map(|i| track_data(i.pointer("/item/data")?)).collect())
    }

    /// public playlists for a search, as the service ranks them. the answer has no song counts.
    pub async fn search_playlists(&self, words: &str, offset: usize, limit: usize) -> Result<Vec<FoundPlaylist>, LibraryError> {
        let variables = json!({"searchTerm": words, "offset": offset, "limit": limit, "numberOfTopResults": 5, "includeAudiobooks": false, "includeArtistHasConcertsField": false, "includePreReleases": false, "includeAlbumPreReleases": false, "includeAuthors": false, "includeLocalConcertsField": false, "includeEpisodeContentRatingsV2": false});
        let data = self.call("searchDesktop", variables, false).await?;
        let items = data.pointer("/searchV2/playlists/items").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(items.iter().filter_map(|i| found_playlist(i.get("data")?)).take(limit).collect())
    }

    /// the signed-in account's id, name and picture.
    pub async fn me(&self) -> Result<AccountProfile, LibraryError> {
        let data = self.call("profileAttributes", json!({}), false).await?;
        let p = data.pointer("/me/profile").filter(|p| !p.is_null()).ok_or_else(|| LibraryError::Shape("no profile".into()))?;
        let text = |at: &str| p.pointer(at).and_then(Value::as_str).unwrap_or_default().trim().to_string();
        let id = match bare(&text("/uri"), "user") {
            id if id.is_empty() => text("/username"),
            id => id,
        };
        let name = match text("/name") {
            name if name.is_empty() => id.clone(),
            name => name,
        };
        let picture = p.pointer("/avatar/sources").and_then(Value::as_array).and_then(|s| s.iter().max_by_key(|s| s.get("width").and_then(Value::as_u64).unwrap_or(0))).and_then(|s| s.get("url")).and_then(Value::as_str).map(str::to_string);
        Ok(AccountProfile { id, name, picture })
    }

    /// one request to spclient, paced and limited like the queries.
    async fn spclient_post(&self, segments: &[&str], body: Value) -> Result<Value, LibraryError> {
        let mut url = url::Url::parse(&self.spclient).map_err(|e| LibraryError::Shape(e.to_string()))?;
        url.path_segments_mut().map_err(|_| LibraryError::Shape("spclient address".into()))?.pop_if_empty().extend(segments);
        self.check_limit()?;
        let token = self.token().await?;
        self.pace().await;
        let response = self.http.post(url).bearer_auth(&token).json(&body).send().await.map_err(|e| LibraryError::Connection(e.without_url().to_string()))?;
        match response.status().as_u16() {
            200 | 201 => response.json().await.or(Ok(Value::Null)),
            401 => {
                self.forget_token().await;
                Err(LibraryError::SignedOut)
            }
            429 => Err(self.limit(&response)),
            code => Err(denied(code, response).await),
        }
    }

    /// whether an account is signed in on this device.
    pub fn offline(&self) -> bool {
        matches!(&self.access, Access::Account(a) if a.offline())
    }

    /// an account is signed in, or the reader needs none.
    pub fn signed_in(&self) -> bool {
        match &self.access {
            Access::Account(account) => account.signed_in(),
            Access::Anonymous(_) => true,
        }
    }

    /// one GET to spclient, paced and limited like the queries. `query` goes as it is.
    async fn spclient_get(&self, segments: &[&str], query: &str) -> Result<Value, LibraryError> {
        let mut url = url::Url::parse(&self.spclient).map_err(|e| LibraryError::Shape(e.to_string()))?;
        url.path_segments_mut().map_err(|_| LibraryError::Shape("spclient address".into()))?.pop_if_empty().extend(segments);
        url.set_query(Some(query).filter(|q| !q.is_empty()));
        self.check_limit()?;
        let token = self.token().await?;
        self.pace().await;
        let response = self.http.get(url).bearer_auth(&token).send().await.map_err(|e| LibraryError::Connection(e.without_url().to_string()))?;
        match response.status().as_u16() {
            200 => response.json().await.map_err(|e| LibraryError::Shape(e.without_url().to_string())),
            401 => {
                self.forget_token().await;
                Err(LibraryError::SignedOut)
            }
            429 => Err(self.limit(&response)),
            code => Err(denied(code, response).await),
        }
    }

    /// a song's radio: the "<title> Radio" playlist the service makes for a track (its seed first),
    /// read whole. `None` when the service has no radio for it.
    pub async fn radio(&self, track_id: &str) -> Result<Option<RemotePlaylist>, LibraryError> {
        self.seed_radio(&format!("spotify:track:{track_id}")).await
    }

    /// an artist's radio: the "<artist> Radio" playlist, read whole. `None` when there is none.
    pub async fn artist_radio(&self, artist_id: &str) -> Result<Option<RemotePlaylist>, LibraryError> {
        self.seed_radio(&format!("spotify:artist:{artist_id}")).await
    }

    /// the artist search's ids for a name, in the service's order, only artists with the same
    /// name as the matcher compares names.
    pub async fn find_artist(&self, name: &str) -> Result<Vec<String>, LibraryError> {
        let variables = json!({"searchTerm": name, "offset": 0, "limit": 10, "numberOfTopResults": 5, "includeAudiobooks": false, "includeArtistHasConcertsField": false, "includePreReleases": false, "includeAlbumPreReleases": false, "includeAuthors": false, "includeLocalConcertsField": false, "includeEpisodeContentRatingsV2": false});
        let data = self.call("searchDesktop", variables, false).await?;
        let want = crate::lanyard::matching::key(name);
        let items = data.pointer("/searchV2/artists/items").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(items
            .iter()
            .filter_map(|i| {
                let d = i.get("data")?;
                let named = d.pointer("/profile/name").and_then(Value::as_str)?;
                let uri = d.get("uri").and_then(Value::as_str)?;
                (crate::lanyard::matching::key(named) == want && uri.starts_with("spotify:artist:")).then(|| bare(uri, "artist"))
            })
            .collect())
    }

    /// an artist's page: its popular tracks, most played first, and the artists its fans also like, closest first.
    pub async fn artist_overview(&self, artist_id: &str) -> Result<ArtistOverview, LibraryError> {
        let variables = json!({"uri": format!("spotify:artist:{artist_id}"), "locale": "", "preReleaseV2": false, "includeMusicVideoPreviews": false});
        let data = self.call("queryArtistOverview", variables, false).await?;
        let items = data.pointer("/artistUnion/discography/topTracks/items").and_then(Value::as_array).cloned().unwrap_or_default();
        let top_tracks = items
            .into_iter()
            .filter_map(|mut i| {
                let t = i.get_mut("track")?.as_object_mut()?;
                // these tracks come without a type name.
                t.entry("__typename").or_insert_with(|| json!("Track"));
                track_data(i.get("track")?)
            })
            .collect();
        let similar = data
            .pointer("/artistUnion/relatedContent/relatedArtists/items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let name = a.pointer("/profile/name").and_then(Value::as_str)?.trim();
                let id = a.get("id").and_then(Value::as_str).map(str::to_string).or_else(|| a.get("uri").and_then(Value::as_str).map(|u| bare(u, "artist")))?;
                (!name.is_empty() && !id.is_empty()).then(|| SimilarArtist { id, name: name.to_string() })
            })
            .collect();
        Ok(ArtistOverview { top_tracks, similar })
    }

    /// a turn for asks that follow each other, 2 s after the last one, or `None` once `wanted` says it's no longer needed.
    pub(crate) async fn take_turn(&self, wanted: impl Fn() -> bool) -> Option<crate::pacer::Turn<'_>> {
        self.radios.take(wanted).await
    }

    /// the 50 songs the signed-in account's Autoplay goes on with after a track, none of `left_out` (bare ids, the last
    /// ones count when there are too many). nothing is played or noted there.
    pub async fn autoplay(&self, track_id: &str, left_out: &[String]) -> Result<Vec<SourceTrack>, LibraryError> {
        let mut named: Vec<&str> = left_out[left_out.len().saturating_sub(LEFT_OUT_MAX - 1)..].iter().map(String::as_str).filter(|id| *id != track_id).collect();
        named.push(track_id);
        // the commas stay as they are: written out they would take the room of other songs.
        let query = format!("autoplay=true&count=50&isVideo=false&prev_tracks={}", named.join(","));
        let answer = self.spclient_get(&["radio-apollo", "v3", "tracks", &format!("spotify:station:track:{track_id}")], &query).await?;
        let uris: Vec<&str> = answer.get("tracks").and_then(Value::as_array).into_iter().flatten().filter_map(|t| t.get("uri").and_then(Value::as_str)).collect();
        if uris.is_empty() {
            return Ok(Vec::new());
        }
        let data = self.call("decorateContextTracks", json!({"uris": uris}), false).await?;
        Ok(data.get("tracks").and_then(Value::as_array).into_iter().flatten().filter_map(track_data).collect())
    }

    /// what the service would add to a playlist of these tracks (bare ids), best first, never one of `skip`.
    pub async fn extend(&self, track_ids: &[String], skip: &[String], count: usize) -> Result<Vec<SourceTrack>, LibraryError> {
        let answer = self.spclient_post(&["playlistextender", "extendp", ""], json!({"trackIDs": track_ids, "trackSkipIDs": skip, "numResults": count})).await?;
        let tracks = answer.get("recommendedTracks").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(tracks.iter().filter_map(extended_track).collect())
    }

    async fn seed_radio(&self, seed: &str) -> Result<Option<RemotePlaylist>, LibraryError> {
        let answer = self.spclient_get(&["inspiredby-mix", "v2", "seed_to_playlist", seed], "response-format=json").await?;
        let Some(id) = answer.get("mediaItems").and_then(Value::as_array).into_iter().flatten().filter_map(|m| m.get("uri").and_then(Value::as_str)).find(|u| u.starts_with("spotify:playlist:")).map(|u| bare(u, "playlist")) else {
            return Ok(None);
        };
        self.playlist(&id).await.map(Some)
    }

    /// makes an empty playlist and puts it at the top of the user's library, returns its id.
    pub async fn create_playlist(&self, user_id: &str, name: &str) -> Result<String, LibraryError> {
        let made = self.spclient_post(&["playlist", "v2", "playlist"], json!({"ops": [{"kind": 6, "updateListAttributes": {"newAttributes": {"values": {"name": name}}}}]})).await?;
        let uri = made.get("uri").and_then(Value::as_str).filter(|u| u.starts_with("spotify:playlist:")).ok_or_else(|| LibraryError::Shape("no playlist uri".into()))?.to_string();
        let add = json!({"kind": 2, "add": {"items": [{"uri": uri, "attributes": {"timestamp": now_ms().to_string()}}], "addFirst": true}});
        self.rootlist_change(user_id, add).await?;
        Ok(bare(&uri, "playlist"))
    }

    /// takes a playlist out of the user's library (for their own, the same as deleting it).
    pub async fn remove_playlist(&self, user_id: &str, playlist_id: &str) -> Result<(), LibraryError> {
        let rem = json!({"kind": 3, "rem": {"items": [{"uri": format!("spotify:playlist:{playlist_id}")}], "itemsAsKey": true}});
        self.rootlist_change(user_id, rem).await
    }

    async fn rootlist_change(&self, user_id: &str, op: Value) -> Result<(), LibraryError> {
        let body = json!({"deltas": [{"ops": [op], "info": {"source": {"client": 5}}}], "wantResultingRevisions": false, "wantSyncResult": false, "nonces": []});
        self.spclient_post(&["playlist", "v2", "user", user_id, "rootlist", "changes"], body).await.map(drop)
    }

    /// adds songs (bare track ids) together at one place.
    pub async fn add(&self, playlist_id: &str, track_ids: &[String], place: &Place) -> Result<(), LibraryError> {
        if track_ids.is_empty() {
            return Ok(());
        }
        let uris: Vec<String> = track_ids.iter().map(|t| format!("spotify:track:{t}")).collect();
        self.call("addToPlaylist", json!({"playlistUri": format!("spotify:playlist:{playlist_id}"), "playlistItemUris": uris, "newPosition": place.value(), "interactionId": null}), true).await.map(drop)
    }

    /// removes these entries, a duplicate elsewhere in the list stays.
    pub async fn remove(&self, playlist_id: &str, uids: &[String]) -> Result<(), LibraryError> {
        if uids.is_empty() {
            return Ok(());
        }
        self.call("removeFromPlaylist", json!({"playlistUri": format!("spotify:playlist:{playlist_id}"), "uids": uids}), true).await.map(drop)
    }

    /// likes these songs (bare track ids).
    pub async fn like(&self, track_ids: &[String]) -> Result<(), LibraryError> {
        self.library_items("addToLibrary", track_ids).await
    }

    /// takes these songs out of Liked Songs.
    pub async fn unlike(&self, track_ids: &[String]) -> Result<(), LibraryError> {
        self.library_items("removeFromLibrary", track_ids).await
    }

    async fn library_items(&self, op: &str, track_ids: &[String]) -> Result<(), LibraryError> {
        for chunk in track_ids.chunks(LIKE_BATCH) {
            let uris: Vec<String> = chunk.iter().map(|t| format!("spotify:track:{t}")).collect();
            self.call(op, json!({"libraryItemUris": uris, "interactionId": null}), true).await?;
        }
        Ok(())
    }

    /// a playlist's edit counter now: one small read.
    pub async fn revision(&self, playlist_id: &str) -> Result<u32, LibraryError> {
        let answer = self.spclient_get(&["playlist", "v2", "playlist", playlist_id, "metadata"], "").await?;
        answer.get("revision").and_then(Value::as_str).and_then(revision_counter).ok_or_else(|| LibraryError::Shape("no revision".into()))
    }

    /// whether anyone can find a playlist, and whether this account may change that: two small reads.
    pub async fn visibility(&self, playlist_id: &str) -> Result<Visibility, LibraryError> {
        let base = self.spclient_get(&permission_base(playlist_id), "").await?;
        let level = base.get("permissionLevel").and_then(Value::as_str).ok_or_else(|| LibraryError::Shape("no permission level".into()))?;
        let meta = self.spclient_get(&["playlist", "v2", "playlist", playlist_id, "metadata"], "").await?;
        Ok(Visibility { public: level != PRIVATE_LEVEL, can_change: meta.pointer("/capabilities/canAdministratePermissions").and_then(Value::as_bool).unwrap_or(false) })
    }

    /// makes a playlist public or private. a private one also leaves the profile, as the web
    /// player does: the profile keeps a playlist that went private otherwise.
    pub async fn set_public(&self, playlist_id: &str, public: bool) -> Result<(), LibraryError> {
        let segments = permission_base(playlist_id);
        let mut base = self.spclient_get(&segments, "").await?;
        let fields = base.as_object_mut().ok_or_else(|| LibraryError::Shape("no permission".into()))?;
        fields.insert("permissionLevel".into(), json!(if public { PUBLIC_LEVEL } else { PRIVATE_LEVEL }));
        self.spclient_post(&segments, base).await?;
        if !public {
            let me = self.me().await?;
            let attributes = json!({"values": {"public": false, "formatAttributes": [], "availableSignals": []}, "noValue": []});
            self.rootlist_change(&me.id, json!({"kind": 5, "updateItemAttributes": {"newAttributes": attributes, "item": {"uri": format!("spotify:playlist:{playlist_id}")}}})).await?;
        }
        Ok(())
    }

    /// an access token for the account, for the push socket.
    pub async fn access_token(&self) -> Result<String, LibraryError> {
        self.token().await
    }

    /// forgets the access token after the push socket was refused with it.
    pub async fn forget_access(&self) {
        self.forget_token().await;
    }

    pub async fn move_items(&self, playlist_id: &str, uids: &[String], place: &Place) -> Result<(), LibraryError> {
        self.call("moveItemsInPlaylist", json!({"playlistUri": format!("spotify:playlist:{playlist_id}"), "uids": uids, "newPosition": place.value()}), true).await.map(drop)
    }
}

fn permission_base(playlist_id: &str) -> [&str; 6] {
    ["playlist-permission", "v1", "playlist", playlist_id, "permission", "base"]
}

/// one of the playlist extender's tracks: `duration` is in milliseconds and there's no ISRC.
fn extended_track(t: &Value) -> Option<SourceTrack> {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let id = text(t.get("id"));
    let title = text(t.get("name"));
    if id.is_empty() || title.is_empty() {
        return None;
    }
    let artists = t.get("artists").and_then(Value::as_array).into_iter().flatten().map(|a| text(a.get("name"))).filter(|n| !n.is_empty()).collect();
    let album = t.get("album");
    Some(SourceTrack {
        id,
        title,
        artists,
        album: text(album.and_then(|a| a.get("name"))),
        album_id: Some(text(album.and_then(|a| a.get("id")))).filter(|a| !a.is_empty()),
        duration_s: t.get("duration").and_then(Value::as_u64).map(|ms| ((ms + 500) / 1000) as u32),
        isrc: None,
    })
}

/// a playlist revision's edit counter: its first four bytes, big-endian (the rest is a hash).
pub fn revision_counter(revision: &str) -> Option<u32> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(revision.trim()).ok()?;
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

/// a refusal with the first words of Spotify's answer (its error message, never a token).
async fn denied(status: u16, response: reqwest::Response) -> LibraryError {
    let text = response.text().await.unwrap_or_default();
    let message = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.pointer("/error/message").or_else(|| v.pointer("/errors/0/message")).and_then(Value::as_str).map(str::to_string))
        .unwrap_or(text);
    LibraryError::Denied { status, message: message.chars().take(160).collect() }
}

/// Liked Songs' pseudo playlist: `spotify:collection:tracks` today, `spotify:user:<id>:collection` before.
fn is_liked_songs(uri: &str) -> bool {
    uri.ends_with(":collection") || uri == "spotify:collection:tracks"
}

fn account_playlist(d: &Value) -> Option<AccountPlaylist> {
    if d.get("__typename").and_then(Value::as_str) != Some("Playlist") {
        return None;
    }
    let text = |p: &str| d.pointer(p).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let id = bare(&text("/uri"), "playlist");
    if id.is_empty() {
        return None;
    }
    Some(AccountPlaylist {
        id,
        name: text("/name"),
        description: text("/description"),
        owner_id: text("/ownerV2/data/id"),
        owner_name: text("/ownerV2/data/name"),
        owner_picture: widest(d.pointer("/ownerV2/data/avatar/sources")),
        picture: widest(d.pointer("/images/items/0/sources")),
        editable: d.pointer("/currentUserCapabilities/canEditItems").and_then(Value::as_bool).unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::airplay::SecretStore;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    struct OneSecret;
    impl SecretStore for OneSecret {
        fn get(&self, _: &str) -> Result<Option<String>, String> {
            Ok(Some("r".into()))
        }
        fn set(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    async fn server() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_token": "a", "expires_in": 3600})))
            .mount(&server).await;
        server
    }

    fn library(server: &MockServer, db: Option<Library>) -> SpotifyLibrary {
        let account = Arc::new(SpotifyAccount::new(&server.uri(), Some(Arc::new(OneSecret)), "a"));
        SpotifyLibrary::new(account, &server.uri(), &server.uri(), db)
    }

    fn variables(r: &Request) -> Value {
        let v = r.url.query_pairs().find(|(k, _)| k == "variables").map(|(_, v)| v.into_owned()).unwrap_or_default();
        serde_json::from_str(&v).unwrap_or(Value::Null)
    }

    fn track(i: usize) -> Value {
        json!({"__typename": "Track", "uri": format!("spotify:track:t{i}"), "name": format!("Song {i}"), "artists": {"items": [{"profile": {"name": "Artist"}}]},
               "albumOfTrack": {"name": "Album", "uri": "spotify:album:al"}, "trackDuration": {"totalMilliseconds": 200_000}})
    }

    #[tokio::test]
    async fn a_playlist_is_read_whole_with_uids() {
        let server = server().await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "fetchPlaylist"))
            .respond_with(|r: &Request| {
                let from = variables(r)["offset"].as_u64().unwrap() as usize;
                let items: Vec<Value> = (from..(from + 100).min(150)).map(|i| json!({"uid": format!("u{i}"), "itemV2": {"data": track(i)}})).collect();
                ResponseTemplate::new(200).set_body_json(json!({"data": {"playlistV2": {"__typename": "Playlist", "name": "Mine", "revisionId": "rev", "currentUserCapabilities": {"canEditItems": true}, "content": {"totalCount": 150, "items": items}}}}))
            })
            .expect(2)
            .mount(&server).await;
        let p = library(&server, None).playlist("p1").await.unwrap();
        assert_eq!((p.items.len(), p.total, p.whole(), p.editable), (150, 150, true, true));
        assert_eq!((p.items[149].uid.as_str(), p.items[149].track.id.as_str(), p.items[0].track.duration_s), ("u149", "t149", Some(200)));
    }

    #[tokio::test]
    async fn a_songs_radio_is_its_seed_playlist_read_whole() {
        let server = server().await;
        Mock::given(method("GET")).and(path("/inspiredby-mix/v2/seed_to_playlist/spotify:track:seed")).and(query_param("response-format", "json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"total": 1, "mediaItems": [{"uri": "spotify:playlist:radio1"}]})))
            .expect(1)
            .mount(&server).await;
        Mock::given(method("GET")).and(path("/inspiredby-mix/v2/seed_to_playlist/spotify:track:none"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"total": 0, "mediaItems": []})))
            .mount(&server).await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "fetchPlaylist"))
            .respond_with(|r: &Request| {
                assert_eq!(variables(r)["uri"], "spotify:playlist:radio1");
                let items: Vec<Value> = (0..50).map(|i| json!({"uid": format!("u{i}"), "itemV2": {"data": track(i)}})).collect();
                ResponseTemplate::new(200).set_body_json(json!({"data": {"playlistV2": {"__typename": "Playlist", "name": "Song 0 Radio", "content": {"totalCount": 50, "items": items}}}}))
            })
            .mount(&server).await;
        let lib = library(&server, None).with_spclient(&server.uri());
        let radio = lib.radio("seed").await.unwrap().unwrap();
        assert_eq!((radio.items.len(), radio.items[0].track.id.as_str()), (50, "t0"));
        assert!(lib.radio("none").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn the_library_lists_playlists_only() {
        let server = server().await;
        let playlist = |id: &str, edit: bool| json!({"item": {"data": {"__typename": "Playlist", "uri": format!("spotify:playlist:{id}"), "name": id, "revisionId": "r",
            "currentUserCapabilities": {"canEditItems": edit}, "ownerV2": {"data": {"id": "owner", "name": "Owner", "avatar": {"sources": [{"url": "small", "width": 64}, {"url": "big", "width": 300}]}}}}}});
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "libraryV3"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"me": {"libraryV3": {"totalCount": 3, "items": [
                {"item": {"data": {"__typename": "PseudoPlaylist", "uri": "spotify:user:me:collection", "count": 612}}}, playlist("a", true), playlist("b", false)]}}}})))
            .mount(&server).await;
        let all = library(&server, None).playlists().await.unwrap();
        assert_eq!(all.liked_songs, Some(612));
        assert!(is_liked_songs("spotify:collection:tracks"), "the uri the library answers with now");
        let list = all.playlists;
        assert_eq!(list.iter().map(|p| (p.id.as_str(), p.editable)).collect::<Vec<_>>(), [("a", true), ("b", false)]);
        assert_eq!(list[0].owner_picture.as_deref(), Some("big"));
    }

    #[tokio::test]
    async fn the_account_reads_its_name_and_largest_picture() {
        let server = server().await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "profileAttributes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"me": {"profile": {"uri": "spotify:user:u1", "username": "u1", "name": "Dee",
                "avatar": {"sources": [{"url": "small", "width": 64}, {"url": "big", "width": 300}]}}}}})))
            .mount(&server).await;
        let me = library(&server, None).me().await.unwrap();
        assert_eq!(me, AccountProfile { id: "u1".into(), name: "Dee".into(), picture: Some("big".into()) });
    }

    #[tokio::test]
    async fn a_busy_answer_holds_every_request_until_its_retry_after() {
        let server = server().await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "120"))
            .expect(1)
            .mount(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let db = Library::open(&crate::library::LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
        let lib = library(&server, Some(db.clone()));
        assert!(matches!(lib.search("x", 1).await, Err(LibraryError::Busy { .. })));
        assert!(matches!(lib.liked_songs().await, Err(LibraryError::Busy { .. })), "not asked again");
        let again = library(&server, Some(db));
        assert!(matches!(again.search("x", 1).await, Err(LibraryError::Busy { .. })), "remembered between runs");
    }

    #[tokio::test]
    async fn an_expired_token_is_renewed_once() {
        let server = server().await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).respond_with(ResponseTemplate::new(401)).expect(2).mount(&server).await;
        assert_eq!(library(&server, None).search("x", 1).await, Err(LibraryError::SignedOut));
    }

    #[tokio::test]
    async fn edits_post_the_web_players_variables() {
        let server = server().await;
        Mock::given(method("POST")).and(path("/pathfinder/v2/query"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"addItemsToPlaylist": {"__typename": "AddItemsToPlaylistPayload"}}})))
            .expect(3)
            .mount(&server).await;
        let lib = library(&server, None);
        lib.add("p", &["t1".into(), "t2".into()], &Place::After("u9".into())).await.unwrap();
        lib.remove("p", &["u1".into()]).await.unwrap();
        lib.move_items("p", &["u2".into()], &Place::Top).await.unwrap();
        let sent: Vec<Value> = server.received_requests().await.unwrap().iter().filter(|r| r.method.as_str() == "POST" && r.url.path().contains("pathfinder")).map(|r| serde_json::from_slice(&r.body).unwrap()).collect();
        assert_eq!(sent[0]["operationName"], "addToPlaylist");
        assert_eq!(sent[0]["variables"], json!({"playlistUri": "spotify:playlist:p", "playlistItemUris": ["spotify:track:t1", "spotify:track:t2"], "newPosition": {"moveType": "AFTER_UID", "fromUid": "u9"}, "interactionId": null}));
        assert_eq!(sent[1]["variables"], json!({"playlistUri": "spotify:playlist:p", "uids": ["u1"]}));
        assert_eq!(sent[2]["variables"]["newPosition"]["moveType"], "TOP_OF_PLAYLIST");
    }

    #[tokio::test]
    async fn a_playlist_is_made_then_listed_and_removed() {
        let server = server().await;
        Mock::given(method("POST")).and(path("/playlist/v2/playlist"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"uri": "spotify:playlist:new1", "revision": "AAAA"})))
            .expect(1).mount(&server).await;
        Mock::given(method("POST")).and(path("/playlist/v2/user/me%20x/rootlist/changes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(2).mount(&server).await;
        let lib = library(&server, None).with_spclient(&server.uri());
        assert_eq!(lib.create_playlist("me x", "Navia test").await.unwrap(), "new1");
        lib.remove_playlist("me x", "new1").await.unwrap();
        let sent: Vec<Value> = server.received_requests().await.unwrap().iter().filter(|r| r.url.path().contains("rootlist")).map(|r| serde_json::from_slice(&r.body).unwrap()).collect();
        assert_eq!(sent[0]["deltas"][0]["ops"][0]["add"]["items"][0]["uri"], "spotify:playlist:new1");
        assert_eq!(sent[1]["deltas"][0]["ops"][0]["rem"]["items"][0]["uri"], "spotify:playlist:new1");
    }

    #[tokio::test]
    async fn a_playlist_goes_private_off_the_profile_and_public_again() {
        let server = server().await;
        let base = "/playlist-permission/v1/playlist/p1/permission/base";
        Mock::given(method("GET")).and(path(base)).respond_with(ResponseTemplate::new(200).set_body_json(json!({"revision": "r1", "permissionLevel": "VIEWER"}))).mount(&server).await;
        Mock::given(method("POST")).and(path(base)).respond_with(ResponseTemplate::new(200)).expect(2).mount(&server).await;
        Mock::given(method("GET")).and(path("/playlist/v2/playlist/p1/metadata"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"capabilities": {"canAdministratePermissions": true}})))
            .mount(&server).await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "profileAttributes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"me": {"profile": {"uri": "spotify:user:u1", "username": "u1", "name": "Dee"}}}})))
            .mount(&server).await;
        Mock::given(method("POST")).and(path("/playlist/v2/user/u1/rootlist/changes")).respond_with(ResponseTemplate::new(200).set_body_json(json!({}))).expect(1).mount(&server).await;
        let lib = library(&server, None).with_spclient(&server.uri());
        assert_eq!(lib.visibility("p1").await.unwrap(), Visibility { public: true, can_change: true });
        lib.set_public("p1", false).await.unwrap();
        lib.set_public("p1", true).await.unwrap();
        let sent: Vec<Value> = server.received_requests().await.unwrap().iter().filter(|r| r.method.as_str() == "POST" && !r.url.path().ends_with("token")).map(|r| serde_json::from_slice(&r.body).unwrap()).collect();
        assert_eq!(sent[0], json!({"revision": "r1", "permissionLevel": "BLOCKED"}));
        let op = &sent[1]["deltas"][0]["ops"][0];
        assert_eq!((op["kind"].clone(), op["updateItemAttributes"]["item"]["uri"].clone()), (json!(5), json!("spotify:playlist:p1")));
        assert_eq!(op["updateItemAttributes"]["newAttributes"]["values"]["public"], false);
        assert_eq!(sent[2], json!({"revision": "r1", "permissionLevel": "VIEWER"}));
    }

    #[tokio::test]
    async fn search_reads_tracks_with_their_length() {
        let server = server().await;
        Mock::given(method("GET")).and(path("/pathfinder/v1/query")).and(query_param("operationName", "searchTracks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"searchV2": {"tracksV2": {"items": [{"item": {"data": {
                "__typename": "Track", "uri": "spotify:track:af", "name": "Africa", "artists": {"items": [{"profile": {"name": "TOTO"}}]}, "albumOfTrack": {"name": "Toto IV", "uri": "spotify:album:x"}, "duration": {"totalMilliseconds": 295_000}}}}]}}}})))
            .mount(&server).await;
        let found = library(&server, None).search("isrc:USSM19801941", 1).await.unwrap();
        assert_eq!((found[0].id.as_str(), found[0].duration_s), ("af", Some(295)));
    }
}
