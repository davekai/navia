//! motion art kept on disk: only the variant that played, as one file the platform's player opens directly, least
//! recently played out first. the cap is a share of the free disk space, so it shrinks on a nearly full disk.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use super::hls;
use crate::artwork::{KeyLock, atomic_write, touch, trim_dir};
use crate::error::{Error, Result};
use crate::songcache::{GB, SpaceProbe, disk_space};

/// the share of free disk space the cache may take, in percent.
pub const CAP_SHARE_PERCENT: u64 = 2;
pub const CAP_MAX: u64 = 2 * GB;
/// the cap where free space can't be measured.
pub const CAP_UNMEASURED: u64 = 500 * 1_000_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PLAYLIST_TIMEOUT: Duration = Duration::from_secs(15);
/// one piece of a video. a large 4K loop is tens of megabytes.
const PIECE_TIMEOUT: Duration = Duration::from_secs(120);
const ENDPOINT: &str = "Apple Music motion art";
/// partial downloads, outside the trimmed folder.
const PARTIAL_DIR: &str = "partial";
const VIDEO_EXTENSIONS: [&str; 2] = ["mp4", "ts"];

pub struct MotionCache {
    dir: PathBuf,
    http: OnceLock<reqwest::Client>,
    space: Mutex<SpaceProbe>,
    keys: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// the downloads running, by variant.
    growing: Mutex<HashMap<String, Arc<Growing>>>,
    starts: tokio::sync::Notify,
}

/// a variant's file, or the download filling it, which a player can read meanwhile.
#[derive(Clone)]
pub enum MotionFile {
    Kept(PathBuf),
    Growing(Arc<Growing>),
}

/// a variant on its way to disk.
pub struct Growing {
    partial: PathBuf,
    path: PathBuf,
    here: Mutex<Here>,
    grew: Condvar,
    ended: tokio::sync::Notify,
}

struct Here {
    bytes: u64,
    /// whether it came whole, once it has ended.
    whole: Option<bool>,
}

impl Growing {
    fn new(partial: PathBuf, path: PathBuf) -> Self {
        Self { partial, path, here: Mutex::new(Here { bytes: 0, whole: None }), grew: Condvar::new(), ended: tokio::sync::Notify::new() }
    }

    fn reach(&self, bytes: u64) {
        self.here.lock().unwrap().bytes = bytes;
        self.grew.notify_all();
    }

    /// the first word stands.
    fn end(&self, whole: bool) {
        self.here.lock().unwrap().whole.get_or_insert(whole);
        self.grew.notify_all();
        self.ended.notify_waiters();
    }

    /// the kept file once all of it is here.
    pub fn whole(&self) -> Option<PathBuf> {
        (self.here.lock().unwrap().whole == Some(true)).then(|| self.path.clone())
    }

    /// the rest isn't coming.
    pub fn gave_up(&self) -> bool {
        self.here.lock().unwrap().whole == Some(false)
    }

    /// waits until it's whole or given up.
    pub async fn done(&self) {
        loop {
            let mut ended = std::pin::pin!(self.ended.notified());
            ended.as_mut().enable();
            if self.here.lock().unwrap().whole.is_some() {
                return;
            }
            ended.await;
        }
    }

    /// reads it from its start, waiting for what isn't here yet. `stop` ends a wait within [`READ_WAIT`].
    pub fn reader(self: &Arc<Self>, stop: Arc<AtomicBool>) -> std::io::Result<impl Read + Send + use<>> {
        // renamed once whole, and an open file stays readable through that.
        let file = std::fs::File::open(&self.partial).or_else(|_| std::fs::File::open(&self.path))?;
        Ok(GrowingReader { growing: self.clone(), file, at: 0, stop })
    }
}

/// how long a reader waits for more before it looks at `stop`.
const READ_WAIT: Duration = Duration::from_millis(50);

struct GrowingReader {
    growing: Arc<Growing>,
    file: std::fs::File,
    at: u64,
    stop: Arc<AtomicBool>,
}

impl Read for GrowingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut here = self.growing.here.lock().unwrap();
        while here.bytes <= self.at {
            match here.whole {
                Some(true) => return Ok(0),
                Some(false) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                None if self.stop.load(Ordering::Relaxed) => return Err(std::io::ErrorKind::ConnectionAborted.into()),
                None => here = self.growing.grew.wait_timeout(here, READ_WAIT).unwrap().0,
            }
        }
        let left = usize::try_from(here.bytes - self.at).unwrap_or(usize::MAX).min(buf.len());
        drop(here);
        let got = self.file.read(&mut buf[..left])?;
        self.at += got as u64;
        Ok(got)
    }
}

