//! Apple Music's art for library artists and albums, as the apps ask for it: "art for this artist at this size". the
//! match and the art's addresses are kept in the library and asked for again now and then, stills and logos are kept in
//! the artwork cache like covers, and motion videos in [`MotionCache`]. every miss (the setting off, offline with nothing
//! kept, Apple unreachable, no match) is `None`, and the apps then show none.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::fit::{self, TallFit};
use super::hls::{self, VideoCodec};
use super::matching::{self, Services};
pub use super::matching::MatchedBy;
use super::motion::{MotionCache, MotionFile};
use super::{AppleError, AppleMusic, Editorial, ImageRef};
use crate::artwork::{ArtColors, ArtworkCache, CoverArt, KeyLock, colors, page};
use crate::client::Client;
use crate::dates::now_ms;
use crate::deezer::Deezer;
use crate::library::Library;

const DAY_MS: i64 = 86_400_000;
/// found art is asked for again after this long, a miss sooner, since Apple adds art over time.
const FOUND_KEEP_MS: i64 = 30 * DAY_MS;
const MISSING_KEEP_MS: i64 = 7 * DAY_MS;
/// the time Apple (and Deezer) get for one lookup.
const LOOKUP_TIME: Duration = Duration::from_secs(20);
/// the artist pass: one lookup per `gap`. a failed one waits `backoff`, doubling while they keep failing up to
/// `backoff_max`. once every artist is fresh, the library is listed again after `rest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassTiming {
    pub gap: Duration,
    pub backoff: Duration,
    pub backoff_max: Duration,
    pub rest: Duration,
}

pub const PASS_TIMING: PassTiming =
    PassTiming { gap: Duration::from_secs(10), backoff: Duration::from_secs(60), backoff_max: Duration::from_secs(30 * 60), rest: Duration::from_secs(15 * 60) };

/// the widths images are fetched at, so sizes close together share one file.
pub const IMAGE_STEPS: [u32; 6] = [320, 640, 1280, 1920, 2560, 3840];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtKind {
    Artist,
    Album,
}

impl ArtKind {
    fn id(self) -> &'static str {
        match self {
            ArtKind::Artist => "artist",
            ArtKind::Album => "album",
        }
    }
}

/// what is kept for one library artist or album. without `apple_id`, Apple has no match.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArtRecord {
    pub apple_id: Option<String>,
    pub matched_by: Option<MatchedBy>,
    /// the editorial still banner (artists).
    pub still: Option<ImageRef>,
    /// the artist's text logo, transparent.
    pub logo: Option<ImageRef>,
    /// the motion art's HLS master playlist: the artist's full-screen banner or the album's square cover.
    pub motion: Option<String>,
    /// the motion art's first frame, shown until the video plays.
    pub frame: Option<ImageRef>,
    /// the whole picture a cropped still is cut from.
    pub uncropped: Option<ImageRef>,
    /// the background and text colors of the still's whole picture, read once. the background is the tone while the
    /// still shows.
    pub colors: Option<ArtColors>,
    /// the same for the motion art's first frame, the tone while the video shows.
    pub frame_colors: Option<ArtColors>,
    /// the album's 3:4 motion cover and its first frame, for the side player.
    pub tall: Option<String>,
    pub tall_frame: Option<ImageRef>,
    /// where the square cover sits in the tall one, once `fit_read`. `None` when they show different pictures.
    pub fit: Option<TallFit>,
    pub fit_read: bool,
    /// the artist's own picture, as Apple's About sheet shows it, and its colors.
    pub portrait: Option<ImageRef>,
    pub portrait_colors: Option<ArtColors>,
    /// what the record was read with. an older one is looked up again, kept meanwhile.
    pub version: u32,
}

/// records from before the artist's own picture was kept.
const RECORD_VERSION: u32 = 6;

/// the picture a tone is read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToneOf {
    Still,
    Frame,
    Portrait,
}

impl ArtRecord {
    fn found(apple_id: String, matched_by: Option<MatchedBy>, editorial: Editorial) -> Self {
        Self {
            apple_id: Some(apple_id),
            matched_by,
            still: editorial.still,
            logo: editorial.logo,
            motion: editorial.motion,
            frame: editorial.frame,
            uncropped: editorial.uncropped,
            colors: None,
            frame_colors: None,
            tall: editorial.tall,
            tall_frame: editorial.tall_frame,
            fit: None,
            fit_read: false,
            portrait: editorial.portrait,
            portrait_colors: None,
            version: RECORD_VERSION,
        }
    }

    fn has_art(&self) -> bool {
        self.still.is_some() || self.logo.is_some() || self.motion.is_some()
    }

    /// a still's colors are read from its whole picture, as the catalog reads its own.
    fn tone_image(&self, of: ToneOf) -> Option<&ImageRef> {
        match of {
            ToneOf::Still => self.uncropped.as_ref().or(self.still.as_ref()),
            ToneOf::Frame => self.frame.as_ref(),
            ToneOf::Portrait => self.portrait.as_ref(),
        }
    }

    /// the picture behind what shows: the frame while the video shows, else the still, else the frame (albums and
    /// artists with motion alone).
    fn tone_of(&self, moving: bool) -> ToneOf {
        if moving && self.frame.is_some() || self.tone_image(ToneOf::Still).is_none() { ToneOf::Frame } else { ToneOf::Still }
    }

    fn colors_of(&self, of: ToneOf) -> Option<ArtColors> {
        match of {
            ToneOf::Still => self.colors,
            ToneOf::Frame => self.frame_colors,
            ToneOf::Portrait => self.portrait_colors,
        }
    }

    fn colors_mut(&mut self, of: ToneOf) -> &mut Option<ArtColors> {
        match of {
            ToneOf::Still => &mut self.colors,
            ToneOf::Frame => &mut self.frame_colors,
            ToneOf::Portrait => &mut self.portrait_colors,
        }
    }

    /// keeps colors read from `source`, unless the record has moved on to other art meanwhile.
    fn keep_colors(&mut self, of: ToneOf, source: &str, colors: ArtColors) -> bool {
        let same = self.tone_image(of).is_some_and(|i| i.url == source);
        if same {
            *self.colors_mut(of) = Some(colors);
        }
        same
    }
}

/// what the apps ask for. sizes are pixels on screen times the display scale.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ArtAsk {
    pub kind: ArtKind,
    pub id: String,
    /// the box the banner or cover fills.
    pub width: u32,
    pub height: u32,
    /// the logo's longest side, 0 for none (artists only).
    pub logo_px: u32,
    /// motion may play: off under Reduce Motion and Low Power.
    pub motion: bool,
    /// the platform decodes HEVC in hardware.
    pub hevc_in_hardware: bool,
    /// the album's 3:4 motion cover where Apple has one (the side player), else the square one.
    pub tall: bool,
    /// the video is wanted now: its first frame only comes when it's on disk, and no tone is read.
    pub video_alone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtImage {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

impl From<CoverArt> for ArtImage {
    fn from(cover: CoverArt) -> Self {
        Self { path: cover.path, width: cover.width, height: cover.height }
    }
}

/// the motion variant chosen for the size asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotionVideo {
    /// the variant's media playlist, to stream.
    pub playlist: String,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub bitrate: u64,
    /// the kept file, which plays offline. `None` until [`AppleArtSource::motion_file`] keeps it.
    pub file: Option<PathBuf>,
}

impl MotionVideo {
    fn of(variant: &hls::Variant, file: Option<PathBuf>) -> Self {
        Self { playlist: variant.url.clone(), codec: variant.codec, width: variant.width, height: variant.height, bitrate: variant.bitrate, file }
    }
}

/// what to show, following the fallback rules: motion when it may play and there is some, else the still (artists),
/// else `None`. without a banner the logo comes from [`AppleArtSource::logo`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppleArt {
    pub still: Option<ArtImage>,
    pub logo: Option<ArtImage>,
    /// under the video until its first frame shows.
    pub frame: Option<ArtImage>,
    pub video: Option<MotionVideo>,
    pub tone: Option<[u8; 3]>,
}

/// the artist's own picture from the catalog and the background of its colors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Portrait {
    pub image: Option<ArtImage>,
    pub tone: Option<[u8; 3]>,
}

/// what's known at once, without reading the disk or asking anyone, so a page can lay out its first frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownArt {
    /// a banner or motion cover will show for this motion choice.
    pub shows: bool,
    /// the album has a 3:4 motion cover.
    pub tall: bool,
    /// where the square cover sits in it, once that's known and they show the same picture.
    pub fit: Option<TallFit>,
    pub tone: Option<[u8; 3]>,
    /// the logo's size at its source, for its box, with or without a banner.
    pub logo: Option<(u32, u32)>,
    /// the last answer, at any size, whose files are kept.
    pub art: Option<AppleArt>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceOptions {
    /// may ask Apple and Deezer. test runs only read what's kept.
    pub ask: bool,
    /// may read album barcodes from the server, which logs in to Navidrome's own API.
    pub barcodes: bool,
}

/// one account's Apple art. cheap to clone.
#[derive(Clone)]
pub struct AppleArtSource {
    inner: Arc<Inner>,
}

