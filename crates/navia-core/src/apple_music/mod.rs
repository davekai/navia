//! Apple Music's public catalog, read the way its web player reads it, for the editorial art of library artists and
//! albums: still banners, text logos and motion art (see [`art`]). asked only while the artist or album art setting is
//! on. requests carry the web player's public token, its origin and Navia's User-Agent, nothing about the user or the
//! server. the token is kept in the library and never logged.

pub mod art;
pub mod fit;
pub mod hls;
mod matching;
pub mod motion;

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use tokio::time::Instant;

use crate::library::Library;

pub const APPLE_SITE: &str = "https://music.apple.com";
pub const APPLE_API: &str = "https://amp-api.music.apple.com";
/// the catalog asked. editorial art is the same in every storefront, and this one has the most artists.
pub const STOREFRONT: &str = "us";

/// the web player's token says it was issued for the web player.
const TOKEN_ISSUER: &str = "AMPWebPlay";
/// where the token is kept in the library's `meta`, as "<expiry, Unix seconds> <token>".
const TOKEN_KEY: &str = "apple_music.token";
/// a kept token is renewed this long before it expires.
const TOKEN_MARGIN_SECS: i64 = 24 * 3600;
/// at most four requests a second.
const PACE: Duration = Duration::from_millis(250);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// the player's script is several megabytes.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(30);
/// wait after Apple limits requests, doubling while it keeps doing so. a longer `Retry-After` wins.
const BACKOFF_FIRST: Duration = Duration::from_secs(10);
const BACKOFF_MAX: Duration = Duration::from_secs(10 * 60);
/// ISRCs asked in one catalog request.
pub(crate) const ISRC_BATCH: usize = 5;
const SEARCH_LIMIT: u32 = 10;
const ARTIST_ALBUMS_LIMIT: u32 = 100;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AppleError {
    #[error("waiting after Apple Music limited requests")]
    BackingOff,
    #[error("Apple Music limited requests")]
    Limited,
    #[error("Apple Music took too long")]
    Timeout,
    #[error("couldn't reach Apple Music: {0}")]
    Connection(String),
    #[error("Apple Music answered HTTP {0}")]
    Http(u16),
    #[error("no Apple Music web token: {0}")]
    Token(String),
    #[error("unreadable answer from Apple Music: {0}")]
    Parse(String),
}

/// the Appearance switches: Apple art for artists (banners, logos, motion) and for albums (motion covers). both on by
/// default. a kind that is off is never asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtSwitches {
    pub artists: bool,
    pub albums: bool,
}

impl ArtSwitches {
    pub fn allows(self, kind: art::ArtKind) -> bool {
        match kind {
            art::ArtKind::Artist => self.artists,
            art::ArtKind::Album => self.albums,
        }
    }
}

impl Default for ArtSwitches {
    fn default() -> Self {
        Self { artists: true, albums: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
    jwt: String,
    /// Unix seconds.
    expires: i64,
}

impl Token {
    fn usable(&self, now: i64) -> bool {
        self.expires - TOKEN_MARGIN_SECS > now
    }
}

#[derive(Default)]
struct Limits {
    blocked_until: Option<Instant>,
    backoff: Option<Duration>,
}

/// an image template from the catalog: `{w}`, `{h}`, `{c}` and `{f}` are filled in to fetch it at a size.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ImageRef {
    pub url: String,
    /// the source's size, the largest that can be asked for.
    pub width: u32,
    pub height: u32,
}

/// what the catalog has for one artist or album.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Editorial {
    pub still: Option<ImageRef>,
    pub logo: Option<ImageRef>,
    pub motion: Option<String>,
    pub frame: Option<ImageRef>,
    /// the whole picture a cropped still is cut from.
    pub uncropped: Option<ImageRef>,
    /// the album's 3:4 motion cover and its first frame.
    pub tall: Option<String>,
    pub tall_frame: Option<ImageRef>,
    /// the artist's own picture, the one Apple's About sheet shows.
    pub portrait: Option<ImageRef>,
}

