//! motion art video (artist banners, album covers, the side player), as the Mac plays it. one player per place, keyed
//! `artist:<id>`, `album:<id>` or `dock:<album id>`, each its own view so a new picture redraws only its slot. a
//! player plays while the shell draws it and the window is active and shown, and holds its picture otherwise. the
//! hidden release lets every decoder go and keeps each picture and time, and showing the window opens them again
//! there. built with the `video` feature, which needs FFmpeg's libraries.

#[cfg(feature = "video")]
use gpui::prelude::*;
use gpui::{AnyElement, Context, Pixels};
use navia_core::apple_music::art::{ArtAsk, ArtKind, MotionVideo};
use navia_core::apple_music::fit::TallFit;

use crate::shell::Shell;
use crate::theme::size::{APPLE_ART_SIZE_STEP, COVER_TALL_RATIO};

/// an album's motion cover: whether there's one that may play, a 3:4 one, and where the square one sits in that when they
/// show the same picture.
#[derive(Clone, Copy, Debug, Default)]
pub struct AlbumMotion {
    pub shows: bool,
    pub tall: bool,
    pub fit: Option<TallFit>,
}

/// how a player's picture fills its box.
#[derive(Clone, Copy, Debug, Default)]
pub struct MotionLook {
    /// fades from opaque at this share of the box's height to clear at its foot, as a mask would.
    pub fade_from: Option<f32>,
    /// this share of the box's height, at its foot, is the picture's last row stretched down, as the baked banner's is.
    pub foot: f32,
    /// fades in over `crate::theme::motion::MOTION_REVEAL` on its first picture.
    pub reveal: bool,
    /// goes with the song: it plays while the song does and holds its picture while that's paused.
    pub with_song: bool,
    /// the picture goes on this far past the box's left edge, flipped about it.
    pub mirror: Pixels,
}

#[cfg(feature = "video")]
mod imp {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::io::Read;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    use gpui::prelude::*;
    use gpui::{Animation, AnimationExt, AnyWindowHandle, Bounds, ContentMask, Context, Entity, Pixels, Task, VideoFrame, VideoPicture, VideoSource, WeakEntity, Window, canvas, div, point, px, size};
    use navia_core::apple_music::art::MotionVideo;
    use navia_core::apple_music::motion::{Growing, MotionFile};
    use navia_video::{Arriving, Clip, Frame, HwPath, Player};

    use super::MotionLook;
    use crate::theme::motion;
    use crate::theme::size::COVER_JOIN_LEAD;

    /// players no view draws, kept with their picture and time for a return, their decoders closed. past this the
    /// oldest are forgotten.
    const KEPT_UNSEEN: usize = 8;
    /// what the pictures of players no view draws may hold together: the last few pages gone back to show theirs at once.
    /// older ones come back over their still, at the time they were at.
    const KEPT_PICTURES: usize = 12 * 1024 * 1024;
    /// how long a player paused with the window inactive keeps its decoder, so a quick switch away and back doesn't
    /// reopen it. a decoder holds tens to hundreds of MB of GPU memory.
    const IDLE_RELEASE: Duration = Duration::from_secs(5);
    /// shell frames that leave a player out before it counts as unseen.
    const UNSEEN_AFTER: u64 = 2;
    /// how often a player whose next picture isn't decoded yet looks again.
    const STARVED_POLL: Duration = Duration::from_millis(4);
    /// every player shows its pictures on this shared grid, so pictures of different players fall in the same frame and
    /// one present shows them all, even when one runs at 23.976 and another at 24 a second.
    const PRESENT_GRID: Duration = Duration::from_nanos(1_000_000_000 / 24);
    /// a picture due this close after a grid point shows on it.
    const GRID_SNAP: Duration = Duration::from_millis(3);
    /// pictures of other players shown within this of the first on a grid point share its present.
    const PRESENT_MERGE: Duration = Duration::from_millis(2);

    /// waits `wait`. on Windows a pool thread sleeps it out: Rust's sleep there uses a high resolution timer, where GPUI's
    /// timers fired 8 ms or more late in most ticks even with fine timers asked for, which showed pictures late.
    async fn wait_until(cx: &gpui::AsyncApp, wait: Duration) {
        #[cfg(windows)]
        cx.background_executor().spawn(async move { std::thread::sleep(wait) }).await;
        #[cfg(not(windows))]
        cx.background_executor().timer(wait).await;
    }

    /// fine timers while it lives: Windows wakes timers every 15.6 ms otherwise, which would show pictures late and
    /// unevenly (Windows only, elsewhere timers are already fine).
    struct FineTimers;

    impl FineTimers {
        fn new() -> Self {
            #[cfg(windows)]
            unsafe {
                windows_sys::Win32::Media::timeBeginPeriod(1);
            }
            FineTimers
        }
    }

    impl Drop for FineTimers {
        fn drop(&mut self) {
            #[cfg(windows)]
            unsafe {
                windows_sys::Win32::Media::timeEndPeriod(1);
            }
        }
    }

    /// the grid every player shows on, and whether a present is already asked for this grid point.
    #[derive(Default)]
    pub struct SharedClock {
        origin: Cell<Option<Instant>>,
        present_asked: Cell<bool>,
    }
    /// FFmpeg threads for software decoding, which only H.264 ever uses.
    const SOFTWARE_THREADS: u32 = 2;

    struct Picture(Frame);

