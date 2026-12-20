//! Cover art with a disk cache. Each image also yields a tint and a pre-blurred glow, since neither GPUI
//! nor SwiftUI blurs cheaply at draw time.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{ImageBuffer, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Semaphore, SemaphorePermit};

use crate::client::Client;
use crate::error::{Error, Result};

mod animated;
pub mod colors;
pub mod homepage;
pub mod page;
pub use animated::AnimatedArt;
pub use colors::ArtColors;
pub use page::PhotoField;
use animated::Sniff;

/// The artwork cache's size limit. Images average about 70 KB, so this holds around 30,000,
/// enough for every cover and photo of a large library at the sizes the apps ask for, so art
/// doesn't reload while browsing.
pub const DEFAULT_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Concurrent server fetches: a browser's per-host limit, still gentle on shared servers.
const MAX_CONCURRENT_FETCHES: usize = 6;
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// how long an image the server marked `no-store` is reused before it's asked for again. Navidrome
/// sends its no-cover placeholder that way, so a cover added later shows up within this.
pub const NO_STORE_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// remembers the images seen marked `no-store` (length and md5 per line), so copies cached before
/// they were recognized are dropped when next read.
const NO_STORE_LIST: &str = "no-store.txt";
/// file name start of the shared copies of `no-store` images.
const NO_STORE_PREFIX: &str = "no-store-";
/// an original can be several megabytes, so it gets longer than a sized image.
const ORIGINAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);
const BUSY_WAITS: [std::time::Duration; 2] = [std::time::Duration::from_millis(400), std::time::Duration::from_millis(1200)];
const BUSY_WAIT_CAP: std::time::Duration = std::time::Duration::from_secs(5);
const WEB_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const WEB_ENDPOINT: &str = "a web image";
/// web images wider than this are kept with their size read from the header and no tint: only small ones are read for
/// color, and decoding a 4K banner whole just for its size costs tens of MB for a moment.
const WEB_TINT_MAX_WIDTH: u32 = 640;
/// enough of a homepage to hold its head and icon tags.
const HOMEPAGE_HEAD_BYTES: usize = 256 * 1024;

pub const COVER_STEPS: [u32; 5] = [128, 256, 512, 1024, 2048];

fn ico_as_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Ico).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

pub fn cover_step(pixels: u32) -> u32 {
    let largest = COVER_STEPS[COVER_STEPS.len() - 1];
    COVER_STEPS.into_iter().find(|step| *step >= pixels).unwrap_or(largest)
}

fn is_whole_source(cover: &CoverArt, step: u32) -> bool {
    cover.width.max(cover.height) < step - step / 64
}

#[derive(Clone, Debug)]
pub struct ArtworkConfig {
    pub dir: PathBuf,
    /// Cache size limit. Oldest files go first when it's exceeded.
    pub max_bytes: u64,
}

/// A cached cover image and what was derived from it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CoverArt {
    /// always beside the sidecar, never read from it.
    #[serde(skip)]
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// Dominant color of the art, as RGB.
    pub tint: [u8; 3],
    /// read when the image is decoded at [`colors::SOURCE_SIDE`] or more, else on the first [`ArtworkCache::colors`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<ArtColors>,
    /// the server said not to store it (Navidrome's no-cover placeholder): show it, but ask again
    /// after [`NO_STORE_TTL`], since a real cover may have been added by then.
    #[serde(skip)]
    pub placeholder: bool,
}

/// A pre-blurred glow image, stored as a PNG.
#[derive(Clone, Debug)]
pub struct GlowImage {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone)]
pub struct ArtworkCache {
    inner: Arc<Inner>,
}

struct Inner {
    client: Client,
    config: ArtworkConfig,
    limit: Semaphore,
    keys: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Bytes written since the folder was last measured. The first write measures it.
    since_trim: AtomicU64,
    /// images the server said not to store, by file base, until they expire.
    unstored: std::sync::Mutex<HashMap<PathBuf, (CoverArt, std::time::Instant)>>,
    /// length and md5 of each image seen marked `no-store`.
    no_store: std::sync::Mutex<HashSet<(u64, String)>>,
    /// covers whose failure was already logged, so a broken one is reported once per run.
    failed: std::sync::Mutex<HashSet<String>>,
    /// one animated cover decodes at a time, so only one cover's full-size frames are in memory.
    decode: Semaphore,
    /// for images from public addresses, never with the server's login.
    web: std::sync::OnceLock<reqwest::Client>,
    /// where each homepage icon was loaded from, by file base, once read.
    icon_sources: std::sync::Mutex<HashMap<PathBuf, String>>,
}

pub(crate) struct KeyLock<'a> {
    keys: &'a std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    key: String,
    pub(crate) lock: Arc<Mutex<()>>,
}

impl<'a> KeyLock<'a> {
    pub(crate) fn take(keys: &'a std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>, key: &str) -> Self {
        let lock = keys.lock().unwrap().entry(key.to_string()).or_default().clone();
        Self { keys, key: key.to_string(), lock }
    }
}

impl Drop for KeyLock<'_> {
    fn drop(&mut self) {
        let mut keys = self.keys.lock().unwrap();
        if Arc::strong_count(&self.lock) == 2 {
            keys.remove(&self.key);
        }
    }
}