/// a catalog song from an ISRC lookup, with its artists and albums in credit order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CatalogSong {
    pub artist_name: String,
    pub album_name: String,
    pub artist_ids: Vec<String>,
    pub album_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CatalogItem {
    pub id: String,
    pub name: String,
    /// an album's artist credit, empty for an artist.
    pub artist_name: String,
}

/// the catalog, paced, with Apple's limits honored. one per process, see [`AppleMusic::shared`].
pub struct AppleMusic {
    site: String,
    api: String,
    http: OnceLock<reqwest::Client>,
    token: tokio::sync::Mutex<Option<Token>>,
    pacer: crate::pacer::Pacer,
    limits: Mutex<Limits>,
    switches: Mutex<ArtSwitches>,
    /// lookups someone is waiting for, which prefetches wait behind.
    foreground: std::sync::atomic::AtomicUsize,
    /// one prefetch at a time.
    prefetching: tokio::sync::Semaphore,
}

tokio::task_local! {
    /// set around a prefetch, whose catalog requests yield to lookups someone is waiting for, until someone waits for
    /// this one (the flag set): then it goes ahead as theirs.
    pub(crate) static PREFETCH: std::sync::Arc<std::sync::atomic::AtomicBool>;
}

/// how often a prefetch checks whether lookups someone is waiting for are done.
const PREFETCH_YIELD: Duration = Duration::from_millis(50);

/// counts a lookup someone is waiting for while it lives.
pub(crate) struct Foreground<'a>(&'a AppleMusic);