struct Inner {
    apple: &'static AppleMusic,
    deezer: &'static Deezer,
    db: Library,
    client: Client,
    artwork: ArtworkCache,
    motion: MotionCache,
    options: SourceOptions,
    keys: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// every kept record, read once at start and written through, so nothing on a page's first frame reads the disk.
    records: Mutex<HashMap<(ArtKind, String), (i64, ArtRecord)>>,
    /// the last answer per artist or album and motion choice, the oldest dropped past `ANSWERS_KEPT`.
    answers: Mutex<HashMap<(ArtKind, String, bool, bool), (u64, AppleArt)>>,
    answer_turn: AtomicU64,
    /// the prefetches running, each with the flag that lets it go ahead once someone waits for it.
    prefetching: Mutex<HashMap<(ArtKind, String), Arc<AtomicBool>>>,
    /// counts `ready_albums` calls, so one overtaken by a newer one stops.
    album_calls: AtomicU64,
    /// one playing album looked up at a time.
    album_turn: tokio::sync::Mutex<()>,
    /// set while the system saves power or runs hot: the artist pass waits.
    quiet: AtomicBool,
    pass_started: AtomicBool,
}

const ANSWERS_KEPT: usize = 256;

fn read_all(db: &Library) -> HashMap<(ArtKind, String), (i64, ArtRecord)> {
    let rows: Vec<(String, String, i64, String)> = db
        .read(|c| {
            let mut statement = c.prepare("SELECT kind, id, checked_ms, data FROM apple_art")?;
            let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .unwrap_or_default();
    rows.into_iter()
        .filter_map(|(kind, id, at, data)| {
            let kind = match kind.as_str() {
                "artist" => ArtKind::Artist,
                "album" => ArtKind::Album,
                _ => return None,
            };
            Some(((kind, id), (at, serde_json::from_str(&data).ok()?)))
        })
        .collect()
}

fn write(db: &Library, kind: ArtKind, id: &str, record: &ArtRecord, now: i64) {
    let Ok(data) = serde_json::to_string(record) else { return };
    let result = db.write_quiet(|tx| {
        tx.execute(
            "INSERT INTO apple_art(kind, id, checked_ms, data) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(kind, id) DO UPDATE SET checked_ms = excluded.checked_ms, data = excluded.data",
            params![kind.id(), id, now, data],
        )?;
        Ok(())
    });
    if let Err(e) = result {
        tracing::warn!("Apple Music art not kept: {e}");
    }
}

fn keep_colors(db: &Library, kind: ArtKind, id: &str, of: ToneOf, source: &str, colors: ArtColors) {
    let _ = db.write_quiet(|tx| {
        let data: Option<String> = tx.query_row("SELECT data FROM apple_art WHERE kind = ?1 AND id = ?2", params![kind.id(), id], |r| r.get(0)).optional()?;
        let Some(mut record) = data.and_then(|d| serde_json::from_str::<ArtRecord>(&d).ok()) else { return Ok(()) };
        if record.keep_colors(of, source, colors) {
            tx.execute("UPDATE apple_art SET data = ?3 WHERE kind = ?1 AND id = ?2", params![kind.id(), id, serde_json::to_string(&record).unwrap_or_default()])?;
        }
        Ok(())
    });
}

/// the color a page or sheet takes from a picture's colors.
fn tone_color(colors: ArtColors) -> [u8; 3] {
    page::page_color(colors.bg)
}

fn fresh(checked_ms: i64, record: &ArtRecord, now: i64) -> bool {
    let current = record.version == RECORD_VERSION || record.apple_id.is_none();
    current && now - checked_ms < if record.has_art() { FOUND_KEEP_MS } else { MISSING_KEEP_MS }
}

/// the image's address at a width (never past its source), with its format.
fn sized_url(image: &ImageRef, width: u32, png: bool) -> String {
    let width = width.clamp(1, image.width);
    let height = ((u64::from(width) * u64::from(image.height) + u64::from(image.width) / 2) / u64::from(image.width)).max(1);
    let url = image.url.replace("{w}", &width.to_string()).replace("{h}", &height.to_string()).replace("{c}", "bb").replace("{f}", if png { "png" } else { "jpg" });
    // the logo is transparent only as a PNG, and its template names a JPEG.
    if png { url.replace("bb.jpg", "bb.png") } else { url }
}

/// widths are fetched in steps of this many pixels: the smallest that covers the screen, and few files across resizes.
const IMAGE_GRAIN: u32 = 256;

/// the width to fetch at for a needed width, never past the source.
fn step_width(image: &ImageRef, needed: u32) -> u32 {
    needed.max(1).div_ceil(IMAGE_GRAIN).saturating_mul(IMAGE_GRAIN).min(image.width)
}

/// the source width that fills a box when scaled to cover it.
fn fill_width(image: &ImageRef, width: u32, height: u32) -> u32 {
    let by_height = (u64::from(height) * u64::from(image.width)).div_ceil(u64::from(image.height));
    width.max(u32::try_from(by_height).unwrap_or(u32::MAX))
}

/// the source width that fits a box of `side` pixels.
fn fit_width(image: &ImageRef, side: u32) -> u32 {
    if image.width >= image.height { side } else { u32::try_from((u64::from(side) * u64::from(image.width)).div_ceil(u64::from(image.height))).unwrap_or(side) }
}

impl AppleArtSource {
    /// `motion_dir` holds the motion videos, cleared with the other caches.
    pub fn new(db: Library, client: Client, artwork: ArtworkCache, motion_dir: PathBuf, options: SourceOptions) -> crate::Result<Self> {
        Self::with_services(AppleMusic::shared(), Deezer::shared(), db, client, artwork, motion_dir, options)
    }

    pub fn with_services(apple: &'static AppleMusic, deezer: &'static Deezer, db: Library, client: Client, artwork: ArtworkCache, motion_dir: PathBuf, options: SourceOptions) -> crate::Result<Self> {
        let motion = MotionCache::new(motion_dir)?;
        let records = Mutex::new(read_all(&db));
        Ok(Self {
            inner: Arc::new(Inner {
                apple,
                deezer,
                db,
                client,
                artwork,
                motion,
                options,
                keys: Mutex::default(),
                records,
                answers: Mutex::default(),
                answer_turn: Default::default(),
                prefetching: Mutex::default(),
                album_calls: AtomicU64::default(),
                album_turn: tokio::sync::Mutex::default(),
                quiet: AtomicBool::new(false),
                pass_started: AtomicBool::new(false),
            }),
        })
    }

    fn stored(&self, kind: ArtKind, id: &str) -> Option<(i64, ArtRecord)> {
        self.inner.records.lock().unwrap().get(&(kind, id.to_string())).cloned()
    }

    fn store(&self, kind: ArtKind, id: &str, record: &ArtRecord, now: i64) {
        self.inner.records.lock().unwrap().insert((kind, id.to_string()), (now, record.clone()));
        write(&self.inner.db, kind, id, record, now);
    }

    fn remember(&self, ask: &ArtAsk, art: &AppleArt) {
        let turn = self.inner.answer_turn.fetch_add(1, Ordering::Relaxed);
        let mut answers = self.inner.answers.lock().unwrap();
        answers.insert((ask.kind, ask.id.clone(), ask.motion, ask.tall), (turn, art.clone()));
        if answers.len() > ANSWERS_KEPT
            && let Some(oldest) = answers.iter().min_by_key(|(_, (t, _))| *t).map(|(k, _)| k.clone())
        {
            answers.remove(&oldest);
        }
    }

    /// what shows for an artist or album, from memory only. `None` when nothing is known yet (never looked up, or the
    /// switch is off).
    pub fn known(&self, kind: ArtKind, id: &str, motion: bool, tall: bool) -> Option<KnownArt> {
        if !self.switched_on(kind) {
            return None;
        }
        let (_, record) = self.stored(kind, id)?;
        let moving = motion && record.motion.is_some();
        let shows = record.apple_id.is_some() && (moving || (kind == ArtKind::Artist && record.still.is_some()));
        let art = self.inner.answers.lock().unwrap().get(&(kind, id.to_string(), motion, tall)).map(|(_, art)| art.clone());
        // the last answer knows whether its video came, and so which picture showed.
        let tone = art.as_ref().and_then(|a| a.tone).or_else(|| record.colors_of(record.tone_of(moving)).map(tone_color));
        let tall = moving && record.tall.is_some();
        Some(KnownArt { shows, tall, fit: record.fit.filter(|_| tall), tone, logo: record.logo.as_ref().filter(|_| kind == ArtKind::Artist).map(|l| (l.width, l.height)), art: art.filter(|_| shows) })
    }

    /// looks an artist or album up and keeps its still art on disk at a size, behind lookups someone is waiting for,
    /// one at a time, and paused while Apple's limit lasts.
    pub async fn prefetch(&self, ask: ArtAsk) {
        if !self.switched_on(ask.kind) || !self.may_ask() {
            return;
        }
        if let Some((at, record)) = self.stored(ask.kind, &ask.id)
            && (fresh(at, &record, now_ms()) && self.inner.answers.lock().unwrap().contains_key(&(ask.kind, ask.id.clone(), ask.motion, ask.tall)) || !record.has_art())
        {
            return;
        }
        let Some(_turn) = self.inner.apple.prefetch_turn().await else { return };
        self.behind(ask.kind, &ask.id, self.art(&ask)).await;
    }

    /// looks an artist or album up and keeps its record, without fetching any image, behind lookups someone is
    /// waiting for. for results likely to be opened next.
    pub async fn prefetch_record(&self, kind: ArtKind, id: &str) {
        if !self.switched_on(kind) || !self.may_ask() || self.stored(kind, id).is_some_and(|(at, record)| fresh(at, &record, now_ms())) {
            return;
        }
        let Some(_turn) = self.inner.apple.prefetch_turn().await else { return };
        let _ = self.behind(kind, id, self.try_refresh(kind, id)).await;
    }

    /// keeps the records and playlists of the playing song's album and the next one's, with no image or video, so a
    /// player knows on its first frame whether there's a video. a newer call replaces the ones still waiting, so
    /// skipping through songs asks about few of them.
    pub async fn ready_albums(&self, playing: Option<&str>, next: Option<&str>) {
        let call = self.inner.album_calls.fetch_add(1, Ordering::Relaxed) + 1;
        let newest = || self.inner.album_calls.load(Ordering::Relaxed) == call;
        if !self.switched_on(ArtKind::Album) || !self.may_ask() {
            return;
        }
        {
            let _one = self.inner.album_turn.lock().await;
            if let Some(id) = playing.filter(|_| newest()) {
                self.keep_playlists(id).await;
            }
        }
        let Some(id) = next.filter(|_| newest()) else { return };
        let Some(_turn) = self.inner.apple.prefetch_turn().await else { return };
        if newest() {
            self.behind(ArtKind::Album, id, self.keep_playlists(id)).await;
        }
    }

    async fn keep_playlists(&self, album: &str) {
        let Some(record) = self.record(ArtKind::Album, album).await else { return };
        let keep = async |url: &Option<String>| {
            if let Some(url) = url
                && let Err(e) = self.inner.motion.master(url, !self.may_ask()).await
            {
                tracing::debug!("Apple Music motion art not read: {e}");
            }
        };
        tokio::join!(keep(&record.motion), keep(&record.tall));
    }

    /// runs a prefetch's lookup behind lookups someone is waiting for, until someone waits for this one.
    async fn behind<T>(&self, kind: ArtKind, id: &str, work: impl Future<Output = T>) -> T {
        struct Listed<'a>(&'a Inner, (ArtKind, String));
        impl Drop for Listed<'_> {
            fn drop(&mut self) {
                self.0.prefetching.lock().unwrap().remove(&self.1);
            }
        }
        let wanted = Arc::new(AtomicBool::new(false));
        let key = (kind, id.to_string());
        self.inner.prefetching.lock().unwrap().insert(key.clone(), wanted.clone());
        let _listed = Listed(&self.inner, key);
        super::PREFETCH.scope(wanted, work).await
    }

    /// the motion videos' cache, for Settings > Storage.
    pub fn motion_cache(&self) -> &MotionCache {
        &self.inner.motion
    }

    fn switched_on(&self, kind: ArtKind) -> bool {
        self.inner.apple.switches().allows(kind)
    }

    fn may_ask(&self) -> bool {
        self.inner.options.ask && !self.inner.client.is_offline()
    }

    /// what's kept, any age, without asking anyone.
    pub fn kept(&self, kind: ArtKind, id: &str) -> Option<ArtRecord> {
        self.switched_on(kind).then(|| self.stored(kind, id)).flatten().map(|(_, r)| r)
    }

    /// the kept record, asked for first when there is none. one that is due is used while it's asked for again.
    pub async fn record(&self, kind: ArtKind, id: &str) -> Option<ArtRecord> {
        if !self.switched_on(kind) {
            return None;
        }
        if let Some((at, record)) = self.stored(kind, id) {
            if self.may_ask() && !fresh(at, &record, now_ms()) {
                let (this, id) = (self.clone(), id.to_string());
                tokio::spawn(async move {
                    this.refresh(kind, &id).await;
                });
            }
            return Some(record);
        }
        if !self.may_ask() {
            return None;
        }
        let waiting = self.inner.apple.foreground();
        // a prefetch of this one already running goes ahead as this lookup.
        if waiting.is_some()
            && let Some(wanted) = self.inner.prefetching.lock().unwrap().get(&(kind, id.to_string()))
        {
            wanted.store(true, Ordering::Relaxed);
        }
        self.refresh(kind, id).await
    }

    async fn refresh(&self, kind: ArtKind, id: &str) -> Option<ArtRecord> {
        match self.try_refresh(kind, id).await {
            Ok(record) => Some(record),
            Err(e) => {
                tracing::info!("Apple Music art for {} {id} not asked: {e}", kind.id());
                self.stored(kind, id).map(|(_, r)| r)
            }
        }
    }

    async fn try_refresh(&self, kind: ArtKind, id: &str) -> Result<ArtRecord, AppleError> {
        let key = format!("{}:{id}", kind.id());
        let lock = KeyLock::take(&self.inner.keys, &key);
        let _guard = lock.lock.lock().await;
        let old = self.stored(kind, id);
        if let Some((at, record)) = &old
            && fresh(*at, record, now_ms())
        {
            return Ok(record.clone());
        }
        let old = old.map(|(_, r)| r);
        let mut record = self.look_up(kind, id, old.as_ref(), Instant::now() + LOOKUP_TIME).await?;
        if let Some(old) = &old {
            for of in [ToneOf::Still, ToneOf::Frame, ToneOf::Portrait] {
                if old.tone_image(of).is_some() && old.tone_image(of) == record.tone_image(of) {
                    *record.colors_mut(of) = old.colors_of(of);
                }
            }
            if (&old.frame, &old.tall_frame) == (&record.frame, &record.tall_frame) {
                (record.fit, record.fit_read) = (old.fit, old.fit_read);
            }
        }
        self.store(kind, id, &record, now_ms());
        Ok(record)
    }

    async fn editorial(&self, kind: ArtKind, apple_id: &str, deadline: Instant) -> Result<Editorial, AppleError> {
        let (apple, db) = (self.inner.apple, &self.inner.db);
        match kind {
            ArtKind::Artist => apple.artist_editorial(db, apple_id, deadline).await,
            ArtKind::Album => apple.album_editorial(db, apple_id, deadline).await,
        }
    }

    /// a known match is asked for its art again, a new one is matched first.
    async fn look_up(&self, kind: ArtKind, id: &str, old: Option<&ArtRecord>, deadline: Instant) -> Result<ArtRecord, AppleError> {
        if let Some(old) = old
            && let Some(known) = &old.apple_id
        {
            match self.editorial(kind, known, deadline).await {
                Ok(editorial) => return Ok(ArtRecord::found(known.clone(), old.matched_by, editorial)),
                // gone from the catalog: matched again.
                Err(AppleError::Http(404)) => {}
                Err(e) => return Err(e),
            }
        }
        let inner = &self.inner;
        let services = Services { apple: inner.apple, deezer: inner.deezer, db: &inner.db, barcodes: inner.options.barcodes.then_some(&inner.client) };
        let found = match kind {
            ArtKind::Artist => {
                let Some(artist) = inner.db.artist(id).ok().flatten() else { return Ok(ArtRecord::default()) };
                matching::artist(&services, id, &artist.name, deadline).await?
            }
            ArtKind::Album => matching::album(&services, id, deadline).await?,
        };
        let Some((apple_id, by)) = found else { return Ok(ArtRecord::default()) };
        let editorial = self.editorial(kind, &apple_id, deadline).await?;
        Ok(ArtRecord::found(apple_id, Some(by), editorial))
    }

    /// the art to show for `ask`, or `None` to show none.
    pub async fn art(&self, ask: &ArtAsk) -> Option<AppleArt> {
        let record = self.record(ask.kind, &ask.id).await?;
        record.apple_id.as_ref()?;
        let offline = !self.may_ask();
        let moving = ask.motion && record.motion.is_some();
        let artist = ask.kind == ArtKind::Artist;
        // the still is wanted where the video can't stand on its own frame, and fetched alongside the rest.
        let still_with = artist && (!moving || record.frame.is_none());
        let fill = |image: &ImageRef| fill_width(image, ask.width, ask.height);
        let (master, first_frame) = match (&record.tall, ask.tall) {
            (Some(tall), true) => (Some(tall), &record.tall_frame),
            _ => (record.motion.as_ref(), &record.frame),
        };
        let motion = async {
            let Some(master) = master.filter(|_| ask.motion) else { return (None, None) };
            let video = self.video(master, ask, offline).await;
            let frame = match (&video, first_frame) {
                (Some(_), Some(frame)) => self.image(frame, fill(frame), false, offline || ask.video_alone).await.map(ArtImage::from),
                _ => None,
            };
            (video, frame)
        };
        let still = async {
            match record.still.as_ref().filter(|_| still_with) {
                Some(still) => self.image(still, fill(still), false, offline).await.map(ArtImage::from),
                None => None,
            }
        };
        let logo = async {
            match record.logo.as_ref().filter(|_| artist && ask.logo_px > 0) {
                Some(logo) => self.image(logo, fit_width(logo, ask.logo_px), true, offline).await.map(ArtImage::from),
                None => None,
            }
        };
        // both are read, so a later visit with the other motion choice has its tone on its first frame, and the
        // artist's picture's, so the About sheet has its color when it opens.
        let colors = async {
            // nothing takes an album's tone.
            if ask.video_alone || !artist {
                return (None, None, None);
            }
            tokio::join!(
                self.colors(ask.kind, &ask.id, &record, ToneOf::Still, offline),
                self.colors(ask.kind, &ask.id, &record, ToneOf::Frame, offline),
                self.colors(ask.kind, &ask.id, &record, ToneOf::Portrait, offline)
            )
        };
        let ((video, frame), mut still, logo, (still_colors, frame_colors, portrait_colors)) = tokio::join!(motion, still, logo, colors);
        if video.is_none() && still.is_none() && artist
            && let Some(source) = &record.still
        {
            still = self.image(source, fill(source), false, offline).await.map(ArtImage::from);
        }
        if video.is_none() && still.is_none() {
            return None;
        }
        let tone = match record.tone_of(video.is_some()) {
            ToneOf::Still => still_colors,
            ToneOf::Frame => frame_colors,
            ToneOf::Portrait => portrait_colors,
        }
        .map(tone_color);
        let art = AppleArt { still: if video.is_some() && frame.is_some() { None } else { still }, logo, frame, video, tone };
        self.remember(ask, &art);
        if !artist && !offline && record.tall.is_some() && !record.fit_read {
            let (this, id) = (self.clone(), ask.id.clone());
            tokio::spawn(async move { this.read_fit(&id, &record).await });
        }
        Some(art)
    }

    /// works out where an album's square cover sits in its tall one from small copies of their first frames, once, and
    /// keeps it in the record.
    async fn read_fit(&self, album: &str, record: &ArtRecord) {
        let (Some(square), Some(tall)) = (&record.frame, &record.tall_frame) else { return };
        let lock = KeyLock::take(&self.inner.keys, &format!("fit:{album}"));
        let _guard = lock.lock.lock().await;
        if self.stored(ArtKind::Album, album).is_none_or(|(_, now)| now.fit_read) {
            return;
        }
        let (square_url, tall_url) = (sized_url(square, fit::WIDTH, false), sized_url(tall, fit::WIDTH, false));
        let artwork = &self.inner.artwork;
        let (Ok(square_file), Ok(tall_file)) = tokio::join!(artwork.web_image(&square_url), artwork.web_image(&tall_url)) else { return };
        let found = tokio::task::spawn_blocking(move || {
            let read = |file: CoverArt| crate::artwork::decode(&std::fs::read(&file.path).ok()?).ok();
            Some(fit::find(&read(square_file)?, &read(tall_file)?))
        });
        let Ok(Some(found)) = found.await else { return };
        let Some((checked, mut now)) = self.stored(ArtKind::Album, album) else { return };
        if (&now.frame, &now.tall_frame) == (&record.frame, &record.tall_frame) {
            (now.fit, now.fit_read) = (found, true);
            self.store(ArtKind::Album, album, &now, checked);
        }
    }

    /// the artist's own picture as Apple's About sheet shows it, from memory only: `None` without one (no match, the
    /// switch off, never looked up). its image is `None` here, its tone once read.
    pub fn portrait_known(&self, id: &str) -> Option<Portrait> {
        let record = self.kept(ArtKind::Artist, id)?;
        record.apple_id.as_ref()?;
        record.portrait.as_ref()?;
        Some(Portrait { image: None, tone: record.portrait_colors.map(tone_color) })
    }

    /// the artist's own picture fetched to fill a square `side` pixels a side, with its tone.
    pub async fn portrait(&self, id: &str, side: u32) -> Option<Portrait> {
        let record = self.record(ArtKind::Artist, id).await?;
        record.apple_id.as_ref()?;
        let source = record.portrait.as_ref()?;
        let offline = !self.may_ask();
        let (image, colors) = tokio::join!(
            self.image(source, fill_width(source, side, side), false, offline),
            self.colors(ArtKind::Artist, id, &record, ToneOf::Portrait, offline)
        );
        Some(Portrait { image: Some(image?.into()), tone: colors.map(tone_color) })
    }

    /// the artist's logo on its own, for a page without a banner, `side` pixels on its longest side.
    pub async fn logo(&self, id: &str, side: u32) -> Option<ArtImage> {
        let record = self.record(ArtKind::Artist, id).await?;
        let logo = record.logo.as_ref()?;
        self.image(logo, fit_width(logo, side), true, !self.may_ask()).await.map(ArtImage::from)
    }

    /// the kept colors of one picture, read now when they aren't yet.
    async fn colors(&self, kind: ArtKind, id: &str, record: &ArtRecord, of: ToneOf, offline: bool) -> Option<ArtColors> {
        if let Some(colors) = record.colors_of(of) {
            return Some(colors);
        }
        let source = record.tone_image(of)?;
        let image = self.colors_image(source, offline).await?;
        let colors = self.inner.artwork.colors(&image).await?;
        if let Some((_, record)) = self.inner.records.lock().unwrap().get_mut(&(kind, id.to_string())) {
            record.keep_colors(of, &source.url, colors);
        }
        keep_colors(&self.inner.db, kind, id, of, &source.url, colors);
        Some(colors)
    }

    /// the copy colors are read from: [`colors::SOURCE_SIDE`] on its longest side, else offline the smallest kept size
    /// past it, else the largest kept.
    async fn colors_image(&self, source: &ImageRef, offline: bool) -> Option<CoverArt> {
        let width = fit_width(source, colors::SOURCE_SIDE).min(source.width);
        let artwork = &self.inner.artwork;
        if !offline {
            match artwork.web_image(&sized_url(source, width, false)).await {
                Ok(image) => return Some(image),
                Err(e) => tracing::debug!("Apple Music image not fetched: {e}"),
            }
        }
        let grains = (width.div_ceil(IMAGE_GRAIN)..=source.width.div_ceil(IMAGE_GRAIN)).map(|k| k * IMAGE_GRAIN);
        let widths = std::iter::once(width).chain(grains).chain(IMAGE_STEPS).chain(std::iter::once(source.width));
        match widths.filter(|w| (width..=source.width).contains(w)).find_map(|w| artwork.kept_web_image(&sized_url(source, w, false))) {
            Some(image) => Some(image),
            None => self.image(source, width, false, true).await,
        }
    }

    /// the image at the step for `width`, else any size already kept.
    async fn image(&self, image: &ImageRef, width: u32, png: bool, offline: bool) -> Option<CoverArt> {
        let artwork = &self.inner.artwork;
        if !offline {
            match artwork.web_image(&sized_url(image, step_width(image, width), png)).await {
                Ok(cover) => return Some(cover),
                Err(e) => tracing::debug!("Apple Music image not fetched: {e}"),
            }
        }
        // every step a file may have been kept at, largest first, then the fixed sizes older files were kept at.
        let grains = (1..=image.width.div_ceil(IMAGE_GRAIN)).rev().map(|k| k * IMAGE_GRAIN);
        let widths = std::iter::once(step_width(image, width)).chain(grains).chain(IMAGE_STEPS.into_iter().rev()).chain(std::iter::once(image.width));
        widths.filter(|w| *w <= image.width).find_map(|w| artwork.kept_web_image(&sized_url(image, w, png)))
    }

    async fn video(&self, master: &str, ask: &ArtAsk, offline: bool) -> Option<MotionVideo> {
        let motion = &self.inner.motion;
        let text = match motion.master(master, offline).await {
            Ok(text) => text,
            Err(e) => {
                tracing::debug!("Apple Music motion art not read: {e}");
                return None;
            }
        };
        let all = hls::variants(&text, master);
        let chosen = hls::pick(&all, ask.width, ask.height, ask.hevc_in_hardware)?;
        let file = motion.kept(&chosen.url);
        if file.is_none() && offline {
            let kept: Vec<hls::Variant> = all.iter().filter(|v| motion.has(&v.url)).cloned().collect();
            let chosen = hls::pick(&kept, ask.width, ask.height, ask.hevc_in_hardware)?;
            return Some(MotionVideo::of(chosen, motion.kept(&chosen.url)));
        }
        Some(MotionVideo::of(chosen, file))
    }

    /// the variant kept as one file, downloaded now if it isn't yet, so it plays from disk and offline.
    pub async fn motion_file(&self, video: &MotionVideo) -> crate::Result<PathBuf> {
        self.inner.motion.fetch(&video.playlist, !self.may_ask()).await
    }

    /// the variant's file for a player to open now: kept, or the download that keeps it, started here the first time.
    pub async fn motion_open(&self, video: &MotionVideo) -> crate::Result<MotionFile> {
        let motion = &self.inner.motion;
        if let Some(path) = motion.kept(&video.playlist) {
            return Ok(MotionFile::Kept(path));
        }
        let (this, wanted) = (self.clone(), video.clone());
        let mut whole = tokio::spawn(async move { this.motion_file(&wanted).await });
        tokio::select! {
            growing = motion.started(&video.playlist) => Ok(MotionFile::Growing(growing)),
            file = &mut whole => file.map_err(|e| crate::Error::Network(e.to_string()))?.map(MotionFile::Kept),
        }
    }

    /// the system saves power or runs hot: the artist pass waits meanwhile.
    pub fn set_quiet(&self, quiet: bool) {
        self.inner.quiet.store(quiet, Ordering::Relaxed);
    }

    /// a slow pass that keeps every library artist's record ready, album artists first, with no images, so their
    /// pages open straight into their banner. it waits while the artist switch is off, offline, quiet, or `may_run`
    /// says no (a metered connection). `None` once started.
    pub fn artist_pass(&self, timing: PassTiming, may_run: impl Fn() -> bool + Send + Sync + 'static) -> Option<impl Future<Output = ()> + Send + 'static> {
        if self.inner.pass_started.swap(true, Ordering::Relaxed) {
            return None;
        }
        let this = self.clone();
        Some(async move { this.run_pass(timing, may_run).await })
    }

    async fn run_pass(&self, timing: PassTiming, may_run: impl Fn() -> bool) {
        let mut pace = Pace { timing, failing: None };
        let mut queue = VecDeque::new();
        let mut listed: Option<Instant> = None;
        let mut wait = timing.gap;
        loop {
            tokio::time::sleep(wait).await;
            wait = timing.gap;
            if !self.switched_on(ArtKind::Artist) || !self.may_ask() || self.inner.quiet.load(Ordering::Relaxed) || !may_run() {
                continue;
            }
            let now = now_ms();
            while queue.front().is_some_and(|id: &String| self.stored(ArtKind::Artist, id).is_some_and(|(at, record)| fresh(at, &record, now))) {
                queue.pop_front();
            }
            let Some(id) = queue.pop_front() else {
                // an empty library (before its first sync) is listed again at the next turn.
                if listed.is_none_or(|at| at.elapsed() >= timing.rest)
                    && let Some(order) = self.pass_order(now)
                {
                    listed = Some(Instant::now());
                    queue = order.into();
                    wait = Duration::ZERO;
                }
                continue;
            };
            let Some(_turn) = self.inner.apple.prefetch_turn().await else { return };
            // a failed artist waits for the next listing.
            wait = match self.behind(ArtKind::Artist, &id, self.try_refresh(ArtKind::Artist, &id)).await {
                Ok(_) => pace.looked(),
                Err(e) => {
                    tracing::debug!("artist pass: {e}");
                    pace.failed()
                }
            };
        }
    }

    /// the library's artists not looked up lately: those with albums first, most played first, then the others.
    /// `None` while the library has no artists.
    fn pass_order(&self, now: i64) -> Option<Vec<String>> {
        let ids: Vec<String> = self
            .inner
            .db
            .read(|c| {
                let mut statement = c.prepare(
                    "SELECT a.id FROM artist a
                     ORDER BY EXISTS (SELECT 1 FROM album al WHERE al.artist_id = a.id) DESC,
                              coalesce((SELECT sum(al.play_count) FROM album al WHERE al.artist_id = a.id), 0) DESC,
                              a.sort_name",
                )?;
                let rows = statement.query_map([], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
                Ok(rows)
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return None;
        }
        let records = self.inner.records.lock().unwrap();
        Some(ids.into_iter().filter(|id| !records.get(&(ArtKind::Artist, id.clone())).is_some_and(|(at, record)| fresh(*at, record, now))).collect())
    }
}

/// the artist pass's wait before its next lookup.
struct Pace {
    timing: PassTiming,
    failing: Option<Duration>,
}

impl Pace {
    fn looked(&mut self) -> Duration {
        self.failing = None;
        self.timing.gap
    }

    fn failed(&mut self) -> Duration {
        let wait = self.failing.map_or(self.timing.backoff, |w| (w * 2).min(self.timing.backoff_max));
        self.failing = Some(wait);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::super::ArtSwitches;
    use super::super::tests::{jwt, library, serve_token};
    use super::*;
    use crate::client::{Album, Artist, ClientConfig, Credentials, MusicFolder, Song};
    use serde_json::json;
    use wiremock::matchers::{method, path, path_regex, query_param};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    fn png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// the tone read from a picture of one color.
    fn bg_of(rgb: [u8; 3]) -> Option<[u8; 3]> {
        colors::art_colors(&image::load_from_memory(&png(48, 24, rgb)).unwrap().into_rgba8()).map(|c| c.bg)
    }

    fn tone_of(rgb: [u8; 3]) -> Option<[u8; 3]> {
        bg_of(rgb).map(page::page_color)
    }

    struct Rig {
        apple: MockServer,
        deezer: MockServer,
        _dir: tempfile::TempDir,
        db: Library,
        source: AppleArtSource,
    }

    fn leak<T>(value: T) -> &'static T {
        Box::leak(Box::new(value))
    }

    async fn rig(switches: ArtSwitches) -> Rig {
        let apple = MockServer::start().await;
        let deezer = MockServer::start().await;
        serve_token(&apple, &jwt(4_000_000_000)).await;
        let (dir, db) = library();
        db.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cur = db.begin_sync("1", None, false).unwrap();
        db.apply_artists("1", &cur, 1, &[Artist { id: "ar1".into(), name: "Seed Band".into(), ..Default::default() }, Artist { id: "ar2".into(), name: "Quiet Band".into(), ..Default::default() }]).unwrap();
        db.apply_albums("1", &cur, 2, &[
            Album { id: "al1".into(), name: "First Light".into(), artist: Some("Seed Band".into()), artist_id: Some("ar1".into()), ..Default::default() },
            Album { id: "al2".into(), name: "Low Tide".into(), artist: Some("Quiet Band".into()), artist_id: Some("ar2".into()), ..Default::default() },
        ]).unwrap();
        let song = |id: &str, album: &str, artist: &str, isrc: &[&str]| Song { id: id.into(), title: id.into(), album_id: Some(album.into()), artist_id: Some(artist.into()), isrc: isrc.iter().map(|i| i.to_string()).collect(), ..Default::default() };
        db.apply_songs("1", &cur, 3, &[song("s1", "al1", "ar1", &["QZTEST000001"]), song("s2", "al2", "ar2", &[])]).unwrap();
        let apple_music = leak(AppleMusic::new(apple.uri(), apple.uri()).with_pace(Duration::from_millis(1)));
        apple_music.set_switches(switches);
        let dz = leak(Deezer::new(deezer.uri()).with_timing(Duration::from_millis(1), Duration::from_secs(5)));
        let client = Client::new(ClientConfig::new("http://127.0.0.1:9", Credentials::new("u", "p"))).unwrap();
        let artwork = ArtworkCache::new(client.clone(), crate::artwork::ArtworkConfig { dir: dir.path().join("art"), max_bytes: u64::MAX }).unwrap();
        let source = AppleArtSource::with_services(apple_music, dz, db.clone(), client, artwork, dir.path().join("motion"), SourceOptions { ask: true, barcodes: false }).unwrap();
        Rig { apple, deezer, _dir: dir, db, source }
    }

    fn image_json(server: &MockServer, name: &str, width: u32, height: u32) -> serde_json::Value {
        json!({"url": format!("{}/img/{name}/{{w}}x{{h}}bb.jpg", server.uri()), "width": width, "height": height})
    }

    async fn serve_images(server: &MockServer) {
        Mock::given(method("GET")).and(path_regex("^/img/still/")).respond_with(ResponseTemplate::new(200).set_body_bytes(png(48, 24, [200, 30, 30]))).mount(server).await;
        Mock::given(method("GET")).and(path_regex("^/img/frame/")).respond_with(ResponseTemplate::new(200).set_body_bytes(png(48, 27, [30, 30, 200]))).mount(server).await;
        Mock::given(method("GET")).and(path_regex("^/img/logo/")).respond_with(ResponseTemplate::new(200).set_body_bytes(png(4, 1, [250, 250, 250]))).mount(server).await;
    }

    async fn serve_artist(server: &MockServer, id: &str, still: bool, motion: bool) {
        let mut art = serde_json::Map::new();
        if still {
            art.insert("centeredFullscreenBackground".into(), image_json(server, "still", 4320, 2160));
        }
        art.insert("musicContentColorLogoTrimmed".into(), image_json(server, "logo", 1200, 300));
        let mut video = serde_json::Map::new();
        if motion {
            video.insert("motionArtistFullscreen16x9".into(), json!({"video": format!("{}/hls/master.m3u8", server.uri()).replace("http://", "https://"), "previewFrame": image_json(server, "frame", 3840, 2160)}));
        }
        Mock::given(method("GET")).and(path(format!("/v1/catalog/us/artists/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": id, "attributes": {"name": "Seed Band", "editorialArtwork": art, "editorialVideo": video}}]})))
            .mount(server).await;
    }

    fn catalog_requests(requests: &[Request]) -> Vec<String> {
        requests.iter().filter(|r| r.url.path().starts_with("/v1/")).map(|r| r.url.path().to_string()).collect()
    }

    fn ask(kind: ArtKind, id: &str, motion: bool) -> ArtAsk {
        ArtAsk { kind, id: id.into(), width: 1600, height: 600, logo_px: 400, motion, hevc_in_hardware: true, tall: false, video_alone: false }
    }

    /// the catalog's page color for a hero banner is the whole hero's, so the tone is read from it, not the crop shown.
    #[test]
    fn a_hero_banners_tone_comes_from_the_whole_hero() {
        let image = |url: &str| Some(ImageRef { url: url.into(), width: 3975, height: 3975 });
        let record = ArtRecord::found("1".into(), None, Editorial { still: image("crop"), uncropped: image("whole"), frame: image("frame"), ..Editorial::default() });
        assert_eq!(record.tone_image(record.tone_of(false)).map(|i| i.url.as_str()), Some("whole"));
        assert_eq!(record.tone_image(record.tone_of(true)).map(|i| i.url.as_str()), Some("frame"), "the video's own frame while it shows");
    }

    /// Apple's About sheet shows the artist's own picture, not the banner, in that picture's color.
    #[tokio::test]
    async fn the_about_sheet_gets_the_artists_own_picture_and_its_tone() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).and(query_param("filter[isrc]", "QZTEST000001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}, "albums": {"data": [{"id": "600"}]}}}]})))
            .mount(&r.apple).await;
        let still = json!({"centeredFullscreenBackground": image_json(&r.apple, "still", 4320, 2160)});
        Mock::given(method("GET")).and(path("/v1/catalog/us/artists/500"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "500", "attributes": {"name": "Seed Band", "artwork": image_json(&r.apple, "portrait", 1200, 1200), "editorialArtwork": still}}]})))
            .mount(&r.apple).await;
        serve_images(&r.apple).await;
        Mock::given(method("GET")).and(path_regex("^/img/portrait/")).respond_with(ResponseTemplate::new(200).set_body_bytes(png(32, 32, [30, 160, 60]))).mount(&r.apple).await;
        assert!(r.source.portrait_known("ar1").is_none(), "nothing known before the lookup");
        let art = r.source.art(&ask(ArtKind::Artist, "ar1", false)).await.expect("a still banner");
        assert_eq!(art.tone, tone_of([200, 30, 30]), "the page keeps the banner's tone");
        assert_eq!(r.source.portrait_known("ar1").and_then(|p| p.tone), tone_of([30, 160, 60]), "read with the banner, ready when the sheet opens");
        let portrait = r.source.portrait("ar1", 1120).await.expect("the artist's picture");
        assert_eq!(portrait.image.map(|i| (i.width, i.height)), Some((32, 32)));
        assert_eq!(portrait.tone, tone_of([30, 160, 60]));
    }

    #[tokio::test]
    async fn the_librarys_isrcs_find_the_artist_before_deezer_or_a_name_search() {
        let r = rig(ArtSwitches::default()).await;
        crate::deezer::set_setting(&r.db, Some(true)).unwrap();
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).and(query_param("filter[isrc]", "QZTEST000001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}, "albums": {"data": [{"id": "600"}]}}}]})))
            .mount(&r.apple).await;
        serve_artist(&r.apple, "500", true, false).await;
        serve_images(&r.apple).await;
        let art = r.source.art(&ask(ArtKind::Artist, "ar1", true)).await.expect("a still banner");
        assert!(art.still.is_some() && art.video.is_none());
        assert_eq!(art.logo.as_ref().map(|l| (l.width, l.height)), Some((4, 1)));
        assert_eq!(art.tone, tone_of([200, 30, 30]), "from the still");
        assert_eq!(catalog_requests(&r.apple.received_requests().await.unwrap()), ["/v1/catalog/us/songs", "/v1/catalog/us/artists/500"]);
        assert!(r.deezer.received_requests().await.unwrap().is_empty(), "Deezer isn't asked when the tags answer");
        let kept = r.source.kept(ArtKind::Artist, "ar1").unwrap();
        assert_eq!((kept.apple_id.as_deref(), kept.matched_by, kept.colors.map(|c| c.bg)), (Some("500"), Some(MatchedBy::Isrc), bg_of([200, 30, 30])));
    }

    /// a page's first frame lays out from memory: nothing before a lookup, then what shows, and after a restart the
    /// kept record alone.
    #[tokio::test]
    async fn a_looked_up_artist_is_known_at_once_and_after_a_restart() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}}}]}))).mount(&r.apple).await;
        serve_artist(&r.apple, "500", true, false).await;
        serve_images(&r.apple).await;
        assert_eq!(r.source.known(ArtKind::Artist, "ar1", false, false), None, "never looked up: nothing known");
        let art = r.source.art(&ask(ArtKind::Artist, "ar1", false)).await.unwrap();
        let known = r.source.known(ArtKind::Artist, "ar1", false, false).unwrap();
        assert!(known.shows);
        assert_eq!((known.tone, known.logo, known.art.as_ref()), (tone_of([200, 30, 30]), Some((1200, 300)), Some(&art)));
        let inner = &r.source.inner;
        let reopened = AppleArtSource::with_services(inner.apple, inner.deezer, r.db.clone(), inner.client.clone(), inner.artwork.clone(), r.source.motion_cache().dir().to_path_buf(), inner.options).unwrap();
        let known = reopened.known(ArtKind::Artist, "ar1", false, false).unwrap();
        assert!(known.shows && known.art.is_none(), "the banner's room is kept while its files are read again");
        assert_eq!(known.tone, tone_of([200, 30, 30]));
    }

    #[tokio::test]
    async fn an_artist_without_a_banner_still_has_a_logo() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}}}]}))).mount(&r.apple).await;
        serve_artist(&r.apple, "500", false, false).await;
        serve_images(&r.apple).await;
        assert_eq!(r.source.art(&ask(ArtKind::Artist, "ar1", true)).await, None, "no banner");
        let known = r.source.known(ArtKind::Artist, "ar1", true, false).unwrap();
        assert_eq!((known.shows, known.logo), (false, Some((1200, 300))));
        assert_eq!(r.source.logo("ar1", 400).await.map(|l| (l.width, l.height)), Some((4, 1)));
    }

    async fn serve_namesakes(server: &MockServer) {
        Mock::given(method("GET")).and(path("/v1/catalog/us/search")).and(query_param("types", "artists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": {"artists": {"data": [
                {"id": "701", "attributes": {"name": "QUIET BAND"}},
                {"id": "704", "attributes": {"name": "quiet band"}},
                {"id": "702", "attributes": {"name": "Quiet Band"}},
                {"id": "703", "attributes": {"name": "Quiet Bandits"}}]}}})))
            .mount(server).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/artists/701/albums")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "1", "attributes": {"name": "Loud"}}]}))).mount(server).await;
        // a namesake without albums: Apple answers 404 for the list.
        Mock::given(method("GET")).and(path("/v1/catalog/us/artists/704/albums")).respond_with(ResponseTemplate::new(404)).mount(server).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/artists/702/albums")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "2", "attributes": {"name": "Low Tide - Single"}}]}))).mount(server).await;
    }

    #[tokio::test]
    async fn without_isrcs_deezers_are_used_only_with_its_switch_on() {
        let r = rig(ArtSwitches::default()).await;
        crate::deezer::set_setting(&r.db, Some(true)).unwrap();
        Mock::given(method("GET")).and(path("/search/artist")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": 77, "name": "Quiet Band", "nb_fan": 10}]}))).mount(&r.deezer).await;
        Mock::given(method("GET")).and(path("/artist/77/top")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": 1001, "title": "Low", "artist": {"id": 77, "name": "Quiet Band"}}]}))).mount(&r.deezer).await;
        Mock::given(method("GET")).and(path("/track/1001")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 1001, "isrc": "QZTEST000777"}))).mount(&r.deezer).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).and(query_param("filter[isrc]", "QZTEST000777"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Quiet Band", "albumName": "Low Tide"}, "relationships": {"artists": {"data": [{"id": "702"}]}}}]})))
            .mount(&r.apple).await;
        serve_namesakes(&r.apple).await;
        serve_artist(&r.apple, "702", true, false).await;
        serve_images(&r.apple).await;
        assert!(r.source.art(&ask(ArtKind::Artist, "ar2", false)).await.is_some());
        assert_eq!(r.source.kept(ArtKind::Artist, "ar2").unwrap().matched_by, Some(MatchedBy::Deezer));
        assert!(!catalog_requests(&r.apple.received_requests().await.unwrap()).iter().any(|p| p.ends_with("/search")), "no name search");

        let r = rig(ArtSwitches::default()).await;
        crate::deezer::set_setting(&r.db, Some(false)).unwrap();
        serve_namesakes(&r.apple).await;
        serve_artist(&r.apple, "702", true, false).await;
        serve_images(&r.apple).await;
        assert!(r.source.art(&ask(ArtKind::Artist, "ar2", false)).await.is_some());
        let kept = r.source.kept(ArtKind::Artist, "ar2").unwrap();
        assert_eq!((kept.apple_id.as_deref(), kept.matched_by), (Some("702"), Some(MatchedBy::Name)), "the namesake with the library's album");
        assert!(r.deezer.received_requests().await.unwrap().is_empty(), "Deezer off means no Deezer request");
    }

    #[tokio::test]
    async fn a_name_alone_with_no_shared_album_is_no_match() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/search")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": {"artists": {"data": [{"id": "701", "attributes": {"name": "Quiet Band"}}]}}}))).mount(&r.apple).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/artists/701/albums")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "1", "attributes": {"name": "Loud"}}]}))).mount(&r.apple).await;
        assert_eq!(r.source.art(&ask(ArtKind::Artist, "ar2", true)).await, None);
        assert_eq!(r.source.kept(ArtKind::Artist, "ar2"), Some(ArtRecord::default()), "the miss is kept, so it isn't asked on every view");
    }

    const MASTER: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,CODECS=\"avc1.64001f\",RESOLUTION=1280x720\nv720.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,CODECS=\"avc1.640028\",RESOLUTION=1920x1080\nv1080.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=600000,CODECS=\"hvc1.2.4.L123.B0\",RESOLUTION=1920x1080\nh1080.m3u8\n";

    async fn motion_rig(still: bool) -> Rig {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}}}]}))).mount(&r.apple).await;
        serve_artist(&r.apple, "500", still, true).await;
        serve_images(&r.apple).await;
        r
    }

    /// the master's address is https (the catalog's), served here over http.
    fn served_master(r: &Rig) {
        let record = r.source.kept(ArtKind::Artist, "ar1").unwrap();
        let path = r.source.motion_cache().dir().join(format!("{:x}", md5::compute(record.motion.unwrap()))).with_extension("m3u8");
        std::fs::write(path, MASTER.replace("v720", &format!("{}/hls/v720", r.apple.uri())).replace("v1080", &format!("{}/hls/v1080", r.apple.uri())).replace("h1080", &format!("{}/hls/h1080", r.apple.uri()))).unwrap();
    }

    /// the side player asks for the album's 3:4 motion cover and the album page for the square one, both read in one
    /// lookup and kept.
    #[tokio::test]
    async fn an_album_offers_its_tall_motion_to_the_side_player_and_its_square_one_to_the_page() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}, "albums": {"data": [{"id": "600"}]}}}]})))
            .mount(&r.apple).await;
        let master = |shape: &str| format!("{}/hls/{shape}.m3u8", r.apple.uri()).replace("http://", "https://");
        let video = |shape: &str| json!({"video": master(shape), "previewFrame": image_json(&r.apple, "frame", 1080, 1080)});
        Mock::given(method("GET")).and(path("/v1/catalog/us/albums/600"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "600", "attributes": {"name": "First Light", "editorialVideo": {"motionDetailSquare": video("square"), "motionDetailTall": video("tall")}}}]})))
            .mount(&r.apple).await;
        serve_images(&r.apple).await;
        let record = r.source.record(ArtKind::Album, "al1").await.unwrap();
        assert_eq!((record.motion, record.tall), (Some(master("square")), Some(master("tall"))));
        let tall = |motion| r.source.known(ArtKind::Album, "al1", motion, false).unwrap().tall;
        assert!(tall(true) && !tall(false), "known at once, and only while motion may play");
        for shape in ["square", "tall"] {
            let path = r.source.motion_cache().dir().join(format!("{:x}", md5::compute(master(shape)))).with_extension("m3u8");
            std::fs::write(path, MASTER.replace("v720", &format!("{}/hls/{shape}-v720", r.apple.uri())).replace("v1080", &format!("{}/hls/{shape}-v1080", r.apple.uri())).replace("h1080", &format!("{}/hls/{shape}-h1080", r.apple.uri()))).unwrap();
        }
        let dock = r.source.art(&ArtAsk { tall: true, ..ask(ArtKind::Album, "al1", true) }).await.unwrap();
        assert!(dock.video.unwrap().playlist.contains("/tall-"));
        let page = r.source.art(&ask(ArtKind::Album, "al1", true)).await.unwrap();
        assert!(page.video.unwrap().playlist.contains("/square-"));
        let albums = r.apple.received_requests().await.unwrap().iter().filter(|q| q.url.path() == "/v1/catalog/us/albums/600").count();
        assert_eq!(albums, 1, "both shapes come from one lookup");
    }

    #[tokio::test]
    async fn motion_plays_where_it_may_and_the_still_shows_otherwise() {
        let r = motion_rig(true).await;
        assert!(r.source.record(ArtKind::Artist, "ar1").await.is_some());
        let unplayable = r.source.art(&ask(ArtKind::Artist, "ar1", true)).await.unwrap();
        assert!(unplayable.video.is_none() && unplayable.still.is_some());
        assert_eq!(unplayable.tone, tone_of([200, 30, 30]), "no video, so the still shows and gives the tone");
        served_master(&r);
        let moving = r.source.art(&ask(ArtKind::Artist, "ar1", true)).await.unwrap();
        let video = moving.video.as_ref().unwrap();
        assert_eq!((video.codec, video.width), (VideoCodec::Hevc, 1920), "HEVC in hardware, the smallest that fills 1600 x 600");
        assert!(moving.frame.is_some() && moving.still.is_none() && moving.logo.is_some());
        assert_eq!(moving.tone, tone_of([30, 30, 200]), "the video's frame gives the tone while it shows");
        let software = r.source.art(&ArtAsk { hevc_in_hardware: false, ..ask(ArtKind::Artist, "ar1", true) }).await.unwrap();
        assert_eq!(software.video.map(|v| (v.codec, v.width)), Some((VideoCodec::H264, 1920)));
        let still = r.source.art(&ask(ArtKind::Artist, "ar1", false)).await.unwrap();
        assert!(still.video.is_none() && still.still.is_some(), "Reduce Motion shows the separate still");
        assert_eq!(still.tone, tone_of([200, 30, 30]));
        let kept = r.source.kept(ArtKind::Artist, "ar1").unwrap();
        assert_eq!((kept.colors.map(|c| c.bg), kept.frame_colors.map(|c| c.bg)), (bg_of([200, 30, 30]), bg_of([30, 30, 200])));
        let inner = &r.source.inner;
        let reopened = AppleArtSource::with_services(inner.apple, inner.deezer, r.db.clone(), inner.client.clone(), inner.artwork.clone(), r.source.motion_cache().dir().to_path_buf(), inner.options).unwrap();
        let known = |motion| reopened.known(ArtKind::Artist, "ar1", motion, false).unwrap().tone;
        assert_eq!((known(true), known(false)), (tone_of([30, 30, 200]), tone_of([200, 30, 30])), "each motion choice's tone on the first frame");
    }

    #[tokio::test]
    async fn motion_alone_is_todays_header_when_motion_may_not_play() {
        let r = motion_rig(false).await;
        assert!(r.source.record(ArtKind::Artist, "ar1").await.is_some());
        served_master(&r);
        assert!(r.source.art(&ask(ArtKind::Artist, "ar1", true)).await.unwrap().video.is_some());
        assert_eq!(r.source.art(&ask(ArtKind::Artist, "ar1", false)).await, None, "no still, so the photo header");
        assert_eq!(r.source.art(&ask(ArtKind::Artist, "ar1", true)).await.unwrap().tone, tone_of([30, 30, 200]), "the frame gives the tone");
    }

    #[tokio::test]
    async fn nothing_is_asked_with_the_switch_off_or_offline() {
        let r = rig(ArtSwitches { artists: false, albums: true }).await;
        assert_eq!(r.source.art(&ask(ArtKind::Artist, "ar1", true)).await, None);
        let r2 = rig(ArtSwitches::default()).await;
        r2.source.inner.client.set_offline(true);
        assert_eq!(r2.source.art(&ask(ArtKind::Artist, "ar1", true)).await, None);
        assert!(r.apple.received_requests().await.unwrap().is_empty());
        assert!(r2.apple.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn apple_unreachable_is_todays_look_and_asked_again_later() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path_regex("^/v1/")).respond_with(ResponseTemplate::new(503)).mount(&r.apple).await;
        assert_eq!(r.source.art(&ask(ArtKind::Artist, "ar1", true)).await, None);
        assert_eq!(r.source.kept(ArtKind::Artist, "ar1"), None, "an error keeps nothing, so the next view asks again");
    }

    #[tokio::test]
    async fn seen_art_shows_offline() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}}}]}))).mount(&r.apple).await;
        serve_artist(&r.apple, "500", true, false).await;
        serve_images(&r.apple).await;
        let online = r.source.art(&ask(ArtKind::Artist, "ar1", false)).await.unwrap();
        r.source.inner.client.set_offline(true);
        let before = r.apple.received_requests().await.unwrap().len();
        let offline = r.source.art(&ArtAsk { width: 900, ..ask(ArtKind::Artist, "ar1", false) }).await.unwrap();
        assert_eq!(offline.still.map(|s| s.path), online.still.map(|s| s.path), "another size falls back to the kept one");
        assert_eq!(r.apple.received_requests().await.unwrap().len(), before);
    }

    #[test]
    fn images_are_asked_at_the_step_that_fills_the_box_and_never_past_the_source() {
        let still = ImageRef { url: "https://i.example/a/{w}x{h}bb.jpg".into(), width: 4320, height: 2160 };
        assert_eq!(fill_width(&still, 1600, 600), 1600);
        assert_eq!(fill_width(&still, 1000, 900), 1800, "a tall box needs the height");
        assert_eq!(step_width(&still, 1600), 1792, "the smallest step that covers it");
        assert_eq!(step_width(&still, 2656), 2816, "not the next of a few fixed sizes");
        assert_eq!(step_width(&still, 5000), 4320);
        assert_eq!(sized_url(&still, 1920, false), "https://i.example/a/1920x960bb.jpg");
        let logo = ImageRef { url: "https://i.example/l/{w}x{h}bb.jpg".into(), width: 600, height: 150 };
        assert_eq!(step_width(&logo, fit_width(&logo, 400)), 512);
        assert_eq!(step_width(&logo, fit_width(&logo, 700)), 600, "capped at the source");
        assert_eq!(sized_url(&logo, 600, true), "https://i.example/l/600x150bb.png", "a transparent PNG");
    }

    #[test]
    fn the_artist_pass_backs_off_while_lookups_fail_and_resets_after_one_works() {
        let timing = PassTiming { gap: Duration::from_secs(10), backoff: Duration::from_secs(60), backoff_max: Duration::from_secs(300), rest: Duration::from_secs(900) };
        let mut pace = Pace { timing, failing: None };
        assert_eq!(pace.looked(), timing.gap);
        let waits: Vec<u64> = (0..5).map(|_| pace.failed().as_secs()).collect();
        assert_eq!(waits, [60, 120, 240, 300, 300], "doubling, capped");
        assert_eq!(pace.looked(), timing.gap);
        assert_eq!(pace.failed().as_secs(), 60, "a new run of failures starts over");
    }

    /// album artists come first, the most played first, then credited-only artists, and fresh records are skipped.
    #[tokio::test]
    async fn the_artist_pass_lists_album_artists_first_and_skips_fresh_records() {
        let r = rig(ArtSwitches::default()).await;
        r.db.write_quiet(|tx| {
            tx.execute_batch("INSERT INTO artist (id, name, sort_name, content_hash, data) VALUES ('ar3', 'Aardvark', 'aardvark', '', '{}');
                              UPDATE album SET play_count = 5 WHERE id = 'al2';")?;
            Ok(())
        })
        .unwrap();
        let now = now_ms();
        assert_eq!(r.source.pass_order(now).unwrap(), ["ar2", "ar1", "ar3"]);
        r.source.store(ArtKind::Artist, "ar2", &ArtRecord::default(), now);
        assert_eq!(r.source.pass_order(now).unwrap(), ["ar1", "ar3"], "a fresh miss is skipped");
        r.source.store(ArtKind::Artist, "ar2", &ArtRecord::default(), now - MISSING_KEEP_MS - 1);
        assert_eq!(r.source.pass_order(now).unwrap(), ["ar2", "ar1", "ar3"], "an old miss is looked up again");
    }

    /// the pass keeps records only, never images, asks nothing while held back, and goes on after a failed artist.
    #[tokio::test]
    async fn the_artist_pass_keeps_records_without_images_and_waits_while_held_back() {
        let timing = PassTiming { gap: Duration::from_millis(5), backoff: Duration::from_millis(20), backoff_max: Duration::from_millis(40), rest: Duration::from_secs(3600) };
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).and(query_param("filter[isrc]", "QZTEST000001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}}}]})))
            .mount(&r.apple).await;
        serve_artist(&r.apple, "500", true, false).await;
        serve_images(&r.apple).await;
        // the other artist has no tags, and Apple's search fails.
        crate::deezer::set_setting(&r.db, Some(false)).unwrap();
        Mock::given(method("GET")).and(path("/v1/catalog/us/search")).respond_with(ResponseTemplate::new(503)).mount(&r.apple).await;
        r.db.write_quiet(|tx| {
            tx.execute("UPDATE album SET play_count = 5 WHERE id = 'al2'", [])?;
            Ok(())
        })
        .unwrap();

        let held = Arc::new(AtomicBool::new(true));
        let gate = held.clone();
        let pass = r.source.artist_pass(timing, move || !gate.load(Ordering::Relaxed)).expect("the first start");
        assert!(r.source.artist_pass(timing, || true).is_none(), "one pass per source");
        let pass = tokio::spawn(pass);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(r.apple.received_requests().await.unwrap().is_empty(), "nothing asked while held back");

        held.store(false, Ordering::Relaxed);
        r.source.set_quiet(true);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(r.apple.received_requests().await.unwrap().is_empty(), "nothing asked while quiet");

        r.source.set_quiet(false);
        let deadline = Instant::now() + Duration::from_secs(5);
        while r.source.kept(ArtKind::Artist, "ar1").is_none() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        pass.abort();
        assert_eq!(r.source.kept(ArtKind::Artist, "ar1").and_then(|k| k.apple_id), Some("500".into()), "found after the failed artist");
        assert!(r.source.kept(ArtKind::Artist, "ar2").is_none(), "a failed lookup keeps nothing");
        let requests = r.apple.received_requests().await.unwrap();
        assert!(!requests.iter().any(|q| q.url.path().starts_with("/img/")), "no images");
        let searched = requests.iter().position(|q| q.url.path().ends_with("/search")).expect("the most played artist first");
        let found = requests.iter().position(|q| q.url.path() == "/v1/catalog/us/artists/500").unwrap();
        assert!(searched < found);
    }

    /// the playing album and the next one are known with no image asked for, and an album skipped past while another is
    /// looked up is never asked about.
    #[tokio::test]
    async fn the_playing_albums_are_known_without_images_and_skipped_ones_are_not_asked_about() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).and(query_param("filter[isrc]", "QZTEST000001"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(150)).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"albums": {"data": [{"id": "600"}]}}}]})))
            .mount(&r.apple).await;
        let video = json!({"video": "https://video.example/hls/square.m3u8", "previewFrame": image_json(&r.apple, "frame", 1080, 1080)});
        Mock::given(method("GET")).and(path("/v1/catalog/us/albums/600"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "600", "attributes": {"name": "First Light", "editorialVideo": {"motionDetailSquare": video}}}]})))
            .mount(&r.apple).await;
        crate::deezer::set_setting(&r.db, Some(false)).unwrap();
        // kept, so no playlist is asked of the made-up address.
        let kept = r.source.motion_cache().dir().join(format!("{:x}", md5::compute("https://video.example/hls/square.m3u8"))).with_extension("m3u8");
        std::fs::write(kept, MASTER).unwrap();

        let call = |playing: &'static str, next: Option<&'static str>| { let source = r.source.clone(); tokio::spawn(async move { source.ready_albums(Some(playing), next).await }) };
        let first = call("al1", None);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (skipped, last) = (call("al2", None), call("al1", None));
        for done in [first, skipped, last] {
            done.await.unwrap();
        }
        assert!(r.source.known(ArtKind::Album, "al1", true, false).unwrap().shows);
        assert!(r.source.kept(ArtKind::Album, "al2").is_none(), "skipped past");
        assert!(!r.apple.received_requests().await.unwrap().iter().any(|q| q.url.path().starts_with("/img/")), "no images");

        call("al1", Some("al2")).await.unwrap();
        assert!(r.source.kept(ArtKind::Album, "al2").is_some(), "the next one is looked up too");
        r.source.inner.client.set_offline(true);
        let before = r.apple.received_requests().await.unwrap().len();
        call("al2", Some("al1")).await.unwrap();
        assert_eq!(r.apple.received_requests().await.unwrap().len(), before, "offline asks nothing");
    }

    /// a page opened while a prefetch of the same artist is under way gets its answer at once, not after the
    /// prefetch has waited out its time behind it.
    #[tokio::test]
    async fn a_lookup_someone_waits_for_takes_over_the_prefetch_of_the_same_artist() {
        let r = rig(ArtSwitches::default()).await;
        Mock::given(method("GET")).and(path("/v1/catalog/us/songs")).and(query_param("filter[isrc]", "QZTEST000001"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(200)).set_body_json(json!({"data": [{"id": "9", "attributes": {"artistName": "Seed Band", "albumName": "First Light"}, "relationships": {"artists": {"data": [{"id": "500"}]}}}]})))
            .mount(&r.apple).await;
        serve_artist(&r.apple, "500", true, false).await;
        let prefetch = { let source = r.source.clone(); tokio::spawn(async move { source.prefetch_record(ArtKind::Artist, "ar1").await }) };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = Instant::now();
        let record = r.source.record(ArtKind::Artist, "ar1").await;
        assert_eq!(record.and_then(|k| k.apple_id), Some("500".into()));
        assert!(started.elapsed() < Duration::from_secs(2), "took {:?}", started.elapsed());
        prefetch.await.unwrap();
    }
}