impl ArtworkCache {
    pub fn new(client: Client, config: ArtworkConfig) -> Result<Self> {
        std::fs::create_dir_all(&config.dir)?;
        let no_store = read_no_store(&config.dir.join(NO_STORE_LIST));
        Ok(Self {
            inner: Arc::new(Inner {
                client,
                config,
                limit: Semaphore::new(MAX_CONCURRENT_FETCHES),
                keys: Default::default(),
                since_trim: AtomicU64::new(u64::MAX / 2),
                unstored: Default::default(),
                no_store: std::sync::Mutex::new(no_store),
                failed: Default::default(),
                decode: Semaphore::new(1),
                web: std::sync::OnceLock::new(),
                icon_sources: Default::default(),
            }),
        })
    }

    fn key_lock(&self, key: &str) -> KeyLock<'_> {
        KeyLock::take(&self.inner.keys, key)
    }

    fn file_base(&self, cover_art_id: &str, size: Option<u32>) -> PathBuf {
        let tag = size.map(|s| s.to_string()).unwrap_or_else(|| "orig".to_string());
        let hash = format!("{:x}", md5::compute(format!("{cover_art_id}\0{tag}")));
        self.inner.config.dir.join(hash)
    }

    pub async fn cover(&self, cover_art_id: &str, size: Option<u32>) -> Result<CoverArt> {
        let size = size.map(cover_step);
        let base = self.file_base(cover_art_id, size);
        let lock = self.key_lock(&base.to_string_lossy());
        let _guard = lock.lock.lock().await;
        if let Some(found) = self.cached(&base).or_else(|| self.whole_source_below(cover_art_id, size)) {
            touch(&found.path);
            return Ok(found);
        }
        let fetched = self.fetch(cover_art_id, size, base).await;
        if let Err(e) = &fetched
            && self.inner.failed.lock().unwrap().insert(cover_art_id.to_string())
        {
            tracing::warn!("cover {cover_art_id} at {size:?} failed: {e}");
        }
        fetched
    }

    fn whole_source_below(&self, cover_art_id: &str, size: Option<u32>) -> Option<CoverArt> {
        COVER_STEPS
            .into_iter()
            .rev()
            .filter(|step| size.is_none_or(|size| *step < size))
            .find_map(|step| self.cached(&self.file_base(cover_art_id, Some(step))).filter(|c| !c.placeholder && is_whole_source(c, step)))
    }

    fn cached(&self, base: &Path) -> Option<CoverArt> {
        {
            let mut unstored = self.inner.unstored.lock().unwrap();
            match unstored.get(base) {
                Some((cover, at)) if at.elapsed() < NO_STORE_TTL && cover.path.exists() => return Some(cover.clone()),
                Some(_) => {
                    unstored.remove(base);
                    return None;
                }
                None => {}
            }
        }
        let found = read_sidecar(base)?;
        if self.is_no_store_copy(&found.path) || !image_matches(&found) {
            let _ = std::fs::remove_file(sidecar_path(base));
            let _ = std::fs::remove_file(&found.path);
            return None;
        }
        Some(found)
    }

    /// whether a cached file is one of the images the server marked `no-store`. only a file of a
    /// known length is hashed.
    fn is_no_store_copy(&self, path: &Path) -> bool {
        let Ok(len) = std::fs::metadata(path).map(|m| m.len()) else { return false };
        let known = self.inner.no_store.lock().unwrap();
        if !known.iter().any(|(l, _)| *l == len) {
            return false;
        }
        std::fs::read(path).is_ok_and(|bytes| known.contains(&(len, format!("{:x}", md5::compute(&bytes)))))
    }

    async fn fetch(&self, cover_art_id: &str, size: Option<u32>, base: PathBuf) -> Result<CoverArt> {
        let (bytes, no_store) = {
            // bounded, so a stalled connection can't hold a slot and starve the images behind it.
            let (_permit, response) = self.request(cover_art_id, size, FETCH_TIMEOUT).await?;
            let no_store = response.headers().get_all(reqwest::header::CACHE_CONTROL).iter().filter_map(|v| v.to_str().ok()).any(says_no_store);
            let content_type = crate::client::content_type(response.headers());
            let bytes = response.bytes().await?;
            if let Some(e) = self.inner.client.error_document("getCoverArt", &content_type, &bytes) {
                return Err(e);
            }
            (bytes, no_store)
        };
        if no_store {
            return self.keep_unstored(base, bytes).await;
        }
        self.keep(base, bytes, Some(self.animated_marker(cover_art_id))).await
    }

    /// writes a fetched image with its sidecar. `marker` notes a cover that came back animated.
    async fn keep(&self, base: PathBuf, bytes: impl AsRef<[u8]> + Send + 'static, marker: Option<PathBuf>) -> Result<CoverArt> {
        self.keep_tinted(base, bytes, marker, u32::MAX).await
    }

    /// as `keep`, reading the tint only up to `tint_width` wide.
    async fn keep_tinted(&self, base: PathBuf, bytes: impl AsRef<[u8]> + Send + 'static, marker: Option<PathBuf>, tint_width: u32) -> Result<CoverArt> {
        let path = base.with_extension("img");
        let cover = tokio::task::spawn_blocking(move || -> Result<(CoverArt, u64)> {
            let bytes = bytes.as_ref();
            let (width, height) = dimensions(bytes)?;
            let (tint, colors) = if width <= tint_width {
                let image = decode(bytes)?;
                (dominant_tint(&image), (width.max(height) >= colors::SOURCE_SIDE).then(|| colors::art_colors(&image)).flatten())
            } else {
                ([0; 3], None)
            };
            // servers that keep animation at a size (Navidrome with ffmpeg's animated WebP encoder)
            // give it away for free. a still answer proves nothing: the original may be a GIF.
            if let Some(marker) = marker
                && animated::sniff(bytes) == Sniff::Animated
            {
                let _ = atomic_write(&marker, b"1");
            }
            atomic_write(&path, bytes)?;
            let written = bytes.len() as u64;
            let cover = CoverArt { path, width, height, tint, colors, placeholder: false };
            atomic_write(&sidecar_path(&base), serde_json::to_string(&cover).map_err(|e| Error::Sync(e.to_string()))?.as_bytes())?;
            Ok((cover, written))
        })
        .await
        .map_err(|e| Error::DatabaseTask(e.to_string()))??;
        self.spawn_trim(cover.1);
        Ok(cover.0)
    }

    fn web_base(&self, url: &str) -> PathBuf {
        self.inner.config.dir.join(format!("{:x}", md5::compute(format!("web\0{url}"))))
    }

    /// an image from a public address (Apple Music's editorial art), kept like a cover: on disk with its size and tint,
    /// trimmed with the rest. sent without the server's login.
    pub async fn web_image(&self, url: &str) -> Result<CoverArt> {
        let base = self.web_base(url);
        let lock = self.key_lock(&base.to_string_lossy());
        let _guard = lock.lock.lock().await;
        if let Some(found) = self.cached(&base) {
            touch(&found.path);
            return Ok(found);
        }
        let http = self.inner.web.get_or_init(|| crate::client::public_http(WEB_CONNECT_TIMEOUT));
        let response = http.get(url).timeout(FETCH_TIMEOUT).send().await.map_err(|e| Error::Network(e.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::HttpStatus { status: status.as_u16(), endpoint: WEB_ENDPOINT.to_string() });
        }
        let bytes = response.bytes().await.map_err(|e| Error::Network(e.without_url().to_string()))?;
        self.keep_tinted(base, bytes, None, WEB_TINT_MAX_WIDTH).await
    }

    /// an internet radio station's picture: the server's cover for it, else its homepage's own icon. the icon is
    /// looked up once and kept on disk like a cover. a homepage without one isn't asked again this run.
    pub async fn station(&self, cover_art: Option<&str>, homepage: Option<&str>) -> Result<CoverArt> {
        if let Some(id) = cover_art.filter(|c| !c.is_empty())
            && let Ok(found) = self.cover(id, Some(COVER_STEPS[1])).await
            && !found.placeholder
        {
            return Ok(found);
        }
        self.station_icon(homepage.unwrap_or_default()).await
    }

    /// the station's homepage icon alone, also when the server has a cover for it: only the icon has a public address.
    pub async fn station_icon(&self, homepage: &str) -> Result<CoverArt> {
        let Some(page) = reqwest::Url::parse(homepage.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https")) else {
            return Err(Error::Sync("the station has no picture".into()));
        };
        let key = format!("icon\0{page}");
        let base = self.icon_base(&page);
        let lock = self.key_lock(&base.to_string_lossy());
        let _guard = lock.lock.lock().await;
        if let Some(found) = self.cached(&base) {
            touch(&found.path);
            return Ok(found);
        }
        if self.inner.failed.lock().unwrap().contains(&key) {
            return Err(Error::Sync("the station's homepage has no icon".into()));
        }
        let found = self.homepage_icon(&page, base).await;
        if found.is_err() {
            self.inner.failed.lock().unwrap().insert(key);
        }
        found
    }

    fn icon_base(&self, page: &reqwest::Url) -> PathBuf {
        self.inner.config.dir.join(format!("{:x}", md5::compute(format!("icon\0{page}"))))
    }

    /// the public address a station's homepage icon was taken from, once it's cached. the first ask reads a small file.
    pub fn station_icon_url(&self, homepage: &str) -> Option<String> {
        let base = self.icon_base(&reqwest::Url::parse(homepage.trim()).ok()?);
        if let Some(found) = self.inner.icon_sources.lock().unwrap().get(&base) {
            return Some(found.clone());
        }
        let found = std::fs::read_to_string(base.with_extension("src")).ok().filter(|u| !u.is_empty())?;
        self.inner.icon_sources.lock().unwrap().insert(base, found.clone());
        Some(found)
    }

    async fn homepage_icon(&self, page: &reqwest::Url, base: PathBuf) -> Result<CoverArt> {
        let http = self.inner.web.get_or_init(|| crate::client::public_http(WEB_CONNECT_TIMEOUT));
        let net = |e: reqwest::Error| Error::Network(e.without_url().to_string());
        let mut html = Vec::new();
        if let Ok(mut response) = http.get(page.clone()).timeout(FETCH_TIMEOUT).send().await
            && response.status().is_success()
        {
            while html.len() < HOMEPAGE_HEAD_BYTES
                && let Some(chunk) = response.chunk().await.map_err(net)?
            {
                html.extend_from_slice(&chunk);
            }
        }
        for url in homepage::icon_candidates(&String::from_utf8_lossy(&html), page) {
            let Ok(response) = http.get(url).timeout(FETCH_TIMEOUT).send().await else { continue };
            if !response.status().is_success() {
                continue;
            }
            let source = response.url().to_string();
            let Ok(bytes) = response.bytes().await else { continue };
            // apps decode cached files themselves, and not all of them read ICO.
            let bytes = if bytes.starts_with(&[0, 0, 1, 0]) { ico_as_png(&bytes).unwrap_or_else(|| bytes.to_vec()) } else { bytes.to_vec() };
            if let Ok(found) = self.keep(base.clone(), bytes, None).await {
                let _ = atomic_write(&base.with_extension("src"), source.as_bytes());
                self.inner.icon_sources.lock().unwrap().insert(base, source);
                return Ok(found);
            }
        }
        Err(Error::Sync("the station's homepage has no icon".into()))
    }

    /// a [`Self::web_image`] from the cache only, for offline.
    pub fn kept_web_image(&self, url: &str) -> Option<CoverArt> {
        let found = self.cached(&self.web_base(url))?;
        touch(&found.path);
        Some(found)
    }

    /// a kept image's background and text colors, read from the file and kept in its sidecar the first time when they
    /// weren't read as it was kept. `None` for a placeholder.
    pub async fn colors(&self, cover: &CoverArt) -> Option<ArtColors> {
        if cover.colors.is_some() || cover.placeholder {
            return cover.colors;
        }
        let mut cover = cover.clone();
        tokio::task::spawn_blocking(move || {
            let image = decode(&std::fs::read(&cover.path).ok()?).ok()?;
            cover.colors = colors::art_colors(&image);
            if let Ok(text) = serde_json::to_string(&cover) {
                let _ = atomic_write(&cover.path.with_extension("json"), text.as_bytes());
            }
            cover.colors
        })
        .await
        .ok()
        .flatten()
    }

    /// the field of a photo's colors that fills its page. `None` for a placeholder.
    pub async fn photo_field(&self, cover_art_id: &str) -> Result<Option<PhotoField>> {
        let cover = self.cover(cover_art_id, Some(COVER_STEPS[0])).await?;
        if cover.placeholder {
            return Ok(None);
        }
        Ok(tokio::task::spawn_blocking(move || page::photo_field(&decode(&std::fs::read(&cover.path).ok()?).ok()?)).await.ok().flatten())
    }

    async fn request(&self, cover_art_id: &str, size: Option<u32>, timeout: std::time::Duration) -> Result<(SemaphorePermit<'_>, reqwest::Response)> {
        let client = &self.inner.client;
        let url = client.cover_art_url(cover_art_id, size)?;
        let mut waits = BUSY_WAITS.into_iter();
        loop {
            let permit = self.inner.limit.acquire().await.map_err(|e| Error::Audio(format!("artwork limiter: {e}")))?;
            let response = client.fetch_file(client.fetch(&url).await?.timeout(timeout)).await?;
            let status = response.status();
            if status.is_success() {
                return Ok((permit, response));
            }
            let busy = status == reqwest::StatusCode::TOO_MANY_REQUESTS;
            match waits.next().filter(|_| busy && !client.login_refused()) {
                Some(wait) => {
                    let wait = crate::client::native::retry_after(&response).map_or(wait, |r| r.min(BUSY_WAIT_CAP));
                    drop((response, permit));
                    tokio::time::sleep(wait).await;
                }
                None => return Err(Error::HttpStatus { status: status.as_u16(), endpoint: "getCoverArt".to_string() }),
            }
        }
    }

    /// an image the server said not to store (Navidrome's placeholder for a missing cover). apps
    /// need a file, so one copy per distinct image is kept on disk, named by its content, with no
    /// sidecar; each request remembers it only for [`NO_STORE_TTL`].
    async fn keep_unstored(&self, base: PathBuf, bytes: impl AsRef<[u8]> + Send + 'static) -> Result<CoverArt> {
        let len = bytes.as_ref().len() as u64;
        let digest = format!("{:x}", md5::compute(bytes.as_ref()));
        let path = self.inner.config.dir.join(format!("{NO_STORE_PREFIX}{digest}")).with_extension("img");
        let cover = tokio::task::spawn_blocking(move || -> Result<CoverArt> {
            let image = decode(bytes.as_ref())?;
            if !path.exists() {
                atomic_write(&path, bytes.as_ref())?;
            }
            Ok(CoverArt { path, width: image.width(), height: image.height(), tint: dominant_tint(&image), colors: None, placeholder: true })
        })
        .await
        .map_err(|e| Error::DatabaseTask(e.to_string()))??;
        let learned = self.inner.no_store.lock().unwrap().insert((len, digest));
        if learned {
            let list = self.inner.no_store.lock().unwrap().clone();
            let _ = write_no_store(&self.inner.config.dir.join(NO_STORE_LIST), &list);
        }
        self.inner.unstored.lock().unwrap().insert(base, (cover.clone(), std::time::Instant::now()));
        Ok(cover)
    }

    /// A glow image for this cover at the given size, built once and cached.
    pub async fn glow(&self, cover_art_id: &str, width: u32, height: u32) -> Result<GlowImage> {
        let source = self.cover(cover_art_id, Some(COVER_STEPS[0])).await?;
        let glow_name = format!("glow.{width}x{height}.png");
        // a placeholder's glow belongs to the placeholder, so it isn't kept for this cover.
        let unstored = source.path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(NO_STORE_PREFIX));
        let path = if unstored { source.path.with_extension(glow_name) } else { self.file_base(cover_art_id, Some(0)).with_extension(glow_name) };
        let lock = self.key_lock(&path.to_string_lossy());
        let _guard = lock.lock.lock().await;
        if path.exists() {
            touch(&path);
        } else {
            let (from, to) = (source.path.clone(), path.clone());
            tokio::task::spawn_blocking(move || write_glow(&from, &to, width, height)).await.map_err(|e| Error::DatabaseTask(e.to_string()))??;
            self.spawn_trim(std::fs::metadata(&path).map_or(0, |m| m.len()));
        }
        Ok(GlowImage { path, width, height })
    }

    fn animated_marker(&self, cover_art_id: &str) -> PathBuf {
        self.file_base(cover_art_id, None).with_extension("animated")
    }

    /// whether this cover plays as an animation, from the cache only: `None` until
    /// `animated_artwork` (or a sized fetch that came back animated) has found out.
    pub fn is_animated(&self, cover_art_id: &str) -> Option<bool> {
        match std::fs::read(self.animated_marker(cover_art_id)).ok()?.first()? {
            b'1' => Some(true),
            b'0' => Some(false),
            _ => None,
        }
    }

    /// the cover's frames for display at `size` pixels (longest side), or `None` for a still
    /// cover. decoded once and kept on disk; later calls only read the frame table. the first call
    /// for a cover fetches the sized image (as `cover` does) and, if that is still, starts the
    /// original and drops the connection as soon as its first bytes show it's still too.
    pub async fn animated_artwork(&self, cover_art_id: &str, size: u32) -> Result<Option<AnimatedArt>> {
        let size = cover_step(size);
        let path = self.file_base(cover_art_id, Some(size)).with_extension("anim");
        let lock = self.key_lock(&path.to_string_lossy());
        let _guard = lock.lock.lock().await;
        let cached = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || AnimatedArt::open(&path)).await.map_err(|e| Error::DatabaseTask(e.to_string()))?
        };
        match cached {
            Ok(Some(art)) => {
                touch(&art.path);
                return Ok(Some(art));
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!("animated cover cache unreadable, decoding again: {e}");
                let _ = std::fs::remove_file(&path);
            }
        }
        let marker = self.animated_marker(cover_art_id);
        if self.is_animated(cover_art_id) == Some(false) {
            return Ok(None);
        }
        let sized = self.cover(cover_art_id, Some(size)).await?;
        let sized_bytes = std::fs::read(&sized.path)?;
        let source = if animated::sniff(&sized_bytes) == Sniff::Animated {
            Some(sized_bytes)
        } else {
            drop(sized_bytes);
            self.animated_original(cover_art_id).await?
        };
        let Some(source) = source else {
            atomic_write(&marker, b"0")?;
            return Ok(None);
        };
        let decoded = {
            let _permit = self.inner.decode.acquire().await.map_err(|e| Error::Audio(format!("artwork decoder: {e}")))?;
            let dest = path.clone();
            tokio::task::spawn_blocking(move || animated::decode_to_file(&source, size, &dest)).await.map_err(|e| Error::DatabaseTask(e.to_string()))?
        };
        match decoded {
            Ok(Some(art)) => {
                atomic_write(&marker, b"1")?;
                self.spawn_trim(std::fs::metadata(&art.path).map_or(0, |m| m.len()));
                Ok(Some(art))
            }
            Ok(None) => {
                atomic_write(&marker, b"0")?;
                Ok(None)
            }
            Err(e) => {
                // too large or undecodable: show it still rather than retry on every view.
                tracing::warn!("animated cover {cover_art_id} not playable: {e}");
                atomic_write(&marker, b"0")?;
                Ok(None)
            }
        }
    }

    /// the original's bytes if it is animated. kept on disk, so other sizes decode without the
    /// server; a still original is dropped after its first bytes.
    async fn animated_original(&self, cover_art_id: &str) -> Result<Option<Vec<u8>>> {
        let kept = self.file_base(cover_art_id, None).with_extension("animsrc");
        if let Ok(bytes) = std::fs::read(&kept) {
            touch(&kept);
            return Ok(Some(bytes));
        }
        let (_permit, mut response) = self.request(cover_art_id, None, ORIGINAL_TIMEOUT).await?;
        let content_type = crate::client::content_type(response.headers());
        if content_type.contains("json") {
            let body = response.bytes().await?;
            return match self.inner.client.error_document("getCoverArt", &content_type, &body) {
                Some(e) => Err(e),
                None => Ok(None),
            };
        }
        let mut bytes = Vec::new();
        let mut animated = false;
        while let Some(chunk) = response.chunk().await? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > animated::MAX_SOURCE_BYTES {
                tracing::warn!("animated cover {cover_art_id} is over {} bytes, shown still", animated::MAX_SOURCE_BYTES);
                return Ok(None);
            }
            if !animated {
                match animated::sniff(&bytes) {
                    Sniff::Animated => animated = true,
                    // dropping the response closes the connection, so the rest isn't sent.
                    Sniff::Still => return Ok(None),
                    Sniff::NeedMore => {}
                }
            }
        }
        if !animated {
            return Ok(None);
        }
        atomic_write(&kept, &bytes)?;
        self.spawn_trim(bytes.len() as u64);
        Ok(Some(bytes))
    }

    /// Remove the oldest cached files until the size limit holds.
    pub fn trim(&self) -> Result<u64> {
        trim_dir(&self.inner.config.dir, self.inner.config.max_bytes)
    }

    /// Bytes the cached images take on disk.
    pub fn usage(&self) -> u64 {
        let Ok(entries) = std::fs::read_dir(&self.inner.config.dir) else { return 0 };
        entries.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
    }

    /// Deletes every cached image. Images already on screen stay in the apps' memory.
    pub fn clear(&self) {
        self.inner.unstored.lock().unwrap().clear();
        self.inner.icon_sources.lock().unwrap().clear();
        let Ok(entries) = std::fs::read_dir(&self.inner.config.dir) else { return };
        for entry in entries.flatten() {
            if entry.metadata().is_ok_and(|m| m.is_file()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Trims after about a twentieth of the limit has been written, so the folder isn't listed for every image.
    fn spawn_trim(&self, written: u64) {
        let step = (self.inner.config.max_bytes / 20).max(1);
        if self.inner.since_trim.fetch_add(written, Ordering::AcqRel).saturating_add(written) < step {
            return;
        }
        self.inner.since_trim.store(0, Ordering::Release);
        let cache = self.clone();
        tokio::spawn(async move {
            let _ = tokio::task::spawn_blocking(move || cache.trim()).await;
        });
    }
}

fn sidecar_path(base: &Path) -> PathBuf {
    base.with_extension("json")
}

/// the cached cover for a file base. the image's path comes from the base, never from the sidecar.
fn read_sidecar(base: &Path) -> Option<CoverArt> {
    let text = std::fs::read_to_string(sidecar_path(base)).ok()?;
    let mut cover: CoverArt = serde_json::from_str(&text).ok()?;
    cover.path = base.with_extension("img");
    cover.path.exists().then_some(cover)
}

fn image_matches(cover: &CoverArt) -> bool {
    let size = image::ImageReader::open(&cover.path).and_then(|r| r.with_guessed_format()).ok().and_then(|r| r.into_dimensions().ok());
    size == Some((cover.width, cover.height))
}

/// the image's size from its header, without decoding it.
fn dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| Error::Decode { endpoint: "getCoverArt".to_string(), detail: e.to_string() })?
        .into_dimensions()
        .map_err(|e| Error::Decode { endpoint: "getCoverArt".to_string(), detail: e.to_string() })
}