impl Drop for Foreground<'_> {
    fn drop(&mut self) {
        self.0.foreground.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl AppleMusic {
    pub fn new(site: impl Into<String>, api: impl Into<String>) -> Self {
        Self {
            site: site.into().trim_end_matches('/').to_string(),
            api: api.into().trim_end_matches('/').to_string(),
            http: OnceLock::new(),
            token: tokio::sync::Mutex::new(None),
            pacer: crate::pacer::Pacer::new(PACE),
            limits: Mutex::default(),
            switches: Mutex::new(ArtSwitches::default()),
            foreground: std::sync::atomic::AtomicUsize::new(0),
            prefetching: tokio::sync::Semaphore::new(1),
        }
    }

    /// marks a lookup someone is waiting for, unless it's a prefetch.
    pub(crate) fn foreground(&self) -> Option<Foreground<'_>> {
        if PREFETCH.try_with(|_| ()).is_ok() {
            return None;
        }
        self.foreground.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(Foreground(self))
    }

    pub(crate) async fn prefetch_turn(&self) -> Option<tokio::sync::SemaphorePermit<'_>> {
        self.prefetching.acquire().await.ok()
    }

    /// the instance the apps use.
    pub fn shared() -> &'static AppleMusic {
        static SHARED: OnceLock<AppleMusic> = OnceLock::new();
        SHARED.get_or_init(|| AppleMusic::new(APPLE_SITE, APPLE_API))
    }

    /// test hook for another pace.
    pub fn with_pace(mut self, pace: Duration) -> Self {
        self.pacer.pace = pace;
        self
    }

    /// the apps set these from their Appearance settings, at launch and on every change.
    pub fn set_switches(&self, switches: ArtSwitches) {
        *self.switches.lock().unwrap() = switches;
    }

    pub fn switches(&self) -> ArtSwitches {
        *self.switches.lock().unwrap()
    }

    fn http(&self) -> &reqwest::Client {
        self.http.get_or_init(|| crate::client::public_http(CONNECT_TIMEOUT))
    }

    /// a usable token: the one in memory, else the one kept in the library, else a new one from the web player.
    async fn token(&self, db: &Library, deadline: Instant) -> Result<String, AppleError> {
        let now = crate::dates::now_ms() / 1000;
        let mut held = self.token.lock().await;
        if let Some(token) = held.as_ref().filter(|t| t.usable(now)) {
            return Ok(token.jwt.clone());
        }
        if let Some(token) = db.meta(TOKEN_KEY).ok().flatten().and_then(|v| kept_token(&v)).filter(|t| t.usable(now)) {
            *held = Some(token.clone());
            return Ok(token.jwt);
        }
        let token = self.fetch_token(deadline).await?;
        if !token.usable(now) {
            return Err(AppleError::Token("the web player's token has expired".into()));
        }
        let _ = db.set_meta(TOKEN_KEY, Some(&format!("{} {}", token.expires, token.jwt)));
        *held = Some(token.clone());
        Ok(token.jwt)
    }

    /// forgets a token Apple refused, unless another request already replaced it.
    async fn drop_token(&self, db: &Library, refused: &str) {
        let mut held = self.token.lock().await;
        if held.as_ref().is_some_and(|t| t.jwt == refused) {
            *held = None;
        }
        if db.meta(TOKEN_KEY).ok().flatten().and_then(|v| kept_token(&v)).is_some_and(|t| t.jwt == refused) {
            let _ = db.set_meta(TOKEN_KEY, None);
        }
    }

    async fn fetch_token(&self, deadline: Instant) -> Result<Token, AppleError> {
        // any page names the player's script, and a missing one is the smallest.
        let page = self.text(&format!("{}/{STOREFRONT}/404", self.site), deadline, REQUEST_TIMEOUT).await?;
        let script = player_script(&page).ok_or_else(|| AppleError::Token("no player script on the page".into()))?;
        let js = self.text(&format!("{}{script}", self.site), deadline, SCRIPT_TIMEOUT).await?;
        web_token(&js).ok_or_else(|| AppleError::Token("no token in the player script".into()))
    }

    /// a page or script from the web player's site. its missing-page answer counts, since it carries the script.
    async fn text(&self, url: &str, deadline: Instant, timeout: Duration) -> Result<String, AppleError> {
        let at = self.turn(deadline).await?;
        tokio::time::sleep_until(at).await;
        let left = deadline.saturating_duration_since(Instant::now()).min(timeout);
        let send = async {
            let response = self.http().get(url).send().await.map_err(|e| AppleError::Connection(e.without_url().to_string()))?;
            let status = response.status();
            if !status.is_success() && status != reqwest::StatusCode::NOT_FOUND {
                return Err(AppleError::Http(status.as_u16()));
            }
            response.text().await.map_err(|e| AppleError::Connection(e.without_url().to_string()))
        };
        tokio::time::timeout(left, send).await.map_err(|_| AppleError::Timeout)?
    }

    /// the next request's turn, or an error while Apple's limit lasts or when it would come after `deadline`.
    async fn turn(&self, deadline: Instant) -> Result<Instant, AppleError> {
        let blocked = || self.limits.lock().unwrap().blocked_until.is_some_and(|until| Instant::now() < until);
        if PREFETCH.try_with(|wanted| !wanted.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
            while self.foreground.load(std::sync::atomic::Ordering::Relaxed) > 0 && !blocked() {
                if Instant::now() + PREFETCH_YIELD >= deadline {
                    return Err(AppleError::Timeout);
                }
                tokio::time::sleep(PREFETCH_YIELD).await;
            }
        }
        if blocked() {
            return Err(AppleError::BackingOff);
        }
        self.pacer.claim(deadline).await.ok_or(AppleError::Timeout)
    }

    /// one catalog GET (`path` after `/v1/catalog/<storefront>`), with a new token once if Apple refuses the one held.
    pub(crate) async fn get(&self, db: &Library, path: &str, query: &[(&str, String)], deadline: Instant) -> Result<Value, AppleError> {
        let mut url = url::Url::parse(&format!("{}/v1/catalog/{STOREFRONT}{path}", self.api)).map_err(|e| AppleError::Connection(e.to_string()))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query.iter().map(|(k, v)| (*k, v.as_str())));
        }
        let mut refused = false;
        loop {
            let token = self.token(db, deadline).await?;
            match self.send(&url, &token, deadline).await {
                Err(AppleError::Http(401 | 403)) if !refused => {
                    refused = true;
                    self.drop_token(db, &token).await;
                }
                other => return other,
            }
        }
    }

    async fn send(&self, url: &url::Url, token: &str, deadline: Instant) -> Result<Value, AppleError> {
        let at = self.turn(deadline).await?;
        tokio::time::sleep_until(at).await;
        let left = deadline.saturating_duration_since(Instant::now()).min(REQUEST_TIMEOUT);
        if left.is_zero() {
            return Err(AppleError::Timeout);
        }
        let send = async {
            let response = self
                .http()
                .get(url.clone())
                .bearer_auth(token)
                .header(reqwest::header::ORIGIN, &self.site)
                .send()
                .await
                .map_err(|e| (AppleError::Connection(e.without_url().to_string()), None))?;
            let status = response.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Err((AppleError::Limited, crate::client::native::retry_after(&response)));
            }
            if !status.is_success() {
                return Err((AppleError::Http(status.as_u16()), None));
            }
            response.json::<Value>().await.map_err(|e| (AppleError::Parse(e.without_url().to_string()), None))
        };
        let result = tokio::time::timeout(left, send).await.unwrap_or(Err((AppleError::Timeout, None)));
        let mut limits = self.limits.lock().unwrap();
        match result {
            Ok(body) => {
                *limits = Limits::default();
                Ok(body)
            }
            Err((AppleError::Limited, asked)) => {
                let wait = limits.backoff.map_or(BACKOFF_FIRST, |b| (b * 2).min(BACKOFF_MAX));
                limits.backoff = Some(wait);
                limits.blocked_until = Some(Instant::now() + asked.map_or(wait, |a| a.max(wait).min(BACKOFF_MAX)));
                tracing::info!(?wait, "Apple Music limited requests, its art waits meanwhile");
                Err(AppleError::Limited)
            }
            Err((e, _)) => Err(e),
        }
    }

    /// catalog songs carrying these ISRCs, with their artists and albums.
    pub(crate) async fn songs_by_isrc(&self, db: &Library, isrcs: &[String], deadline: Instant) -> Result<Vec<CatalogSong>, AppleError> {
        if isrcs.is_empty() {
            return Ok(Vec::new());
        }
        let query = [("filter[isrc]", isrcs.join(",")), ("fields[songs]", "artistName,albumName".to_string())];
        let body = listed(self.get(db, "/songs", &query, deadline).await)?;
        let ids = |song: &Value, kind: &str| -> Vec<String> {
            song.pointer(&format!("/relationships/{kind}/data")).and_then(Value::as_array).map(|list| list.iter().filter_map(|i| i.get("id").and_then(Value::as_str)).map(str::to_string).collect()).unwrap_or_default()
        };
        Ok(data(&body)
            .iter()
            .map(|song| CatalogSong {
                artist_name: text(song, "artistName"),
                album_name: text(song, "albumName"),
                artist_ids: ids(song, "artists"),
                album_ids: ids(song, "albums"),
            })
            .collect())
    }

    /// catalog albums with any of these barcodes.
    pub(crate) async fn albums_by_upc(&self, db: &Library, upcs: &[String], deadline: Instant) -> Result<Vec<CatalogItem>, AppleError> {
        if upcs.is_empty() {
            return Ok(Vec::new());
        }
        let body = listed(self.get(db, "/albums", &[("filter[upc]", upcs.join(",")), ("fields[albums]", "name,artistName".to_string())], deadline).await)?;
        Ok(items(data(&body)))
    }

    /// `kind` is `artists` or `albums`.
    pub(crate) async fn search(&self, db: &Library, kind: &str, term: &str, deadline: Instant) -> Result<Vec<CatalogItem>, AppleError> {
        let query = [("term", term.to_string()), ("types", kind.to_string()), ("limit", SEARCH_LIMIT.to_string())];
        let body = listed(self.get(db, "/search", &query, deadline).await)?;
        let found = body.pointer(&format!("/results/{kind}/data")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        Ok(items(found))
    }

    /// the names of an artist's albums in the catalog, singles and EPs included.
    pub(crate) async fn artist_album_names(&self, db: &Library, artist: &str, deadline: Instant) -> Result<Vec<String>, AppleError> {
        let body = listed(self.get(db, &format!("/artists/{artist}/albums"), &[("limit", ARTIST_ALBUMS_LIMIT.to_string()), ("fields[albums]", "name".to_string())], deadline).await)?;
        Ok(items(data(&body)).into_iter().map(|a| a.name).collect())
    }

    /// an artist's editorial art: the centered still banner (or a crop of the hero picture), the trimmed color logo and
    /// the full-screen motion art.
    pub(crate) async fn artist_editorial(&self, db: &Library, artist: &str, deadline: Instant) -> Result<Editorial, AppleError> {
        let body = self.get(db, &format!("/artists/{artist}"), &[("extend", "editorialArtwork,editorialVideo,hero".to_string())], deadline).await?;
        let portrait = image_ref(data(&body).first().and_then(|d| d.pointer("/attributes/artwork")));
        Ok(Editorial { portrait, ..editorial(&body, "motionArtistFullscreen16x9", None) })
    }

    /// an album's motion covers, square and 3:4.
    pub(crate) async fn album_editorial(&self, db: &Library, album: &str, deadline: Instant) -> Result<Editorial, AppleError> {
        let body = self.get(db, &format!("/albums/{album}"), &[("extend", "editorialVideo".to_string())], deadline).await?;
        Ok(editorial(&body, "motionDetailSquare", Some("motionDetailTall")))
    }
}