impl std::fmt::Debug for MotionCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MotionCache").field("dir", &self.dir).finish()
    }
}

fn name(url: &str) -> String {
    format!("{:x}", md5::compute(url))
}

impl MotionCache {
    pub fn new(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(dir.join(PARTIAL_DIR))?;
        // leftovers of downloads cut off by a quit.
        if let Ok(entries) = std::fs::read_dir(dir.join(PARTIAL_DIR)) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(Self { dir, http: OnceLock::new(), space: Mutex::new(Box::new(disk_space)), keys: Mutex::default(), growing: Mutex::default(), starts: tokio::sync::Notify::new() })
    }

    /// replaces how free space is measured, for tests.
    #[doc(hidden)]
    pub fn set_space_probe(&self, probe: impl Fn(&Path) -> Option<(u64, u64)> + Send + Sync + 'static) {
        *self.space.lock().unwrap() = Box::new(probe);
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn http(&self) -> &reqwest::Client {
        self.http.get_or_init(|| crate::client::public_http(CONNECT_TIMEOUT))
    }

    /// what the cache may hold now: its share of the free space it could use, its own files included.
    pub fn cap(&self) -> u64 {
        let free = (self.space.lock().unwrap())(&self.dir).map(|(free, _)| free);
        match free {
            Some(free) => (free.saturating_add(self.usage()) / 100 * CAP_SHARE_PERCENT).min(CAP_MAX),
            None => CAP_UNMEASURED,
        }
    }

    /// bytes on disk, playlists included.
    pub fn usage(&self) -> u64 {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return 0 };
        entries.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
    }