pub(crate) fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    Ok(image::load_from_memory(bytes).map_err(|e| Error::Decode { endpoint: "getCoverArt".to_string(), detail: e.to_string() })?.into_rgba8())
}

fn says_no_store(cache_control: &str) -> bool {
    cache_control.split(',').any(|d| d.trim().eq_ignore_ascii_case("no-store"))
}

fn read_no_store(path: &Path) -> HashSet<(u64, String)> {
    let Ok(text) = std::fs::read_to_string(path) else { return HashSet::new() };
    text.lines().filter_map(|l| l.split_once(' ')).filter_map(|(len, md5)| Some((len.parse().ok()?, md5.to_string()))).collect()
}

fn write_no_store(path: &Path, known: &HashSet<(u64, String)>) -> Result<()> {
    let text: String = known.iter().map(|(len, md5)| format!("{len} {md5}\n")).collect();
    atomic_write(path, text.as_bytes())
}

pub(crate) fn touch(path: &Path) {
    let now = std::time::SystemTime::now();
    if let Ok(f) = std::fs::File::options().write(true).open(path) {
        let _ = f.set_modified(now);
    }
}

pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let tmp = path.with_file_name(name);
    if let Err(e) = std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// the oldest files of a folder out, by last use, until it holds `max_bytes` at most.