    impl VideoPicture for Picture {
        fn size(&self) -> (u32, u32) {
            (self.0.width, self.0.height)
        }
        fn luma(&self) -> (&[u8], u32) {
            self.0.luma()
        }
        fn chroma(&self) -> (&[u8], u32) {
            self.0.chroma()
        }
        fn wide(&self) -> bool {
            self.0.wide
        }
        fn sample_scale(&self) -> f32 {
            self.0.sample_scale
        }
        fn bt709(&self) -> bool {
            self.0.bt709
        }
        fn full_range(&self) -> bool {
            self.0.full_range
        }
        #[cfg(windows)]
        fn d3d11_texture(&self) -> Option<(*mut std::ffi::c_void, u32)> {
            self.0.d3d11()
        }
    }

    /// another size of the video, opened beside the one playing until it can take over on the same picture.
    struct Coming {
        playlist: String,
        clip: Clip,
        player: Player,
    }

    /// the same loop in another shape, and the moment of it to start at.
    struct Beside {
        view: WeakEntity<MotionView>,
        at: f64,
    }

    /// a video being kept, played meanwhile.
    struct Download(Arc<Growing>);

    impl Arriving for Download {
        fn whole(&self) -> Option<PathBuf> {
            self.0.whole()
        }
        fn reader(&self, stop: Arc<AtomicBool>) -> std::io::Result<Box<dyn Read + Send>> {
            Ok(Box::new(self.0.reader(stop)?))
        }
    }

    pub fn clip(file: MotionFile) -> Clip {
        match file {
            MotionFile::Kept(file) => Clip::File(file),
            MotionFile::Growing(growing) => Clip::Arriving(Arc::new(Download(growing))),
        }
    }

    fn start(clip: &Clip, at: f64) -> Option<Player> {
        let mut paths: Vec<HwPath> = HwPath::hardware().to_vec();
        paths.push(HwPath::Software);
        Player::new(clip.clone(), at, paths, SOFTWARE_THREADS, || {}).inspect_err(|e| eprintln!("navia: motion video not started: {e}")).ok()
    }

    /// how far `time` is ahead of `next` the shorter way round a loop of `len`, negative when behind. each player counts its
    /// own passes.
    fn ahead(time: f64, next: f64, len: f64) -> f64 {
        (time - next + len / 2.0).rem_euclid(len) - len / 2.0
    }

    /// lets a player go without waiting here for its decode thread.
    fn let_go(player: Option<Player>) {
        if let Some(player) = player {
            std::thread::spawn(move || drop(player));
        }
    }

    /// one place's player and its last picture.
    pub struct MotionView {
        /// the newest picture, which the renderer reads as it draws: a new one needs a present, not a render.
        source: Arc<VideoSource>,
        shown: Option<Arc<Picture>>,
        size: Option<(u32, u32)>,
        window: Option<AnyWindowHandle>,
        playlist: String,
        clip: Clip,
        player: Option<Player>,
        coming: Option<Coming>,
        /// the same loop in another shape, until this one shows the same moment.
        beside: Option<WeakEntity<MotionView>>,
        /// when the first picture since this view was made was painted.
        pub first_painted: Rc<Cell<Option<Instant>>>,
        /// pictures shown, drawn, replaced undrawn in a later tick, and passed over within one tick (late).
        counts: Rc<Cell<[u64; 4]>>,
        /// the serial last seen drawn, to count draws.
        drawn_seen: u64,
        /// times its decoder was let go, for the report.
        releases: u32,
        /// the picture's clock: when it was at clip time `.1`.
        clock: Option<(Instant, f64)>,
        /// the clip time of the last picture taken, and the time between pictures once two were.
        last_time: Option<f64>,
        period: Option<Duration>,
        /// the window is active and shown and motion may play.
        live: Rc<Cell<bool>>,
        /// the song is playing, for a player that goes with it.
        song: Rc<Cell<bool>>,
        /// the shared grid's origin.
        grid: Rc<SharedClock>,
        playing: bool,
        /// held while playing.
        fine_timers: Option<FineTimers>,
        look: MotionLook,
        timer: Option<Task<()>>,
        /// lets the decoder go once paused long enough.
        idle_release: Option<Task<()>>,
    }

    impl MotionView {
        fn new(video: &MotionVideo, clip: Clip, live: Rc<Cell<bool>>, song: Rc<Cell<bool>>, grid: Rc<SharedClock>, look: MotionLook, beside: Option<Beside>) -> Self {
            let at = beside.as_ref().map(|b| b.at);
            let mut view = MotionView {
                source: VideoSource::new(),
                shown: None,
                size: None,
                window: None,
                playlist: video.playlist.clone(),
                clip,
                player: None,
                coming: None,
                beside: beside.map(|b| b.view),
                first_painted: Rc::new(Cell::new(None)),
                counts: Rc::new(Cell::new([0; 4])),
                drawn_seen: 0,
                releases: 0,
                clock: None,
                last_time: at,
                period: None,
                live,
                song,
                grid,
                playing: false,
                fine_timers: None,
                look,
                timer: None,
                idle_release: None,
            };
            view.open();
            view
        }

        fn open(&mut self) {
            if self.player.is_some() {
                return;
            }
            self.player = start(&self.clip, self.last_time.unwrap_or(0.0));
        }

        /// shows `video` with `look`. another size of the video on screen opens beside it, and the one on screen goes on
        /// until the new one has reached the same picture.
        fn show(&mut self, video: &MotionVideo, clip: Clip, look: MotionLook, cx: &mut Context<Self>) {
            self.look = look;
            if self.playlist == video.playlist {
                let_go(self.coming.take().map(|c| c.player));
                return;
            }
            if self.coming.as_ref().is_some_and(|c| c.playlist == video.playlist) {
                return;
            }
            let_go(self.coming.take().map(|c| c.player));
            if self.shown.is_none() {
                self.playlist = video.playlist.clone();
                self.clip = clip;
                let_go(self.player.take());
                self.open();
                return;
            }
            // asked again as it's next drawn. one still arriving can't be joined partway.
            if !self.live.get() || clip.whole().is_none() {
                return;
            }
            let ahead = if self.playing { f64::from(motion::MOTION_SWAP_LEAD) } else { 0.0 };
            let Some(player) = start(&clip, self.last_time.unwrap_or(0.0) + ahead) else { return };
            self.coming = Some(Coming { playlist: video.playlist.clone(), clip, player });
            if !self.playing {
                self.timer = Some(cx.spawn(async move |this, cx| {
                    while this.update(cx, |v, cx| !v.take_held(cx)).unwrap_or(false) {
                        wait_until(cx, STARVED_POLL).await;
                    }
                }));
            }
        }

