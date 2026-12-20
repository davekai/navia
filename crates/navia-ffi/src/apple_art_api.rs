//! `navia_core::apple_music` for the Mac app: Apple Music's banners, logos and motion art for library artists and
//! albums.

use navia_core::apple_music::art::{AppleArt, ArtAsk, ArtImage, ArtKind, KnownArt, MotionVideo, PASS_TIMING, Portrait};
use navia_core::apple_music::fit::TallFit;
use navia_core::apple_music::hls::VideoCodec;
use navia_core::apple_music::{AppleMusic, ArtSwitches};

use crate::NaviaError;
use crate::core_api::NaviaCore;

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleArtKind {
    Artist,
    Album,
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionCodec {
    Hevc,
    H264,
}

/// sizes are points times the display scale.
#[derive(uniffi::Record, Clone, Debug)]
pub struct AppleArtAsk {
    pub kind: AppleArtKind,
    pub id: String,
    /// the box the banner or cover fills.
    pub width_px: u32,
    pub height_px: u32,
    /// the logo's longest side, 0 for none.
    pub logo_px: u32,
    /// false under Reduce Motion and Low Power.
    pub motion: bool,
    pub hevc_in_hardware: bool,
    /// the album's 3:4 motion cover where Apple has one (the side player), else the square one.
    pub tall: bool,
    /// the video is wanted now: its first frame only comes when it's on disk, and no tone is read.
    #[uniffi(default = false)]
    pub video_alone: bool,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct AppleArtImage {
    pub path: String,
    pub width: u32,
    pub height: u32,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct AppleMotionVideo {
    /// the variant's media playlist, to stream.
    pub playlist_url: String,
    pub codec: MotionCodec,
    pub width: u32,
    pub height: u32,
    pub bitrate: u64,
    /// the kept file, which plays offline.
    pub file: Option<String>,
}

/// motion when it may play and there is some, else the still (artists). `None` from `apple_art` shows none.
#[derive(uniffi::Record, Clone, Debug)]
pub struct AppleArtRow {
    pub still: Option<AppleArtImage>,
    pub logo: Option<AppleArtImage>,
    /// under the video until its first frame shows.
    pub frame: Option<AppleArtImage>,
    pub video: Option<AppleMotionVideo>,
    /// the banner tone, as RGB.
    pub tone_rgb: Option<Vec<u8>>,
}

/// where an album's square cover sits in its tall one, both drawn equally wide and centered on each other: the tall one
/// matches once it's drawn at `scale` and moved by `x` and `y`, in shares of the width.
#[derive(uniffi::Record, Clone, Copy, Debug)]
pub struct AppleTallFit {
    pub scale: f64,
    pub x: f64,
    pub y: f64,
}

/// what's known at once, from memory, so a page lays out its first frame without waiting.
#[derive(uniffi::Record, Clone, Debug)]
pub struct AppleArtKnown {
    /// a banner or motion cover will show for this motion choice.
    pub shows: bool,
    /// the album has a 3:4 motion cover.
    pub tall: bool,
    /// `None` until it's known, and for two different pictures.
    pub fit: Option<AppleTallFit>,
    pub tone_rgb: Option<Vec<u8>>,
    /// the logo's size at its source, 0 without one.
    pub logo_width: u32,
    pub logo_height: u32,
    /// the last answer, at any size, whose files are kept.
    pub art: Option<AppleArtRow>,
}

/// the artist's own picture, as Apple's About sheet shows it.
#[derive(uniffi::Record, Clone, Debug)]
pub struct ApplePortrait {
    /// `None` from `apple_portrait_known`, which reads memory only.
    pub image: Option<AppleArtImage>,
    /// its colors' background, as RGB, once read.
    pub tone_rgb: Option<Vec<u8>>,
}

fn portrait(portrait: Portrait) -> ApplePortrait {
    ApplePortrait { image: portrait.image.map(image), tone_rgb: portrait.tone.map(|t| t.to_vec()) }
}

fn known(known: KnownArt) -> AppleArtKnown {
    let (logo_width, logo_height) = known.logo.unwrap_or_default();
    AppleArtKnown { shows: known.shows, tall: known.tall, fit: known.fit.map(fit), tone_rgb: known.tone.map(|t| t.to_vec()), logo_width, logo_height, art: known.art.map(row) }
}

fn fit(fit: TallFit) -> AppleTallFit {
    let share = |thousandths: i32| f64::from(thousandths) / 1000.0;
    AppleTallFit { scale: share(fit.scale), x: share(fit.x), y: share(fit.y) }
}

fn kind(kind: AppleArtKind) -> ArtKind {
    match kind {
        AppleArtKind::Artist => ArtKind::Artist,
        AppleArtKind::Album => ArtKind::Album,
    }
}

fn ask(ask: AppleArtAsk) -> ArtAsk {
    ArtAsk { kind: kind(ask.kind), id: ask.id, width: ask.width_px, height: ask.height_px, logo_px: ask.logo_px, motion: ask.motion, hevc_in_hardware: ask.hevc_in_hardware, tall: ask.tall, video_alone: ask.video_alone }
}

fn image(image: ArtImage) -> AppleArtImage {
    AppleArtImage { path: image.path.display().to_string(), width: image.width, height: image.height }
}

fn video(video: MotionVideo) -> AppleMotionVideo {
    AppleMotionVideo {
        playlist_url: video.playlist,
        codec: match video.codec {
            VideoCodec::Hevc => MotionCodec::Hevc,
            VideoCodec::H264 => MotionCodec::H264,
        },
        width: video.width,
        height: video.height,
        bitrate: video.bitrate,
        file: video.file.map(|f| f.display().to_string()),
    }
}

fn row(art: AppleArt) -> AppleArtRow {
    AppleArtRow { still: art.still.map(image), logo: art.logo.map(image), frame: art.frame.map(image), video: art.video.map(video), tone_rgb: art.tone.map(|t| t.to_vec()) }
}

/// the Appearance switches for artist art and album art. call at launch and on every change. a kind that is off is
/// never asked about.
#[uniffi::export]
pub fn set_apple_art_switches(artists: bool, albums: bool) {
    AppleMusic::shared().set_switches(ArtSwitches { artists, albums });
}

#[uniffi::export(async_runtime = "tokio")]
impl NaviaCore {
    /// the art to show at a size, or `None` (the setting off, no match, offline with nothing kept).
    pub async fn apple_art(&self, ask: AppleArtAsk) -> Option<AppleArtRow> {
        let (source, ask) = (self.apple_art.clone(), self::ask(ask));
        self.on_runtime(async move { source.art(&ask).await }).await.ok().flatten().map(row)
    }

    /// from memory only, cheap enough for a page's first frame. `None` when nothing is known yet.
    pub fn apple_art_known(&self, kind: AppleArtKind, id: String, motion: bool, tall: bool) -> Option<AppleArtKnown> {
        self.apple_art.known(self::kind(kind), &id, motion, tall).map(self::known)
    }

    /// looks an artist or album up if nothing is known of it, without images, then what's known. for a page waiting
    /// a moment to lay out with its banner.
    pub async fn apple_art_look_up(&self, kind: AppleArtKind, id: String, motion: bool, tall: bool) -> Option<AppleArtKnown> {
        let (source, kind) = (self.apple_art.clone(), self::kind(kind));
        self.on_runtime(async move {
            source.record(kind, &id).await;
            source.known(kind, &id, motion, tall)
        })
        .await
        .ok()
        .flatten()
        .map(self::known)
    }

    /// keeps an artist's or album's record ready, without images, behind lookups someone is waiting for. for search
    /// results once typing stops.
    pub fn apple_art_record_prefetch(&self, kind: AppleArtKind, id: String) {
        let (source, kind) = (self.apple_art.clone(), self::kind(kind));
        self.spawn(async move { source.prefetch_record(kind, &id).await });
    }

    /// starts the slow pass over the library's artists (`AppleArtSource::artist_pass`), once the library is synced.
    /// it waits on a metered connection and while `set_apple_art_quiet` says so.
    pub fn start_apple_art_pass(&self) {
        let metered = self.downloads.quality_control();
        if let Some(pass) = self.apple_art.artist_pass(PASS_TIMING, move || !metered.is_metered()) {
            self.spawn(pass);
        }
    }

    /// Low Power Mode or heavy thermal pressure.
    pub fn set_apple_art_quiet(&self, quiet: bool) {
        self.apple_art.set_quiet(quiet);
    }

    /// whether Apple has the artist's own picture, from memory only, with its tone once read. `None` keeps the
    /// server's photo.
    pub fn apple_portrait_known(&self, id: String) -> Option<ApplePortrait> {
        self.apple_art.portrait_known(&id).map(portrait)
    }

    /// the artist's own picture fetched to fill a square `side_px` a side, with its tone.
    pub async fn apple_portrait(&self, id: String, side_px: u32) -> Option<ApplePortrait> {
        let source = self.apple_art.clone();
        self.on_runtime(async move { source.portrait(&id, side_px).await }).await.ok().flatten().map(portrait)
    }

    /// the artist's logo on its own, for a page without a banner. `apple_art_known` has its size.
    pub async fn apple_logo(&self, id: String, side_px: u32) -> Option<AppleArtImage> {
        let source = self.apple_art.clone();
        self.on_runtime(async move { source.logo(&id, side_px).await }).await.ok().flatten().map(image)
    }

    /// looks the art up and keeps its stills on disk in the background, behind lookups someone is waiting for. for
    /// artists about to be opened: hovered, playing, on Home.
    pub fn apple_art_prefetch(&self, ask: AppleArtAsk) {
        let (source, ask) = (self.apple_art.clone(), self::ask(ask));
        self.spawn(async move { source.prefetch(ask).await });
    }

    /// keeps the records and playlists of the playing song's album and the next one's ready, with no image or video. call
    /// on every change of either: a newer call replaces the ones still waiting.
    pub fn apple_art_ready_albums(&self, playing: Option<String>, next: Option<String>) {
        let source = self.apple_art.clone();
        self.spawn(async move { source.ready_albums(playing.as_deref(), next.as_deref()).await });
    }

    /// the motion video kept as one file, downloaded first if needed. call when it starts playing, so only the variant
    /// played is kept.
    pub async fn apple_motion_file(&self, video: AppleMotionVideo) -> Result<String, NaviaError> {
        let source = self.apple_art.clone();
        let video = MotionVideo {
            playlist: video.playlist_url,
            codec: match video.codec {
                MotionCodec::Hevc => VideoCodec::Hevc,
                MotionCodec::H264 => VideoCodec::H264,
            },
            width: video.width,
            height: video.height,
            bitrate: video.bitrate,
            file: video.file.map(Into::into),
        };
        let file = self.on_runtime(async move { source.motion_file(&video).await }).await??;
        Ok(file.display().to_string())
    }

    /// a variant's kept file, if there is one.
    pub fn apple_motion_kept(&self, playlist_url: String) -> Option<String> {
        self.apple_art.motion_cache().kept(&playlist_url).map(|file| file.display().to_string())
    }

    /// deletes the kept motion videos. call off the main thread.
    pub fn clear_motion_cache(&self) {
        self.apple_art.motion_cache().clear();
    }
}