pub(crate) fn trim_dir(dir: &Path, max_bytes: u64) -> Result<u64> {
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    let mut total = 0u64;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if !meta.is_file() {
            continue;
        }
        total += meta.len();
        files.push((meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.len(), entry.path()));
    }
    files.sort();
    let mut removed = 0;
    for (_, len, path) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
            removed += len;
            // A sidecar without its image reads as a miss, so it's harmless, but tidy it up.
            if path.extension().is_some_and(|e| e == "img") {
                let _ = std::fs::remove_file(path.with_extension("json"));
            }
        }
    }
    Ok(removed)
}

pub const PALETTE_COLORS: usize = 3;
pub const PALETTE_HUE_GAP: f32 = 45.0;
pub const PALETTE_MIN_SHARE: f32 = 0.12;
/// covers are read at this many pixels a side.
const HUE_SIDE: u32 = 32;
const HUE_BINS: usize = 24;

/// a cover's colors by hue, each weighted by saturation and brightness, with where across the cover they sit.
struct HueBins {
    weight: [f32; HUE_BINS],
    color: [[f32; 3]; HUE_BINS],
    across: [f32; HUE_BINS],
    total: [f32; 3],
    pixels: f32,
}

impl HueBins {
    fn of(image: &RgbaImage) -> Self {
        let small = resize_rgba(image, HUE_SIDE, HUE_SIDE, FilterType::Bilinear);
        let mut bins = HueBins { weight: [0.0; HUE_BINS], color: [[0.0; 3]; HUE_BINS], across: [0.0; HUE_BINS], total: [0.0; 3], pixels: 0.0 };
        for (x, _, px) in small.enumerate_pixels() {
            if px.0[3] < 128 {
                continue;
            }
            let [r, g, b] = [px.0[0] as f32, px.0[1] as f32, px.0[2] as f32];
            bins.total[0] += r;
            bins.total[1] += g;
            bins.total[2] += b;
            bins.pixels += 1.0;
            let (max, min) = (r.max(g).max(b), r.min(g).min(b));
            let chroma = max - min;
            if chroma < 16.0 {
                continue;
            }
            let hue = if max == r {
                ((g - b) / chroma).rem_euclid(6.0)
            } else if max == g {
                (b - r) / chroma + 2.0
            } else {
                (r - g) / chroma + 4.0
            } / 6.0;
            let bin = ((hue * HUE_BINS as f32) as usize).min(HUE_BINS - 1);
            let w = chroma / max.max(1.0) * (max / 255.0);
            bins.weight[bin] += w;
            bins.color[bin][0] += r * w;
            bins.color[bin][1] += g * w;
            bins.color[bin][2] += b * w;
            bins.across[bin] += x as f32 * w;
        }
        bins
    }
}