    pub fn clear(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return };
        for entry in entries.flatten() {
            if entry.metadata().is_ok_and(|m| m.is_file()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    fn video_path(&self, variant_url: &str) -> Option<PathBuf> {
        let base = self.dir.join(name(variant_url));
        VIDEO_EXTENSIONS.iter().map(|e| base.with_extension(e)).find(|p| p.is_file())
    }

    pub(crate) fn has(&self, variant_url: &str) -> bool {
        self.video_path(variant_url).is_some()
    }

    /// the kept file of a variant, marked as just played.
    pub fn kept(&self, variant_url: &str) -> Option<PathBuf> {
        let path = self.video_path(variant_url)?;
        touch(&path);
        Some(path)
    }

    fn lock(&self, key: &str) -> KeyLock<'_> {
        KeyLock::take(&self.keys, key)
    }

    async fn get_text(&self, url: &str) -> Result<String> {
        let response = self.http().get(url).timeout(PLAYLIST_TIMEOUT).send().await.map_err(|e| Error::Network(e.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(Error::HttpStatus { status: response.status().as_u16(), endpoint: ENDPOINT.to_string() });
        }
        response.text().await.map_err(|e| Error::Network(e.without_url().to_string()))
    }

    /// a master playlist, kept, since its address names that one video for good. `offline` reads only what's kept.
    pub(crate) async fn master(&self, url: &str, offline: bool) -> Result<String> {
        let path = self.dir.join(name(url)).with_extension("m3u8");
        let lock = self.lock(&path.to_string_lossy());
        let _guard = lock.lock.lock().await;
        if let Ok(text) = std::fs::read_to_string(&path) {
            touch(&path);
            return Ok(text);
        }
        if offline {
            return Err(Error::Network("offline".into()));
        }
        let text = self.get_text(url).await?;
        if hls::variants(&text, url).is_empty() {
            return Err(Error::Decode { endpoint: ENDPOINT.to_string(), detail: "no playable variant".into() });
        }
        atomic_write(&path, text.as_bytes())?;
        Ok(text)
    }

    /// the download of a variant once it has started.
    pub(crate) async fn started(&self, variant_url: &str) -> Arc<Growing> {
        loop {
            let mut started = std::pin::pin!(self.starts.notified());
            started.as_mut().enable();
            if let Some(growing) = self.growing.lock().unwrap().get(variant_url) {
                return growing.clone();
            }
            started.await;
        }
    }

    /// the variant kept as one file, downloaded first when it isn't yet. refused when it wouldn't fit under the cap.
    pub async fn fetch(&self, variant_url: &str, offline: bool) -> Result<PathBuf> {
        let lock = self.lock(variant_url);
        let _guard = lock.lock.lock().await;
        if let Some(path) = self.kept(variant_url) {
            return Ok(path);
        }
        if offline {
            return Err(Error::Network("offline".into()));
        }
        let playlist = self.get_text(variant_url).await?;
        let pieces = hls::media_pieces(&playlist, variant_url).map_err(|detail| Error::Decode { endpoint: ENDPOINT.to_string(), detail })?;
        let cap = self.cap();
        if hls::known_size(&pieces).is_some_and(|size| size > cap) {
            return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::StorageFull, "the motion art cache can't hold this video")));
        }
        let extension = if pieces.first().is_some_and(|p| p.url.split('?').next().unwrap_or_default().ends_with(".ts")) { "ts" } else { "mp4" };
        let path = self.dir.join(name(variant_url)).with_extension(extension);
        let partial = self.dir.join(PARTIAL_DIR).join(path.file_name().unwrap_or_default());
        let file = std::fs::File::create(&partial)?;
        let growing = Arc::new(Growing::new(partial, path.clone()));
        let _listed = self.list(variant_url, &growing);
        let written = self.download(&hls::joined(&pieces), file, &growing, cap).await;
        let written = match written.and_then(|n| std::fs::rename(&growing.partial, &path).map(|()| n).map_err(Error::from)) {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&growing.partial);
                return Err(e);
            }
        };
        growing.end(true);
        tracing::debug!(bytes = written, "motion art kept");
        self.trim();
        if !path.exists() {
            return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::StorageFull, "the motion art cache can't hold this video")));
        }
        Ok(path)
    }

    /// lists a download while it runs. dropping the list entry ends it, so a reader never waits on one given up.
    fn list(&self, variant_url: &str, growing: &Arc<Growing>) -> impl Drop + use<'_> {
        struct Listed<'a>(&'a MotionCache, String, Arc<Growing>);
        impl Drop for Listed<'_> {
            fn drop(&mut self) {
                self.0.growing.lock().unwrap().remove(&self.1);
                self.2.end(false);
            }
        }
        self.growing.lock().unwrap().insert(variant_url.to_string(), growing.clone());
        self.starts.notify_waiters();
        Listed(self, variant_url.to_string(), growing.clone())
    }

    async fn download(&self, pieces: &[hls::Piece], mut file: std::fs::File, growing: &Growing, cap: u64) -> Result<u64> {
        let mut written = 0u64;
        for piece in pieces {
            let mut request = self.http().get(&piece.url).timeout(PIECE_TIMEOUT);
            if let Some((offset, length)) = piece.range {
                request = request.header(reqwest::header::RANGE, format!("bytes={offset}-{}", offset + length - 1));
            }
            let mut response = request.send().await.map_err(|e| Error::Network(e.without_url().to_string()))?;
            let status = response.status();
            let whole_file = status == reqwest::StatusCode::OK && piece.range.is_none_or(|(offset, length)| offset == 0 && response.content_length() == Some(length));
            if status != reqwest::StatusCode::PARTIAL_CONTENT && !whole_file {
                return Err(Error::HttpStatus { status: status.as_u16(), endpoint: ENDPOINT.to_string() });
            }
            let mut got = 0u64;
            while let Some(chunk) = response.chunk().await.map_err(|e| Error::Network(e.without_url().to_string()))? {
                got += chunk.len() as u64;
                written += chunk.len() as u64;
                if written > cap {
                    return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::StorageFull, "the motion art cache can't hold this video")));
                }
                file.write_all(&chunk)?;
                growing.reach(written);
            }
            if let Some((_, length)) = piece.range
                && got != length
            {
                return Err(Error::Decode { endpoint: ENDPOINT.to_string(), detail: format!("{got} of {length} bytes") });
            }
        }
        file.sync_all()?;
        Ok(written)
    }

    /// least recently played out until the cap holds.
    pub fn trim(&self) {
        let _ = trim_dir(&self.dir, self.cap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn cache(free: u64) -> (tempfile::TempDir, MotionCache) {
        let dir = tempfile::tempdir().unwrap();
        let cache = MotionCache::new(dir.path().join("motion")).unwrap();
        cache.set_space_probe(move |_| Some((free, free * 4)));
        (dir, cache)
    }

    fn aged(path: &Path, bytes: usize, secs_ago: u64) {
        std::fs::write(path, vec![0u8; bytes]).unwrap();
        let at = std::time::SystemTime::now() - Duration::from_secs(secs_ago);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
    }

    #[test]
    fn the_cap_is_a_share_of_free_space_and_never_more_than_the_ceiling() {
        let (_d, small) = cache(10_000_000_000);
        assert_eq!(small.cap(), 200_000_000, "2% of 10 GB");
        let (_d, big) = cache(1_000_000_000_000);
        assert_eq!(big.cap(), CAP_MAX);
        let (_d, unknown) = cache(0);
        unknown.set_space_probe(|_| None);
        assert_eq!(unknown.cap(), CAP_UNMEASURED);
    }

    #[test]
    fn the_least_recently_played_go_first_and_a_play_keeps_one() {
        let (_d, cache) = cache(50_000);
        let (old, mid, new) = ("https://v/old.m3u8", "https://v/mid.m3u8", "https://v/new.m3u8");
        aged(&cache.dir.join(name(old)).with_extension("mp4"), 400, 300);
        aged(&cache.dir.join(name(mid)).with_extension("mp4"), 400, 200);
        aged(&cache.dir.join(name(new)).with_extension("mp4"), 400, 100);
        assert!(cache.kept(old).is_some(), "played again just now");
        cache.trim();
        assert!(cache.kept(mid).is_none(), "least recently played");
        assert!(cache.kept(old).is_some());
        assert!(cache.kept(new).is_some());
        assert!(cache.usage() <= cache.cap());
        cache.clear();
        assert_eq!(cache.usage(), 0);
    }

    const MEDIA: &str = "#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MAP:URI=\"v-.mp4\",BYTERANGE=\"4@0\"\n#EXTINF:3,\n#EXT-X-BYTERANGE:6@4\nv-.mp4\n#EXTINF:3,\n#EXT-X-BYTERANGE:5\nv-.mp4\n#EXT-X-ENDLIST\n";

    #[tokio::test]
    async fn a_variant_is_kept_as_one_file_from_its_byte_ranges() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/v.m3u8")).respond_with(ResponseTemplate::new(200).set_body_string(MEDIA)).mount(&server).await;
        Mock::given(method("GET")).and(path("/v-.mp4")).and(header("range", "bytes=0-14")).respond_with(ResponseTemplate::new(206).set_body_bytes(b"INITseg-01seg02".to_vec())).mount(&server).await;
        let (_d, cache) = cache(1_000_000_000);
        let url = format!("{}/v.m3u8", server.uri());
        let file = cache.fetch(&url, false).await.unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"INITseg-01seg02");
        assert_eq!(file.extension().unwrap(), "mp4");
        assert_eq!(cache.fetch(&url, true).await.unwrap(), file, "kept, so it plays offline");
        assert_eq!(server.received_requests().await.unwrap().len(), 2, "one request for the whole run");
    }

    /// a player that starts with the download gets the same bytes as the kept file, waits for the ones still coming, and
    /// hears when the rest never comes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_reads_while_it_grows() {
        let (_d, cache) = cache(1_000_000_000);
        let partial = cache.dir.join(PARTIAL_DIR).join("v.mp4");
        let mut file = std::fs::File::create(&partial).unwrap();
        let growing = Arc::new(Growing::new(partial.clone(), cache.dir.join("v.mp4")));
        let read = |stop: &Arc<AtomicBool>| {
            let mut reader = growing.reader(stop.clone()).unwrap();
            tokio::task::spawn_blocking(move || {
                let mut all = Vec::new();
                reader.read_to_end(&mut all).map(|_| all)
            })
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (going, stopped) = (read(&stop), read(&stop));
        file.write_all(b"INIT").unwrap();
        growing.reach(4);
        stop.store(true, Ordering::Relaxed);
        assert!(stopped.await.unwrap().is_err() && going.await.unwrap().is_err(), "a stopped reader doesn't wait for the rest");

        let going = read(&Arc::default());
        file.write_all(b"seg-01").unwrap();
        growing.reach(10);
        std::fs::rename(&partial, &growing.path).unwrap();
        growing.end(true);
        assert_eq!(going.await.unwrap().unwrap(), b"INITseg-01");
        assert_eq!(growing.whole(), Some(growing.path.clone()));

        let cut = Arc::new(Growing::new(growing.path.clone(), growing.path.clone()));
        cut.reach(4);
        cut.end(false);
        let mut all = Vec::new();
        assert!(cut.reader(Arc::default()).unwrap().read_to_end(&mut all).is_err() && cut.gave_up() && cut.whole().is_none());
    }

    #[tokio::test]
    async fn a_video_too_big_for_the_cap_is_not_downloaded() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/v.m3u8")).respond_with(ResponseTemplate::new(200).set_body_string(MEDIA)).mount(&server).await;
        let (_d, cache) = cache(700);
        let url = format!("{}/v.m3u8", server.uri());
        assert!(cache.fetch(&url, false).await.is_err());
        assert!(cache.kept(&url).is_none());
        assert_eq!(server.received_requests().await.unwrap().len(), 1, "only the playlist");
        assert!(cache.fetch(&url, true).await.is_err(), "offline asks nothing");
    }
}