        /// starts over with `video` on `beside`'s moment.
        fn start_beside(&mut self, video: &MotionVideo, clip: Clip, look: MotionLook, beside: Beside) {
            let_go(self.coming.take().map(|c| c.player));
            let_go(self.player.take());
            self.pause();
            self.drop_picture();
            self.playlist = video.playlist.clone();
            self.clip = clip;
            self.look = look;
            self.last_time = Some(beside.at);
            self.beside = Some(beside.view);
            self.open();
        }

        /// where in its loop it is `later` seconds from now, or where it holds, and the loop's length. a clip still arriving
        /// has none before its first pass ends.
        fn moment(&self, later: f64) -> Option<(f64, Option<f64>)> {
            let len = self.player.as_ref()?.loop_len();
            let at = match self.clock.filter(|_| self.playing) {
                Some((start, at)) => at + Instant::now().saturating_duration_since(start).as_secs_f64() + later,
                None => self.last_time?,
            };
            Some((len.map_or(at, |len| at.rem_euclid(len)), len))
        }

        /// sets the clock by the loop beside it, passing over pictures that one has already shown. false while there's no
        /// picture to set it by.
        fn join(&mut self, cx: &gpui::App) -> bool {
            let Some((at, other_len)) = self.beside.as_ref().and_then(WeakEntity::upgrade).and_then(|other| other.read(cx).moment(0.0)) else {
                self.beside = None;
                return true;
            };
            let Some(player) = &self.player else { return true };
            while let Some(time) = player.next_time() {
                let ahead = player.loop_len().or(other_len).map_or(time - at, |len| ahead(time, at, len));
                if ahead >= 0.0 {
                    self.clock = Some((Instant::now() + Duration::from_secs_f64(ahead), time));
                    self.beside = None;
                    return true;
                }
                player.pop();
            }
            player.failed().is_some()
        }

        /// `shift` is the new size's time for a picture less the old one's.
        fn take_over(&mut self, shift: f64) {
            let Some(coming) = self.coming.take() else { return };
            self.playlist = coming.playlist;
            self.clip = coming.clip;
            let_go(self.player.replace(coming.player));
            self.clock = self.clock.map(|(start, at)| (start, at + shift));
            self.last_time = self.last_time.map(|time| time + shift);
        }

        /// takes the new size over once its next picture is the one due next. pictures it's behind by are passed over.
        fn take_coming(&mut self) {
            let Some(player) = &self.player else { return };
            let (Some(next), Some(len)) = (player.next_time(), player.loop_len()) else { return };
            let half = self.period.map_or(0.02, |p| p.as_secs_f64() / 2.0);
            while let Some(coming) = &self.coming
                && let Some(time) = coming.player.next_time()
            {
                let ahead = ahead(time, next, len);
                if ahead.abs() <= half {
                    self.take_over(time - next);
                    return;
                }
                if ahead > 0.0 {
                    return;
                }
                coming.player.pop();
            }
        }

        /// the new size's picture in place of the one held while paused. true once there's nothing left to wait for.
        fn take_held(&mut self, cx: &mut Context<Self>) -> bool {
            let Some(coming) = self.coming.as_ref().filter(|c| !self.playing && c.player.failed().is_none()) else { return true };
            let Some(frame) = coming.player.pop() else { return false };
            self.take_over(0.0);
            self.last_time = Some(frame.time);
            self.put(frame, cx);
            self.idle(cx);
            true
        }

        /// puts a picture up. true when it's the first or of another size, which places the surface and takes a render.
        fn put(&mut self, frame: Frame, cx: &mut Context<Self>) -> bool {
            let size = (frame.width, frame.height);
            let picture = Arc::new(Picture(frame));
            self.shown = Some(picture.clone());
            self.source.show(picture);
            let placed = self.size.replace(size) != Some(size);
            if placed {
                cx.notify();
            }
            placed
        }

        /// lets the decoder go, keeping the picture and where it was. a picture still in the decoder's textures or
        /// memory is copied out, so they and the device can go too.
        pub fn release(&mut self) {
            let_go(self.coming.take().map(|c| c.player));
            if let Some(player) = &self.player {
                player.release();
                self.releases += 1;
            }
            self.keep_picture_in_memory();
            self.pause();
        }

        fn keep_picture_in_memory(&mut self) {
            let Some(picture) = self.shown.as_ref().filter(|p| p.0.keeps_device()) else { return };
            match picture.0.download() {
                Ok(copy) => {
                    let copy = Arc::new(Picture(copy));
                    self.shown = Some(copy.clone());
                    self.source.show(copy);
                }
                Err(e) => eprintln!("navia: motion picture not kept: {e}"),
            }
        }

        fn picture_bytes(&self) -> usize {
            self.shown.as_ref().map_or(0, |p| p.0.luma().0.len() + p.0.chroma().0.len())
        }

        /// lets the held picture go too. the time it was at stays.
        fn drop_picture(&mut self) {
            self.shown = None;
            self.size = None;
            self.source = VideoSource::new();
            self.drawn_seen = 0;
            self.first_painted.set(None);
        }