/// up to [`PALETTE_COLORS`] distinct strong colors of a cover, left to right.
pub fn cover_palette(image: &RgbaImage) -> Vec<[u8; 3]> {
    let HueBins { weight, color, across, .. } = HueBins::of(image);
    let gap = (PALETTE_HUE_GAP * HUE_BINS as f32 / 360.0).round() as usize;
    let mut order: Vec<usize> = (0..HUE_BINS).filter(|&b| weight[b] > 0.0).collect();
    order.sort_by(|a, b| weight[*b].total_cmp(&weight[*a]));
    let mut picked: Vec<usize> = Vec::new();
    for bin in order {
        if picked.len() >= PALETTE_COLORS || picked.first().is_some_and(|&f| weight[bin] < weight[f] * PALETTE_MIN_SHARE) {
            break;
        }
        if picked.iter().all(|&p| p.abs_diff(bin).min(HUE_BINS - p.abs_diff(bin)) >= gap) {
            picked.push(bin);
        }
    }
    picked.sort_by(|a, b| (across[*a] / weight[*a]).total_cmp(&(across[*b] / weight[*b])));
    picked.into_iter().map(|b| color[b].map(|c| (c / weight[b]).round().clamp(0.0, 255.0) as u8)).collect()
}

/// The most prominent color: strongest hue bin weighted by saturation and brightness.
/// Falls back to the average for grayscale art.
pub fn dominant_tint(image: &RgbaImage) -> [u8; 3] {
    let bins = HueBins::of(image);
    let best = bins.weight.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, w)| (i, *w)).unwrap_or((0, 0.0));
    if best.1 > 0.0 {
        bins.color[best.0].map(|c| (c / best.1) as u8)
    } else if bins.pixels > 0.0 {
        bins.total.map(|c| (c / bins.pixels) as u8)
    } else {
        [0, 0, 0]
    }
}