/// a list Apple answers 404 for (an artist with no albums) is an empty one.
fn listed(answer: Result<Value, AppleError>) -> Result<Value, AppleError> {
    match answer {
        Err(AppleError::Http(404)) => Ok(Value::Null),
        other => other,
    }
}

fn data(body: &Value) -> &[Value] {
    body.get("data").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn text(item: &Value, field: &str) -> String {
    item.pointer(&format!("/attributes/{field}")).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn items(list: &[Value]) -> Vec<CatalogItem> {
    list.iter()
        .filter_map(|i| Some(CatalogItem { id: i.get("id")?.as_str()?.to_string(), name: text(i, "name"), artist_name: text(i, "artistName") }))
        .filter(|i| !i.id.is_empty())
        .collect()
}

fn image_ref(value: Option<&Value>) -> Option<ImageRef> {
    let value = value?;
    let url = value.get("url")?.as_str()?.to_string();
    let size = |k: &str| value.get(k).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
    (url.contains("{w}") && url.contains("{h}")).then_some(ImageRef { url, width: size("width")?, height: size("height")? })
}

/// many artists have no still banner, only a hero picture with crops the catalog makes on request.
/// the banner is its `vf` crop, at the still banner's 2:1, given with the whole picture.
fn hero_banner(attrs: &Value) -> Option<(ImageRef, ImageRef)> {
    let art = attrs.get("hero")?.get(0)?.get("content")?.get(0)?.get("artwork")?;
    let crops = art.get("recommendedCropCodes")?.as_array()?;
    if !crops.iter().any(|c| c.as_str() == Some(HERO_CROP)) {
        return None;
    }
    let image = image_ref(Some(art))?;
    let url = image.url.replacen("{h}bb.", &format!("{{h}}{HERO_CROP}."), 1).replacen("{h}{c}.", &format!("{{h}}{HERO_CROP}."), 1);
    url.contains(&format!("{{h}}{HERO_CROP}.")).then(|| (ImageRef { url, width: image.width, height: (image.width / 2).max(1) }, image))
}

const HERO_CROP: &str = "vf";

fn editorial(body: &Value, motion_key: &str, tall_key: Option<&str>) -> Editorial {
    let Some(attrs) = data(body).first().and_then(|d| d.get("attributes")) else { return Editorial::default() };
    let art = attrs.get("editorialArtwork");
    let motion_of = |key: &str| -> (Option<String>, Option<ImageRef>) {
        let video = attrs.get("editorialVideo").and_then(|v| v.get(key));
        let url = video.and_then(|v| v.get("video")).and_then(Value::as_str).filter(|u| u.starts_with("https://")).map(str::to_string);
        let frame = url.as_ref().and_then(|_| image_ref(video.and_then(|v| v.get("previewFrame"))));
        (url, frame)
    };
    let (motion, frame) = motion_of(motion_key);
    let (tall, tall_frame) = tall_key.map(motion_of).unwrap_or_default();
    let (still, uncropped) = match image_ref(art.and_then(|a| a.get("centeredFullscreenBackground"))) {
        Some(still) => (Some(still), None),
        None => hero_banner(attrs).map_or((None, None), |(crop, whole)| (Some(crop), Some(whole))),
    };
    Editorial {
        still,
        uncropped,
        logo: image_ref(art.and_then(|a| a.get("musicContentColorLogoTrimmed"))),
        frame,
        motion,
        tall,
        tall_frame,
        portrait: None,
    }
}

/// the player's script on a web player page: `src="/assets/index~<hash>.js"`.
fn player_script(page: &str) -> Option<&str> {
    let start = page.find("src=\"/assets/index~")? + "src=\"".len();
    let end = start + page[start..].find('"')?;
    let path = &page[start..end];
    path.ends_with(".js").then_some(path)
}

/// the web player's token in its script: the JWT issued for it, with its expiry.
fn web_token(js: &str) -> Option<Token> {
    let jwt_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let mut rest = js;
    while let Some(at) = rest.find("eyJ") {
        let candidate = &rest[at..];
        let end = candidate.find(|c: char| !jwt_char(c)).unwrap_or(candidate.len());
        let jwt = &candidate[..end];
        rest = &candidate[end.max(3)..];
        let parts: Vec<&str> = jwt.split('.').collect();
        if parts.len() != 3 || parts.iter().any(|p| p.len() < 20) {
            continue;
        }
        let Some(claims) = URL_SAFE_NO_PAD.decode(parts[1].trim_end_matches('=')).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
        if claims.get("iss").and_then(Value::as_str) != Some(TOKEN_ISSUER) {
            continue;
        }
        let Some(expires) = claims.get("exp").and_then(Value::as_i64) else { continue };
        return Some(Token { jwt: jwt.to_string(), expires });
    }
    None
}

fn kept_token(value: &str) -> Option<Token> {
    let (expires, jwt) = value.split_once(' ')?;
    Some(Token { jwt: jwt.trim().to_string(), expires: expires.parse().ok()? }).filter(|t| !t.jwt.is_empty())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn an_artist_without_a_still_banner_gets_its_hero_crop() {
        let hero = |crops: serde_json::Value| serde_json::json!({"data": [{"attributes": {"editorialArtwork": {}, "hero": [{"content": [{"artwork": {
            "url": "https://is1-ssl.mzstatic.com/image/thumb/a/b.png/{w}x{h}bb.jpg", "width": 3975, "height": 3975, "recommendedCropCodes": crops}}]}]}}]});
        let found = editorial(&hero(serde_json::json!(["va", "vf"])), "motionArtistFullscreen16x9", None);
        let (still, whole) = (found.still.expect("the hero crop"), found.uncropped.expect("the whole hero"));
        assert_eq!((still.url.as_str(), still.width, still.height), ("https://is1-ssl.mzstatic.com/image/thumb/a/b.png/{w}x{h}vf.jpg", 3975, 1987));
        assert_eq!((whole.url.as_str(), whole.width, whole.height), ("https://is1-ssl.mzstatic.com/image/thumb/a/b.png/{w}x{h}bb.jpg", 3975, 3975), "the tone's source");
        assert!(editorial(&hero(serde_json::json!(["va"])), "motionArtistFullscreen16x9", None).still.is_none(), "no banner crop, no banner");
    }
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// a web player token for tests, issued for the web player, expiring at `exp`.
    pub(crate) fn jwt(exp: i64) -> String {
        let part = |v: Value| URL_SAFE_NO_PAD.encode(serde_json::to_vec(&v).unwrap());
        format!("{}.{}.{}", part(serde_json::json!({"alg": "ES256", "typ": "JWT", "kid": "TESTKEY000"})), part(serde_json::json!({"iss": TOKEN_ISSUER, "iat": 1, "exp": exp})), "s".repeat(40))
    }

    /// serves the web player's page and script with a token, so `get` can run.
    pub(crate) async fn serve_token(server: &MockServer, token: &str) {
        Mock::given(method("GET")).and(path("/us/404")).respond_with(ResponseTemplate::new(404).set_body_string(r#"<script type="module" crossorigin src="/assets/index~AbC123.js"></script>"#)).mount(server).await;
        let script = format!("var a=\"eyJhbGciOiJub25lIn0.eyJpc3MiOiJvdGhlciJ9.xxxxxxxxxxxxxxxxxxxxxxxxx\";const t=\"{token}\";");
        Mock::given(method("GET")).and(path("/assets/index~AbC123.js")).respond_with(ResponseTemplate::new(200).set_body_string(script)).mount(server).await;
    }

    pub(crate) fn library() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let db = Library::open(&crate::library::LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        (dir, db)
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[test]
    fn the_web_players_token_is_found_in_its_script() {
        let token = jwt(4_000_000_000);
        let js = format!("x=\"eyJhbGciOiJub25lIn0.eyJpc3MiOiJvdGhlciJ9.xxxxxxxxxxxxxxxxxxxxxxxxx\";y=\"{token}\"");
        assert_eq!(web_token(&js), Some(Token { jwt: token, expires: 4_000_000_000 }), "another issuer's token is passed over");
        assert_eq!(player_script(r#"<link href="/assets/a.css"><script src="/assets/index~Zz9.js"></script>"#), Some("/assets/index~Zz9.js"));
    }

    #[tokio::test]
    async fn a_refused_token_is_replaced_once_and_kept_in_the_library() {
        let server = MockServer::start().await;
        let (_dir, db) = library();
        let stale = jwt(4_000_000_000);
        db.set_meta(TOKEN_KEY, Some(&format!("4000000000 {stale}"))).unwrap();
        let fresh = jwt(4_100_000_000);
        serve_token(&server, &fresh).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/artists/1")).and(header("authorization", format!("Bearer {fresh}").as_str())).and(header("origin", server.uri().as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [{"id": "1"}]}))).mount(&server).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/artists/1")).respond_with(ResponseTemplate::new(401)).mount(&server).await;
        let apple = AppleMusic::new(server.uri(), server.uri()).with_pace(Duration::from_millis(1));
        let body = apple.get(&db, "/artists/1", &[], later()).await.unwrap();
        assert_eq!(body["data"][0]["id"], "1");
        assert_eq!(db.meta(TOKEN_KEY).unwrap(), Some(format!("4100000000 {fresh}")));
    }

    #[tokio::test]
    async fn a_limit_from_apple_holds_every_request_back() {
        let server = MockServer::start().await;
        let (_dir, db) = library();
        serve_token(&server, &jwt(4_000_000_000)).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/artists/1")).respond_with(ResponseTemplate::new(429)).mount(&server).await;
        let apple = AppleMusic::new(server.uri(), server.uri()).with_pace(Duration::from_millis(1));
        assert_eq!(apple.get(&db, "/artists/1", &[], later()).await, Err(AppleError::Limited));
        assert_eq!(apple.get(&db, "/artists/2", &[], later()).await, Err(AppleError::BackingOff));
        let asked = server.received_requests().await.unwrap().iter().filter(|r| r.url.path().starts_with("/v1/")).count();
        assert_eq!(asked, 1);
    }
}