        /// stops the decode thread and waits for it.
        pub fn stop(&mut self) {
            self.coming = None;
            self.player = None;
            self.pause();
        }

        fn loaded(&self) -> bool {
            self.player.as_ref().is_some_and(|p| p.is_open())
        }

        /// pauses, and lets the decoder go once it has stayed paused for `IDLE_RELEASE`.
        fn idle(&mut self, cx: &mut Context<Self>) {
            self.pause();
            if !self.loaded() || self.idle_release.is_some() {
                return;
            }
            self.idle_release = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(IDLE_RELEASE).await;
                let _ = this.update(cx, |v, _| {
                    v.idle_release = None;
                    if !v.playing {
                        v.release();
                    }
                });
            }));
        }

        pub fn pause(&mut self) {
            self.playing = false;
            self.fine_timers = None;
            self.clock = None;
            self.timer = None;
        }

        /// a player that goes with a paused song still takes its first picture, to hold.
        fn may_play(&self) -> bool {
            self.live.get() && (!self.look.with_song || self.song.get() || self.shown.is_none())
        }

        /// starts the clock again if it may play: called as it's drawn and when the window comes back.
        pub fn follow(&mut self, cx: &mut Context<Self>) {
            if !self.may_play() {
                self.pause();
                return;
            }
            if self.playing {
                return;
            }
            if let Some(player) = &self.player {
                player.reopen();
            } else {
                self.open();
            }
            self.playing = true;
            self.idle_release = None;
            self.fine_timers.get_or_insert_with(FineTimers::new);
            self.tick(cx);
        }

        /// the first point of the shared grid at or after `now`.
        fn on_grid(&self, now: Instant) -> Instant {
            let origin = *self.grid.origin.get().get_or_insert(now);
            self.grid.origin.set(Some(origin));
            let since = now.saturating_duration_since(origin).as_nanos();
            let step = PRESENT_GRID.as_nanos();
            origin + Duration::from_nanos((since.div_ceil(step) * step) as u64)
        }

        /// when a picture due at `due` shows: on the grid point just before it when that's within `GRID_SNAP`, else
        /// on the next one, unless the clip has more pictures a second than the grid (30 a second), whose pictures then
        /// show when due, so none is skipped.
        fn snapped(&self, due: Instant) -> Instant {
            let origin = *self.grid.origin.get().get_or_insert(due);
            self.grid.origin.set(Some(origin));
            let since = due.saturating_duration_since(origin).as_nanos();
            let step = PRESENT_GRID.as_nanos();
            if since % step <= GRID_SNAP.as_nanos() {
                return origin + Duration::from_nanos((since / step * step) as u64);
            }
            if self.period.is_none_or(|period| period + GRID_SNAP < PRESENT_GRID) {
                return due;
            }
            origin + Duration::from_nanos((since.div_ceil(step) * step) as u64)
        }

        fn tick(&mut self, cx: &mut Context<Self>) {
            self.timer = None;
            if !self.may_play() {
                self.idle(cx);
                return;
            }
            self.take_coming();
            if self.beside.is_some() && !self.join(cx) {
                self.timer = Some(cx.spawn(async move |this, cx| {
                    wait_until(cx, STARVED_POLL).await;
                    let _ = this.update(cx, |this, cx| this.tick(cx));
                }));
                return;
            }
            let Some(player) = &self.player else { return };
            let now = Instant::now();
            let mut counts = self.counts.get();
            let drawn = self.source.drawn();
            if drawn != self.drawn_seen {
                self.drawn_seen = drawn;
                counts[1] += 1;
            }
            let mut fresh = None;
            let mut next_due = None;
            while let Some(time) = player.next_time() {
                let start = self.on_grid(now);
                let (start, at) = *self.clock.get_or_insert((start, time));
                // a picture from before the clock (a loop or a reopen) starts it again, and so does one left far behind
                // (the window was busy): it shows from now rather than skipping the pictures missed.
                let due = if time < at { None } else { Some(self.snapped(start + Duration::from_secs_f64(time - at))) };
                let behind = due.is_some_and(|due| now.saturating_duration_since(due) > self.period.unwrap_or(PRESENT_GRID) * 3);
                match due {
                    Some(due) if due > now && !behind => {
                        next_due = Some(due);
                        break;
                    }
                    Some(_) if !behind => {}
                    _ => {
                        let start = self.on_grid(now);
                        self.clock = Some((start, time));
                        if start > now {
                            next_due = Some(start);
                            break;
                        }
                    }
                }
                let Some(frame) = player.pop() else { break };
                if let Some(last) = self.last_time.replace(frame.time)
                    && frame.time > last
                    && frame.time - last < 0.2
                {
                    self.period = Some(Duration::from_secs_f64(frame.time - last));
                }
                if fresh.is_some() {
                    counts[3] += 1;
                } else if self.source.current().is_some_and(|(serial, _)| serial != self.drawn_seen) {
                    counts[2] += 1;
                }
                counts[0] += 1;
                fresh = Some(frame);
            }
            self.counts.set(counts);
            if player.failed().is_some() {
                self.pause();
                return;
            }
            if let Some(frame) = fresh
                && !self.put(frame, cx)
                && let Some(window) = self.window
                && !self.grid.present_asked.replace(true)
            {
                let grid = self.grid.clone();
                cx.spawn(async move |_, cx| {
                    wait_until(cx, PRESENT_MERGE).await;
                    grid.present_asked.set(false);
                    let _ = cx.update_window(window, |_, window, _| window.request_present());
                })
                .detach();
            }
            let wait = next_due.map_or(STARVED_POLL, |due| due.saturating_duration_since(Instant::now()));
            self.timer = Some(cx.spawn(async move |this, cx| {
                wait_until(cx, wait).await;
                let _ = this.update(cx, |this, cx| this.tick(cx));
            }));
        }
    }

    impl Render for MotionView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.window = Some(window.window_handle());
            if !self.playing {
                self.follow(cx);
            }
            let video = self.size.map(|size| (VideoFrame { source: self.source.clone() }, size));
            let first = self.first_painted.clone();
            let (fade_from, foot, mirror) = (self.look.fade_from, self.look.foot, self.look.mirror);
            let paint = canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let Some((video, (vw, vh))) = video else { return };
                    let fade = fade_from.map(|from| (bounds.origin.y + bounds.size.height * from, bounds.origin.y + bounds.size.height));
                    let stretch = bounds.size.height * foot;
                    let picture = Bounds::new(bounds.origin, size(bounds.size.width, bounds.size.height - stretch));
                    let scale = (f32::from(picture.size.width) / vw.max(1) as f32).max(f32::from(picture.size.height) / vh.max(1) as f32);
                    let fill = size(px(vw as f32 * scale), px(vh as f32 * scale));
                    let origin = point(picture.origin.x + (picture.size.width - fill.width) / 2.0, picture.origin.y + (picture.size.height - fill.height) / 2.0);
                    // `place` cut to `cut`, then its flipped copy cut to the strip beside it.
                    let draw = |window: &mut Window, place: Bounds<Pixels>, cut: Bounds<Pixels>| {
                        window.with_content_mask(Some(ContentMask { bounds: cut }), |window| window.paint_video_faded(place, video.clone(), fade));
                        if mirror > px(0.0) {
                            let left = bounds.origin.x;
                            let place = Bounds::new(point(left * 2.0 - place.origin.x - place.size.width, place.origin.y), place.size);
                            let cut = Bounds::new(point(left - mirror, cut.origin.y), size(mirror, cut.size.height));
                            window.with_content_mask(Some(ContentMask { bounds: cut }), |window| window.paint_video_mirrored(place, video.clone(), fade, true));
                        }
                    };
                    if stretch > px(0.0) {
                        // the fill scaled so one device pixel above the picture's foot reaches over the stretch.
                        let pixel = px(1.0 / window.scale_factor());
                        let grow = stretch / pixel;
                        let foot_y = picture.origin.y + picture.size.height;
                        let tall = Bounds::new(point(origin.x, foot_y - (foot_y - pixel - origin.y) * grow), size(fill.width, fill.height * grow));
                        let under = Bounds::new(point(bounds.origin.x, foot_y), size(bounds.size.width, stretch));
                        draw(window, tall, under);
                    }
                    draw(window, Bounds::new(origin, fill), picture);
                    if first.get().is_none() {
                        first.set(Some(Instant::now()));
                    }
                },
            )
            .size_full();
            let base = div().size_full().child(paint);
            match (self.look.reveal, self.size.is_some()) {
                (true, true) => base.with_animation(("motion-reveal", self.source.id()), Animation::new(motion::duration(motion::MOTION_REVEAL)), |el, delta| el.opacity(delta)).into_any_element(),
                (true, false) => base.opacity(0.0).into_any_element(),
                _ => base.into_any_element(),
            }
        }
    }

    struct Place {
        view: Entity<MotionView>,
        asked: u64,
    }

    /// a place whose motion stopped while it showed. its last picture stays over what replaces it, the still or the
    /// cover, until that has faded in, from `since`.
    struct Leaving {
        since: Option<Instant>,
        asked: u64,
    }

    #[derive(Default)]
    pub struct MotionPlayers {
        places: HashMap<String, Place>,
        live: Rc<Cell<bool>>,
        song: Rc<Cell<bool>>,
        grid: Rc<SharedClock>,
        /// motion was allowed at the last follow, so turning it off releases every decoder once.
        allowed: bool,
        leaving: HashMap<String, Leaving>,
    }

    impl MotionPlayers {
        /// the view for `key` playing `clip`, made or reused. one that wasn't on screen starts at the moment `beside`, the
        /// place of the same loop in another shape, is at.
        pub fn view(&mut self, key: &str, video: &MotionVideo, clip: Clip, look: MotionLook, beside: Option<&str>, frame: u64, cx: &mut Context<crate::shell::Shell>) -> Entity<MotionView> {
            let away = self.places.get(key).is_none_or(|p| p.asked + UNSEEN_AFTER < frame);
            let beside = beside.filter(|_| away).and_then(|other| self.places.get(other)).and_then(|p| Some(Beside { at: p.view.read(cx).moment(COVER_JOIN_LEAD)?.0, view: p.view.downgrade() }));
            if let Some(place) = self.places.get_mut(key) {
                place.asked = frame;
                place.view.update(cx, |v, cx| match beside {
                    Some(beside) => v.start_beside(video, clip, look, beside),
                    None => v.show(video, clip, look, cx),
                });
                return place.view.clone();
            }
            let (live, song, grid) = (self.live.clone(), self.song.clone(), self.grid.clone());
            let view = cx.new(|_| MotionView::new(video, clip, live, song, grid, look, beside));
            self.places.insert(key.to_string(), Place { view: view.clone(), asked: frame });
            view
        }

        pub fn ready(&self, key: &str, cx: &gpui::App) -> bool {
            self.places.get(key).is_some_and(|p| p.view.read(cx).size.is_some())
        }

        /// `key`'s view if it has a picture, kept for frame `frame`.
        pub fn held(&mut self, key: &str, frame: u64, cx: &gpui::App) -> Option<Entity<MotionView>> {
            let place = self.places.get_mut(key).filter(|p| p.view.read(cx).size.is_some())?;
            place.asked = frame;
            Some(place.view.clone())
        }

        /// `key`'s view with `look` while the file of another size is on its way.
        pub fn meanwhile(&mut self, key: &str, look: MotionLook, frame: u64, cx: &mut Context<crate::shell::Shell>) -> Option<Entity<MotionView>> {
            let view = self.held(key, frame, cx)?;
            view.update(cx, |v, _| v.look = look);
            Some(view)
        }

        pub fn first_painted(&self, key: &str, cx: &gpui::App) -> Option<Instant> {
            self.places.get(key)?.view.read(cx).first_painted.get()
        }

        /// motion turning off (Reduce Motion, Low Power, heat) lets every decoder go, keeping each picture and time, and
        /// the places on screen leave over their stills. turning on again, each comes back from its held time and
        /// fades in again over the picture under it.
        pub fn set_allowed(&mut self, allowed: bool, frame: u64, cx: &mut gpui::App) {
            let was = std::mem::replace(&mut self.allowed, allowed);
            if was && !allowed {
                for (key, place) in &self.places {
                    if place.asked + UNSEEN_AFTER >= frame && place.view.read(cx).size.is_some() {
                        self.leaving.insert(key.clone(), Leaving { since: None, asked: frame });
                    }
                }
                for place in self.places.values() {
                    place.view.update(cx, |v, _| v.release());
                }
            } else if !was && allowed {
                self.leaving.clear();
                for place in self.places.values() {
                    place.view.update(cx, |v, _| v.first_painted.set(None));
                }
            }
        }

        /// a place whose motion stopped: its view, holding its last picture, and how far what replaces it has faded
        /// in, 0 until `replaced` says it's drawn. `None` once that fade is over.
        pub fn leaving(&mut self, key: &str, replaced: bool, frame: u64) -> Option<(Entity<MotionView>, f32)> {
            let leaving = self.leaving.get_mut(key)?;
            leaving.asked = frame;
            let Some(view) = self.places.get(key).map(|p| p.view.clone()) else {
                self.leaving.remove(key);
                return None;
            };
            if !replaced {
                return Some((view, 0.0));
            }
            let since = *leaving.since.get_or_insert_with(Instant::now);
            let done = if motion::reduced() { 1.0 } else { since.elapsed().as_secs_f32() / motion::MOTION_REVEAL };
            if done >= 1.0 {
                self.leaving.remove(key);
                return None;
            }
            Some((view, done))
        }

        /// whether the window lets motion play: active, shown, and motion allowed.
        pub fn set_live(&mut self, live: bool, cx: &mut gpui::App) {
            if self.live.replace(live) == live {
                return;
            }
            for place in self.places.values() {
                place.view.update(cx, |v, cx| if live { cx.notify() } else { v.idle(cx) });
            }
        }

        /// the song started or paused: the players that go with it carry on, or hold their picture.
        pub fn set_song_playing(&mut self, playing: bool, cx: &mut gpui::App) {
            if self.song.replace(playing) == playing {
                return;
            }
            for place in self.places.values() {
                place.view.update(cx, |v, cx| match (v.look.with_song, playing) {
                    (false, _) => {}
                    (true, true) => cx.notify(),
                    (true, false) => v.idle(cx),
                });
            }
        }

        /// the hidden release: every decoder goes, with the pictures no view was drawing at frame `frame`. each time stays.
        pub fn release(&mut self, frame: u64, cx: &mut gpui::App) {
            for place in self.places.values() {
                let unseen = place.asked + UNSEEN_AFTER < frame;
                place.view.update(cx, |v, _| {
                    v.release();
                    if unseen {
                        v.drop_picture();
                    }
                });
            }
        }

        /// stops every decode thread, for quitting.
        pub fn stop(&mut self, cx: &mut gpui::App) {
            for (_, place) in self.places.drain() {
                place.view.update(cx, |v, _| v.stop());
            }
        }

        /// players the shell no longer draws close their decoders, keeping picture and time, and are forgotten past
        /// `KEPT_UNSEEN`.
        pub fn trim(&mut self, frame: u64, cx: &mut gpui::App) {
            self.leaving.retain(|_, l| l.asked + UNSEEN_AFTER >= frame);
            let mut unseen: Vec<(String, u64)> = self.places.iter().filter(|(_, p)| p.asked + UNSEEN_AFTER < frame).map(|(k, p)| (k.clone(), p.asked)).collect();
            unseen.sort_by_key(|(_, asked)| std::cmp::Reverse(*asked));
            for (i, (key, _)) in unseen.iter().enumerate() {
                if i >= KEPT_UNSEEN {
                    if let Some(place) = self.places.remove(key) {
                        place.view.update(cx, |v, _| v.stop());
                    }
                } else if let Some(place) = self.places.get(key)
                    && place.view.read(cx).loaded()
                {
                    place.view.update(cx, |v, _| v.release());
                }
            }
            let mut held = 0;
            for (i, (key, _)) in unseen.iter().enumerate() {
                let Some(place) = self.places.get(key) else { continue };
                held += place.view.read(cx).picture_bytes();
                if i > 0 && held > KEPT_PICTURES {
                    place.view.update(cx, |v, _| v.drop_picture());
                }
            }
        }

        /// the places full frame `frame` didn't draw close their decoders, keeping picture and time.
        pub fn release_unseen(&mut self, frame: u64, cx: &mut gpui::App) {
            for place in self.places.values() {
                if place.asked < frame && place.view.read(cx).loaded() {
                    place.view.update(cx, |v, _| v.release());
                }
            }
        }

        /// keeps `key`'s place while nothing of it shows: its player pauses, and lets its decoder go after `IDLE_RELEASE`.
        pub fn rest(&mut self, key: &str, frame: u64, cx: &mut gpui::App) {
            if let Some(place) = self.places.get_mut(key) {
                place.asked = frame;
                place.view.update(cx, |v, cx| v.idle(cx));
            }
        }

        /// each place: key, decoding path, open, playing, and pictures shown, painted, dropped. for the report.
        pub fn report(&self, cx: &gpui::App) -> String {
            let mut keys: Vec<&String> = self.places.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    let v = self.places[k].view.read(cx);
                    let path = v.player.as_ref().and_then(|p| p.path()).map_or("-", |p| p.name());
                    let [shown, painted, undrawn, late] = v.counts.get();
                    let dropped = undrawn + late;
                    let time = v.last_time.map_or("-".to_string(), |t| format!("{t:.2}"));
                    let size = v.size.map_or("-".to_string(), |(w, h)| format!("{w}x{h}"));
                    let leaving = if self.leaving.contains_key(k.as_str()) { " leaving" } else { "" };
                    format!("{k} path={path} open={} playing={} releases={} size={size} time={time} shown={shown} painted={painted} dropped={dropped} (undrawn {undrawn}, late {late}){leaving}", v.loaded(), v.playing, v.releases)
                })
                .collect();
            format!("live={} places={} {}", self.live.get(), self.places.len(), parts.join(" | "))
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn a_new_size_lines_up_with_a_player_passes_into_its_loop() {
            let ahead = |time, next| (super::ahead(time, next, 10.0) * 100.0).round() / 100.0;
            assert_eq!(ahead(1.2, 31.0), 0.2);
            assert_eq!(ahead(0.1, 29.9), 0.2, "already past the start the old one is about to reach");
            assert_eq!(ahead(9.9, 30.1), -0.2);
        }
    }
}