/// a picture's main colors: k-means over its pixels in OKLab, each center with its share of the pixels, largest first.
/// empty with fewer pixels than colors.
pub fn picture_clusters(px: &[[f32; 3]], k: usize) -> Vec<([f32; 3], f32)> {
    if k == 0 || px.len() < k {
        return Vec::new();
    }
    let mut sorted = px.to_vec();
    sorted.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut centers: Vec<[f32; 3]> = (0..k).map(|i| sorted[(2 * i + 1) * sorted.len() / (2 * k)]).collect();
    let d2 = |p: &[f32; 3], c: &[f32; 3]| (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
    let mut members = vec![0usize; px.len()];
    for _ in 0..12 {
        for (i, p) in px.iter().enumerate() {
            members[i] = (0..k).min_by(|&a, &b| d2(p, &centers[a]).total_cmp(&d2(p, &centers[b]))).unwrap_or(0);
        }
        let mut sums = vec![[0f32; 3]; k];
        let mut counts = vec![0usize; k];
        for (i, &m) in members.iter().enumerate() {
            for c in 0..3 {
                sums[m][c] += px[i][c];
            }
            counts[m] += 1;
        }
        for c in 0..k {
            if counts[c] > 0 {
                centers[c] = sums[c].map(|v| v / counts[c] as f32);
            }
        }
    }
    let mut counts = vec![0usize; k];
    for &m in &members {
        counts[m] += 1;
    }
    let mut out: Vec<([f32; 3], f32)> = (0..k).map(|c| (centers[c], counts[c] as f32 / px.len() as f32)).collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// the cluster a picture's vivid color comes from: colorful, and large enough to read as the picture's.
pub fn vivid_cluster(clusters: &[([f32; 3], f32)]) -> Option<usize> {
    let score = |(p, share): &([f32; 3], f32)| p[1].hypot(p[2]) * share.sqrt();
    (0..clusters.len()).max_by(|&a, &b| score(&clusters[a]).total_cmp(&score(&clusters[b])))
}

/// a square of pixels with premultiplied alpha, as a platform's drawing context gives them, as an image.
pub fn from_premultiplied(rgba: &[u8], side: u32) -> Option<RgbaImage> {
    let mut straight = rgba.to_vec();
    for px in straight.chunks_exact_mut(4) {
        let a = px[3] as f32;
        if a > 0.0 && a < 255.0 {
            for c in &mut px[..3] {
                *c = (*c as f32 * 255.0 / a).round().min(255.0) as u8;
            }
        }
    }
    RgbaImage::from_raw(side, side, straight)
}

fn resize_rgba(src: &RgbaImage, width: u32, height: u32, filter: FilterType) -> RgbaImage {
    let source = Image::from_vec_u8(src.width(), src.height(), src.as_raw().clone(), PixelType::U8x4).expect("image buffer");
    let mut target = Image::new(width, height, PixelType::U8x4);
    Resizer::new().resize(&source, &mut target, &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter))).expect("resize");
    RgbaImage::from_raw(width, height, target.into_vec()).expect("buffer size")
}

fn resize_rgba16(src: &ImageBuffer<Rgba<u16>, Vec<u16>>, width: u32, height: u32, filter: FilterType) -> ImageBuffer<Rgba<u16>, Vec<u16>> {
    let bytes: Vec<u8> = src.as_raw().iter().flat_map(|v| v.to_ne_bytes()).collect();
    let source = Image::from_vec_u8(src.width(), src.height(), bytes, PixelType::U16x4).expect("image buffer");
    let mut target = Image::new(width, height, PixelType::U16x4);
    Resizer::new().resize(&source, &mut target, &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter))).expect("resize");
    let out = target.into_vec().chunks_exact(2).map(|b| u16::from_ne_bytes([b[0], b[1]])).collect();
    ImageBuffer::from_raw(width, height, out).expect("buffer size")
}

/// Builds the glow from a tiny image, so its cost doesn't depend on the artwork or output size.
/// Blurs at 16 bits because an 8-bit blur bands.
fn write_glow(source: &Path, dest: &Path, width: u32, height: u32) -> Result<()> {
    let bytes = std::fs::read(source)?;
    let art = image::load_from_memory(&bytes).map_err(|e| Error::Decode { endpoint: "glow".to_string(), detail: e.to_string() })?.into_rgba8();
    let mut small = resize_rgba(&art, 64, 64, FilterType::Bilinear);
    for px in small.pixels_mut() {
        let [r, g, b, _] = px.0.map(f32::from);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // Saturate and darken so the glow reads as color, not as a blurred picture.
        let boost = |c: f32| ((luma + (c - luma) * 1.5) * 0.7).clamp(0.0, 255.0) as u8;
        px.0 = [boost(r), boost(g), boost(b), 255];
    }
    let small16: ImageBuffer<Rgba<u16>, Vec<u16>> = ImageBuffer::from_fn(64, 64, |x, y| Rgba(small.get_pixel(x, y).0.map(|c| u16::from(c) * 257)));
    let blurred = image::imageops::blur(&small16, 11.0);
    let upscaled = resize_rgba16(&blurred, width, height, FilterType::CatmullRom);
    let mut full = RgbaImage::new(width, height);
    // Triangular dither of about one 8-bit step, so dark gradients do not band.
    let mut rng = 0x9e37_79b9u32;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng >> 16) as f32 / 65535.0
    };
    for (src, dst) in upscaled.pixels().zip(full.pixels_mut()) {
        for ch in 0..3 {
            let noise = next() - next();
            dst.0[ch] = (f32::from(src.0[ch]) / 257.0 + noise).round().clamp(0.0, 255.0) as u8;
        }
        dst.0[3] = 255;
    }
    let mut encoded = Vec::new();
    full.write_to(&mut std::io::Cursor::new(&mut encoded), image::ImageFormat::Png).map_err(|e| Error::Decode { endpoint: "glow".to_string(), detail: e.to_string() })?;
    atomic_write(dest, &encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cover_palette_keeps_distinct_hues_left_to_right_and_none_for_gray() {
        let two = RgbaImage::from_fn(64, 64, |x, _| if x < 32 { Rgba([30, 60, 220, 255]) } else { Rgba([230, 40, 40, 255]) });
        let palette = cover_palette(&two);
        assert_eq!(palette.len(), 2);
        assert!(palette[0][2] > palette[0][0] && palette[1][0] > palette[1][2], "blue on the left first: {palette:?}");
        assert!(cover_palette(&RgbaImage::from_pixel(16, 16, Rgba([120, 120, 120, 255]))).is_empty());
    }

    #[test]
    fn tint_finds_the_dominant_hue_in_mostly_gray_art() {
        let image = ImageBuffer::from_fn(100, 100, |x, _| if x < 60 { Rgba([200u8, 40, 30, 255]) } else { Rgba([128u8, 128, 128, 255]) });
        let [r, g, b] = dominant_tint(&image);
        assert!(r > 150 && g < 90 && b < 90, "tint {r} {g} {b}");
    }

    #[test]
    fn grayscale_art_falls_back_to_the_average() {
        let image = ImageBuffer::from_pixel(50, 50, Rgba([90u8, 90, 90, 255]));
        assert_eq!(dominant_tint(&image), [90, 90, 90]);
    }

    #[test]
    fn files_of_one_base_written_together_keep_their_own_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("cover");
        let (image, marker) = (base.with_extension("img"), base.with_extension("animated"));
        let picture = vec![7u8; 64 * 1024];
        for _ in 0..200 {
            std::thread::scope(|s| {
                s.spawn(|| atomic_write(&image, &picture));
                s.spawn(|| atomic_write(&marker, b"0"));
            });
            assert_eq!(std::fs::read(&image).unwrap(), picture);
            assert_eq!(std::fs::read(&marker).unwrap(), b"0");
        }
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().filter(|e| e.path().to_string_lossy().ends_with(".tmp")).collect();
        assert!(left.is_empty(), "temp files left: {left:?}");
    }

    #[tokio::test]
    async fn a_key_lock_leaves_the_map_with_its_last_holder() {
        let keys = std::sync::Mutex::new(HashMap::new());
        let first = KeyLock::take(&keys, "a");
        let guard = first.lock.lock().await;
        let second = KeyLock::take(&keys, "a");
        assert!(Arc::ptr_eq(&first.lock, &second.lock), "one lock per key");
        let waiting = tokio::spawn({
            let lock = second.lock.clone();
            async move { drop(lock.lock().await) }
        });
        drop(guard);
        waiting.await.unwrap();
        drop(first);
        assert_eq!(keys.lock().unwrap().len(), 1, "still held by the second");
        drop(second);
        assert!(keys.lock().unwrap().is_empty());
        drop(KeyLock::take(&keys, "b"));
        assert!(keys.lock().unwrap().is_empty());
    }

    #[test]
    fn only_a_copy_clearly_short_of_its_step_is_the_whole_source() {
        let cover = |width, height| CoverArt { path: PathBuf::new(), width, height, tint: [0; 3], colors: None, placeholder: false };
        assert!(is_whole_source(&cover(640, 640), 1024));
        assert!(!is_whole_source(&cover(1024, 576), 1024));
        assert!(!is_whole_source(&cover(1023, 1023), 1024), "a resize a pixel short");
        assert!(!is_whole_source(&cover(512, 512), 512));
    }

    #[test]
    fn trim_removes_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        for (i, name) in ["a.img", "b.img", "c.img"].iter().enumerate() {
            std::fs::write(dir.path().join(name), vec![0u8; 100]).unwrap();
            let f = std::fs::File::options().write(true).open(dir.path().join(name)).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i as u64)).unwrap();
        }
        let removed = trim_dir(dir.path(), 200).unwrap();
        assert_eq!(removed, 100);
        assert!(!dir.path().join("a.img").exists());
        assert!(dir.path().join("c.img").exists());
    }
}