#[cfg(feature = "video")]
pub use imp::{MotionPlayers, clip};

#[cfg(not(feature = "video"))]
#[derive(Default)]
pub struct MotionPlayers;

#[cfg(not(feature = "video"))]
impl MotionPlayers {
    pub fn set_allowed(&mut self, _allowed: bool, _frame: u64, _cx: &mut gpui::App) {}
    pub fn set_live(&mut self, _live: bool, _cx: &mut gpui::App) {}
    pub fn set_song_playing(&mut self, _playing: bool, _cx: &mut gpui::App) {}
    pub fn release(&mut self, _frame: u64, _cx: &mut gpui::App) {}
    pub fn rest(&mut self, _key: &str, _frame: u64, _cx: &mut gpui::App) {}
    pub fn stop(&mut self, _cx: &mut gpui::App) {}
    pub fn trim(&mut self, _frame: u64, _cx: &mut gpui::App) {}
}

/// motion may play here: built with video, the hardware probe done, and no Reduce Motion, Low Power or heat.
pub fn motion_allowed() -> bool {
    #[cfg(feature = "video")]
    {
        navia_video::probed().is_some() && !crate::theme::motion::reduced() && !crate::low_power::on() && !crate::thermal::hot()
    }
    #[cfg(not(feature = "video"))]
    false
}

/// the probe found HEVC decoding in hardware, so the core may pick HEVC variants.
pub fn hevc_in_hardware() -> bool {
    #[cfg(feature = "video")]
    {
        navia_video::probed().is_some_and(|p| p.hevc.is_some())
    }
    #[cfg(not(feature = "video"))]
    false
}

/// probes hardware decoding once, off the main thread, then redraws so the art asks for motion. on Windows, decoders
/// share the window's Direct3D 11 device when it allows, so their pictures are drawn where they were decoded.
pub fn start_probe(window: &gpui::Window, cx: &mut Context<Shell>) {
    #[cfg(all(feature = "video", windows))]
    navia_video::set_d3d11_device(window.d3d11_device());
    #[cfg(not(all(feature = "video", windows)))]
    let _ = window;
    #[cfg(feature = "video")]
    cx.spawn(async move |this, cx| {
        let found = cx.background_executor().spawn(async { navia_video::probe() }).await;
        eprintln!("navia: motion video hevc={:?} h264={:?}", found.hevc.map(|p| p.name()), found.h264.map(|p| p.name()));
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();
    #[cfg(not(feature = "video"))]
    let _ = cx;
}

impl Shell {
    /// the motion video for `key`, played while the core keeps its file the first time. until that has started, the size
    /// on screen, or `None` when there's none (the picture under it shows).
    pub fn motion_video(&mut self, key: &str, video: &MotionVideo, look: MotionLook, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.motion_video_beside(key, video, look, None, cx)
    }

    /// [`Self::motion_video`] starting at the moment `beside`'s loop is at, another shape of the same one.
    pub fn motion_video_beside(&mut self, key: &str, video: &MotionVideo, look: MotionLook, beside: Option<&str>, cx: &mut Context<Self>) -> Option<AnyElement> {
        #[cfg(feature = "video")]
        {
            if !motion_allowed() {
                return None;
            }
            self.motion.set_song_playing(self.player.playing, cx);
            let frame = self.frame;
            let view = match self.library.as_ref()?.apple_motion_file(video) {
                Some(file) => self.motion.view(key, video, clip(file), look, beside, frame, cx),
                None => self.motion.meanwhile(key, look, frame, cx)?,
            };
            Some(view.into_any_element())
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (key, video, look, beside, cx);
            None
        }
    }

    /// an album's motion cover for a box in pixels, the 3:4 one with `tall` where there is one, when the setting is on
    /// and motion may play.
    pub fn album_motion(&self, album: &str, width: f32, height: f32, tall: bool) -> Option<MotionVideo> {
        if !self.prefs.album_art || album.is_empty() || !motion_allowed() {
            return None;
        }
        self.library.as_ref()?.apple_art(&Self::album_ask(album, width, height, tall))?.video
    }

    fn album_ask(album: &str, width: f32, height: f32, tall: bool) -> ArtAsk {
        let step = |v: f32| ((v / APPLE_ART_SIZE_STEP).ceil() * APPLE_ART_SIZE_STEP) as u32;
        ArtAsk { kind: ArtKind::Album, id: album.to_string(), width: step(width), height: step(height), logo_px: 0, motion: true, hevc_in_hardware: hevc_in_hardware(), tall, video_alone: true }
    }

    /// what's known without asking of an album's motion cover in a box `side` pixels wide. one that couldn't be read
    /// doesn't count.
    pub fn album_motion_known(&self, album: &str, side: f32) -> AlbumMotion {
        let Some(library) = self.library.as_ref().filter(|_| self.prefs.album_art && !album.is_empty() && motion_allowed()) else { return AlbumMotion::default() };
        match library.apple_art_known(ArtKind::Album, album, true, true) {
            Some(known) if known.shows && !library.apple_art_missed(&Self::album_ask(album, side, side, false)) => {
                let tall = known.tall && !library.apple_art_missed(&Self::album_ask(album, side, side * COVER_TALL_RATIO, true));
                AlbumMotion { shows: true, tall, fit: known.fit }
            }
            _ => AlbumMotion::default(),
        }
    }

    /// looks up the playing song's album and the next one's while their videos may play, so a player knows on its first
    /// frame whether there's one. asks again only when either changes.
    pub fn ready_albums(&mut self) {
        thread_local! {
            static ASKED: std::cell::RefCell<Option<(gpui::SharedString, Option<u32>)>> = const { std::cell::RefCell::new(None) };
        }
        let next = self.player.queue.get(self.player.queue_pos + 1).copied();
        let playing = self.player.current.as_ref().map(|song| &song.album_id).filter(|album| self.prefs.album_art && !album.is_empty() && motion_allowed());
        let pair = playing.map(|playing| (playing.clone(), next));
        if ASKED.with(|asked| *asked.borrow() == pair) {
            return;
        }
        if let Some((playing, next)) = &pair {
            let next = next.map(|row| self.song_by_rowid(row).album_id).filter(|next| next != playing);
            if let Some(library) = self.library.as_ref() {
                library.apple_art_ready_albums(playing, next.as_deref());
            }
        }
        ASKED.with(|asked| *asked.borrow_mut() = pair);
    }

    /// `key`'s player has a picture to show.
    pub fn motion_ready(&self, key: &str, cx: &gpui::App) -> bool {
        #[cfg(feature = "video")]
        {
            self.motion.ready(key, cx)
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (key, cx);
            false
        }
    }

    /// `key`'s player as it is, without asking for its video again, while what takes its place fades in.
    pub fn motion_held(&mut self, key: &str, cx: &gpui::App) -> Option<AnyElement> {
        #[cfg(feature = "video")]
        {
            let frame = self.frame;
            self.motion.held(key, frame, cx).map(IntoElement::into_any_element)
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (key, cx);
            None
        }
    }

    /// a place whose motion just stopped, while its last picture stays over what replaces it: the element, and how far
    /// the replacement has faded in (0 until `replaced`). the leaving ends once that fade is over.
    pub fn motion_leaving(&mut self, key: &str, replaced: bool) -> Option<(AnyElement, f32)> {
        #[cfg(feature = "video")]
        {
            if motion_allowed() {
                return None;
            }
            let (view, done) = self.motion.leaving(key, replaced, self.frame)?;
            Some((view.into_any_element(), done))
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (key, replaced);
            None
        }
    }

    /// [`Self::motion_leaving`] over a picture already drawn under it: the video fades out over it.
    pub fn motion_leaving_faded(&mut self, key: &str) -> Option<AnyElement> {
        use gpui::prelude::*;
        use gpui::{Animation, AnimationExt};
        let (element, _) = self.motion_leaving(key, true)?;
        let fade = Animation::new(crate::theme::motion::duration(crate::theme::motion::MOTION_REVEAL)).with_easing(|t| crate::theme::motion::cubic_bezier(crate::theme::motion::EASE, t));
        Some(gpui::div().absolute().inset_0().child(element).with_animation(gpui::SharedString::from(format!("motion-leave:{key}")), fade, |el, done| el.opacity(1.0 - done)).into_any_element())
    }

    /// when `key`'s first picture was painted, for a handoff timed from it.
    pub fn motion_first_painted(&self, key: &str, cx: &gpui::App) -> Option<std::time::Instant> {
        #[cfg(feature = "video")]
        {
            self.motion.first_painted(key, cx)
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (key, cx);
            None
        }
    }

    /// the players' state, for the `report` script step.
    pub fn motion_report(&self, cx: &gpui::App) -> String {
        #[cfg(feature = "video")]
        {
            format!("allowed={} {}", motion_allowed(), self.motion.report(cx))
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = cx;
            "off".into()
        }
    }

    /// once this full frame is drawn, the players it left out close their decoders: a page at rest may not draw the
    /// whole shell again for long. page blocks ask for theirs as they lay out, after the shell's render.
    pub fn motion_after_frame(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "video")]
        {
            let (frame, shell) = (self.frame, cx.entity().downgrade());
            cx.defer(move |cx| {
                let _ = shell.update(cx, |shell, cx| shell.motion.release_unseen(frame, cx));
            });
        }
        #[cfg(not(feature = "video"))]
        let _ = cx;
    }

    /// tells the players whether the window lets them play. called on activation and visibility changes and each
    /// render.
    pub fn motion_follow(&mut self, cx: &mut Context<Self>) {
        let allowed = motion_allowed();
        self.motion.set_allowed(allowed, self.frame, cx);
        self.motion.set_live(self.window_active && self.window_shown && allowed, cx);
        self.motion.set_song_playing(self.player.playing, cx);
    }
}
