//! Artwork processing on background threads. Thumbnails, dock artwork with its pre-blurred
//! reflection, and tinted backgrounds, since GPUI has no blur or masks.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use futures::channel::mpsc::UnboundedSender;
use gpui::{RenderImage, SharedString};
use image::{Frame, ImageBuffer, Rgba, RgbaImage};

use crate::color::{Srgb, player_vivid};
use crate::model::{Library, PlaylistCover};

pub type Rgba16 = ImageBuffer<Rgba<u16>, Vec<u16>>;

pub fn resize_rgba(src: &RgbaImage, w: u32, h: u32, filter: FilterType) -> RgbaImage {
    let source = Image::from_vec_u8(src.width(), src.height(), src.as_raw().clone(), PixelType::U8x4).unwrap();
    let mut target = Image::new(w.max(1), h.max(1), PixelType::U8x4);
    Resizer::new()
        .resize(&source, &mut target, &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter)))
        .unwrap();
    RgbaImage::from_raw(w.max(1), h.max(1), target.into_vec()).unwrap()
}

fn resize_rgba16(src: &Rgba16, w: u32, h: u32, filter: FilterType) -> Rgba16 {
    let bytes: Vec<u8> = src.as_raw().iter().flat_map(|v| v.to_ne_bytes()).collect();
    let source = Image::from_vec_u8(src.width(), src.height(), bytes, PixelType::U16x4).unwrap();
    let mut target = Image::new(w.max(1), h.max(1), PixelType::U16x4);
    Resizer::new()
        .resize(&source, &mut target, &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter)))
        .unwrap();
    let out = target.into_vec().chunks_exact(2).map(|b| u16::from_ne_bytes([b[0], b[1]])).collect();
    ImageBuffer::from_raw(w.max(1), h.max(1), out).unwrap()
}

/// Converts straight-alpha RGBA to the BGRA GPUI wants.
pub fn into_render_image(mut rgba: RgbaImage) -> Arc<RenderImage> {
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(rgba)]))
}

/// A thumbnail with the same center crop as CSS `object-fit: cover`.
pub fn thumbnail(src: &RgbaImage, size: u32) -> Arc<RenderImage> {
    into_render_image(cover_crop_at(src, size, size, 0.5))
}

pub fn library_pixels(library: &dyn Library, id: &str, px: u32) -> Option<RgbaImage> {
    library.album_thumbnail(id, px).and_then(|bytes| image::load_from_memory(&bytes).ok()).map(|i| i.into_rgba8())
}

pub struct Rng(u32);

impl Rng {
    pub fn new() -> Self {
        Self(0x9e37_79b9)
    }
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 16) as f32 / 65535.0
    }
    /// Triangular noise of about one 8-bit step.
    pub fn tri(&mut self) -> f32 {
        self.next() - self.next()
    }
}

/// The cover's tint from the core's `dominant_tint`, so every platform takes the same color
/// from a cover.
pub fn tint_of(src: &RgbaImage) -> Srgb {
    let [r, g, b] = navia_core::artwork::dominant_tint(src);
    Srgb { r: f32::from(r) / 255.0, g: f32::from(g) / 255.0, b: f32::from(b) / 255.0 }
}

pub fn palette(src: &RgbaImage) -> Vec<Srgb> {
    navia_core::artwork::cover_palette(src).into_iter().map(|[r, g, b]| Srgb { r: f32::from(r) / 255.0, g: f32::from(g) / 255.0, b: f32::from(b) / 255.0 }).collect()
}

/// Sizes for one dock bake, in device pixels.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DockGeometry {
    pub width: u32,
    pub height: u32,
    pub art_h: u32,
    pub reflect_top: u32,
    pub reflect_h: u32,
    /// Device pixels per logical pixel.
    pub blur_px: u32,
}

/// One album's dock images.
pub struct DockBake {
    pub geometry: DockGeometry,
    /// The gradient the dock sits on, dithered.
    pub background: Arc<RenderImage>,
    /// Artwork with its fade and the blurred reflection below, in straight alpha.
    pub art_stack: Arc<RenderImage>,
    pub art_peaks: Arc<PeakGrid>,
}

fn saturate(px: [f32; 3], amount: f32) -> [f32; 3] {
    let luma = 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
    [luma + (px[0] - luma) * amount, luma + (px[1] - luma) * amount, luma + (px[2] - luma) * amount]
}

/// A vertical gradient as a dithered opaque sprite. A one-row image stretched by GPUI would
/// band, because the dither can't survive scaling.
fn vertical_gradient(w: u32, h: u32, stops: &[(f32, Srgb)]) -> Arc<RenderImage> {
    let mut rng = Rng::new();
    let mut out = RgbaImage::new(w.max(1), h.max(1));
    for y in 0..h.max(1) {
        let t = y as f32 / (h.max(2) - 1) as f32;
        let color = sample_stops(stops, t);
        for x in 0..w.max(1) {
            let n = rng.tri();
            let c = |v: f32| (v * 255.0 + n).round().clamp(0.0, 255.0) as u8;
            out.put_pixel(x, y, Rgba([c(color.r), c(color.g), c(color.b), 255]));
        }
    }
    into_render_image(out)
}

fn sample_stops(stops: &[(f32, Srgb)], t: f32) -> Srgb {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.0 {
            let local = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
            return b.1.mix(a.1, local);
        }
    }
    stops[stops.len() - 1].1
}

/// Bakes the dock background and the artwork stack, the art with its bottom fade over the
/// blurred reflection. Everything is at device size so nothing scales at draw time.
pub fn bake_dock(src: &RgbaImage, g: DockGeometry, tint: Srgb) -> DockBake {
    let vivid = player_vivid(tint);
    let bottom = vivid.mix(Srgb::hex(crate::theme::DOCK_SHADE), crate::theme::PLAYER_SHADE_MIX);
    // The vivid tint down to 35%, then mixed toward the dark end at the bottom.
    let background = vertical_gradient(g.width, g.height, &[(0.0, vivid), (0.35, vivid), (1.0, bottom)]);

    let stack_h = (g.reflect_top + g.reflect_h).max(g.art_h);
    let (w, h) = (g.width as usize, stack_h as usize);
    // Premultiplied RGBA in floats, so the blend adds no rounding of its own.
    let mut buf = vec![[0f32; 4]; w * h];

    // The reflection is the bottom of the cover, flipped and blurred at low resolution.
    let reflect_src = cover_crop_at(src, g.width, g.reflect_h, 1.0);
    let small_w = (g.width / 4).max(8);
    let small_h = (g.reflect_h / 4).max(8);
    let small = resize_rgba(&reflect_src, small_w, small_h, FilterType::Bilinear);
    let small16: Rgba16 = ImageBuffer::from_fn(small_w, small_h, |x, y| {
        let p = small.get_pixel(x, small_h - 1 - y).0;
        Rgba(p.map(|c| u16::from(c) * 257))
    });
    let blurred = image::imageops::blur(&small16, g.blur_px as f32 / 4.0);
    let upscaled = resize_rgba16(&blurred, g.width, g.reflect_h, FilterType::CatmullRom);
    // Mask the reflection, opaque at its top and gone by its bottom.
    let fade = |y: f32| -> f32 {
        let t = 1.0 - y / g.reflect_h as f32;
        ((t - 0.0) / 0.8).clamp(0.0, 1.0)
    };
    for y in 0..g.reflect_h as usize {
        let dest_y = g.reflect_top as usize + y;
        if dest_y >= h {
            break;
        }
        let m = fade(y as f32) * crate::theme::size::REFLECT_OPACITY;
        for x in 0..w {
            let p = upscaled.get_pixel(x as u32, y as u32).0;
            let [r, g2, b] = saturate(
                [f32::from(p[0]) / 65535.0, f32::from(p[1]) / 65535.0, f32::from(p[2]) / 65535.0],
                crate::theme::size::REFLECT_SATURATION,
            );
            buf[dest_y * w + x] = [r.clamp(0.0, 1.0) * m, g2.clamp(0.0, 1.0) * m, b.clamp(0.0, 1.0) * m, m];
        }
    }

    // Artwork on top, faded out over its last 20%.
    let art = cover_crop_at(src, g.width, g.art_h, 0.0);
    let art_h = g.art_h as usize;
    let mut art_peaks = PeakGrid::sized(g.width, g.art_h);
    let cells = resize_rgba(&art, art_peaks.cols.max(1), art_peaks.rows.max(1), FilterType::Box);
    for (x, y, p) in cells.enumerate_pixels() {
        art_peaks.note(x * PeakGrid::CELL, y * PeakGrid::CELL, Srgb { r: f32::from(p[0]) / 255.0, g: f32::from(p[1]) / 255.0, b: f32::from(p[2]) / 255.0 }.luminance());
    }
    for y in 0..art_h.min(h) {
        let t = y as f32 / g.art_h as f32;
        let m = if t < 0.8 { 1.0 } else { ((1.0 - t) / 0.2).clamp(0.0, 1.0) };
        for x in 0..w {
            let p = art.get_pixel(x as u32, y as u32).0;
            let sa = m * f32::from(p[3]) / 255.0;
            let src_px = [f32::from(p[0]) / 255.0 * sa, f32::from(p[1]) / 255.0 * sa, f32::from(p[2]) / 255.0 * sa, sa];
            let d = &mut buf[y * w + x];
            for ch in 0..4 {
                d[ch] = src_px[ch] + d[ch] * (1.0 - sa);
            }
        }
    }

    // Dither down to 8 bits, and un-premultiply for GPUI's straight-alpha sprites.
    let mut rng = Rng::new();
    let mut out = RgbaImage::new(g.width, stack_h);
    for y in 0..h {
        for x in 0..w {
            let d = buf[y * w + x];
            let a = d[3];
            if a <= 0.001 {
                continue;
            }
            let n = rng.tri();
            let c = |v: f32| ((v / a).clamp(0.0, 1.0) * 255.0 + n).round().clamp(0.0, 255.0) as u8;
            let alpha = (a * 255.0 + n).round().clamp(0.0, 255.0) as u8;
            out.put_pixel(x as u32, y as u32, Rgba([c(d[0]), c(d[1]), c(d[2]), alpha]));
        }
    }
    DockBake { geometry: g, background, art_stack: into_render_image(out), art_peaks: Arc::new(art_peaks) }
}

/// The brightest luminance in each cell of a baked backdrop, so the expanded player can scrim
/// its text only as much as the pixels underneath need.
#[derive(Debug, Default)]
pub struct PeakGrid {
    pub cell: u32,
    pub cols: u32,
    pub rows: u32,
    pub peaks: Vec<f32>,
}

impl PeakGrid {
    pub const CELL: u32 = 8;

    pub fn sized(width: u32, height: u32) -> Self {
        let cell = Self::CELL;
        let (cols, rows) = (width.div_ceil(cell), height.div_ceil(cell));
        Self { cell, cols, rows, peaks: vec![0f32; (cols * rows) as usize] }
    }

    pub fn note(&mut self, x: u32, y: u32, luminance: f32) {
        let slot = &mut self.peaks[((y / self.cell) * self.cols + x / self.cell) as usize];
        *slot = slot.max(luminance);
    }

    /// The brightest cell touching the rectangle, in the backdrop's device pixels.
    pub fn max_in(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
        if self.cols == 0 || self.rows == 0 || x1 <= x0 || y1 <= y0 {
            return 0.0;
        }
        let c = self.cell as f32;
        let (cx0, cy0) = ((x0 / c).floor().max(0.0) as u32, (y0 / c).floor().max(0.0) as u32);
        let (cx1, cy1) = (((x1 / c).ceil() as u32).min(self.cols), ((y1 / c).ceil() as u32).min(self.rows));
        let mut peak = 0f32;
        for y in cy0..cy1 {
            for x in cx0..cx1 {
                peak = peak.max(self.peaks[(y * self.cols + x) as usize]);
            }
        }
        peak
    }
}

/// The expanded player's backdrop, a diagonal gradient plus a blurred, tinted copy of the art,
/// and its peak grid. `blur_px` is `theme::PLAYER_GLOW_BLUR` in device pixels.
pub fn bake_expanded(src: &RgbaImage, width: u32, height: u32, tint: Srgb, blur_px: f32) -> (Arc<RenderImage>, Arc<PeakGrid>) {
    let vivid = player_vivid(tint);
    let c0 = vivid.mix(Srgb::hex(crate::theme::PLAYER_SHADE_START), crate::theme::PLAYER_SHADE_MIX);
    let c2 = vivid.mix(Srgb::hex(crate::theme::PLAYER_SHADE_END), 0.58);
    // The glow is the cover filling a centered box 140% of the window, of which the window shows
    // the middle. A small copy of that middle plus room for the blur is blurred by the same
    // deviation, then the window's part is scaled up.
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let side = 1.4 * w.max(h);
    let (sw, sh) = (src.width().max(1) as f32, src.height().max(1) as f32);
    let cover = (side / sw).max(side / sh);
    let (small_w, small_h) = (96u32, ((96.0 * h / w).round() as u32).max(1));
    let per_small = w / small_w as f32;
    let sigma = (blur_px / per_small).max(0.5);
    let margin = (2.0 * sigma).ceil() as u32;
    let (grid_w, grid_h) = (small_w + margin * 2, small_h + margin * 2);
    let n = SMALL_SOURCE_PX;
    let src_small = resize_rgba(src, n, n, FilterType::Bilinear);
    let to_src = |gx: u32, gy: u32| {
        let wx = (gx as f32 - margin as f32 + 0.5) * per_small - w / 2.0;
        let wy = (gy as f32 - margin as f32 + 0.5) * per_small - h / 2.0;
        let (u, v) = ((wx / cover + sw / 2.0) / sw, (wy / cover + sh / 2.0) / sh);
        let last = (n - 1) as f32;
        let (x, y) = ((u * n as f32).clamp(0.0, last) as u32, (v * n as f32).clamp(0.0, last) as u32);
        src_small.get_pixel(x, y).0
    };
    let small16: Rgba16 = ImageBuffer::from_fn(grid_w, grid_h, |x, y| {
        let p = to_src(x, y);
        let [r, g, b] = saturate(
            [f32::from(p[0]) / 255.0, f32::from(p[1]) / 255.0, f32::from(p[2]) / 255.0],
            crate::theme::size::PLAYER_GLOW_SATURATION,
        );
        Rgba([r, g, b, 1.0].map(|c: f32| (c * crate::theme::size::PLAYER_GLOW_BRIGHTNESS).clamp(0.0, 1.0)).map(|c| (c * 65535.0) as u16))
    });
    let blurred = image::imageops::blur(&small16, sigma);
    let inner = image::imageops::crop_imm(&blurred, margin, margin, small_w, small_h).to_image();
    let glow = resize_rgba16(&inner, width, height, FilterType::CatmullRom);
    let mut rng = Rng::new();
    let mut out = RgbaImage::new(width.max(1), height.max(1));
    let (fw, fh) = (width.max(2) as f32 - 1.0, height.max(2) as f32 - 1.0);
    let mut peaks = PeakGrid::sized(width, height);
    for y in 0..height {
        for x in 0..width {
            // 135 degree gradient with stops at 0%, 42% and 100%.
            let t = (x as f32 / fw + y as f32 / fh) / 2.0;
            let base = if t < 0.42 { vivid.mix(c0, t / 0.42) } else { c2.mix(vivid, (t - 0.42) / 0.58) };
            let g = glow.get_pixel(x, y).0;
            let n = rng.tri();
            let m = crate::theme::size::PLAYER_GLOW_OPACITY;
            let c = |b: f32, g: u16| ((b * (1.0 - m) + f32::from(g) / 65535.0 * m) * 255.0 + n).round().clamp(0.0, 255.0) as u8;
            let px = [c(base.r, g[0]), c(base.g, g[1]), c(base.b, g[2])];
            let lum = Srgb { r: f32::from(px[0]) / 255.0, g: f32::from(px[1]) / 255.0, b: f32::from(px[2]) / 255.0 }.luminance();
            peaks.note(x, y, lum);
            out.put_pixel(x, y, Rgba([px[0], px[1], px[2], 255]));
        }
    }
    (into_render_image(out), Arc::new(peaks))
}

/// The first `MAX_COLLAGE` distinct values, in order.
pub fn first_distinct(items: impl IntoIterator<Item = SharedString>) -> Vec<SharedString> {
    let mut out: Vec<SharedString> = Vec::with_capacity(MAX_COLLAGE);
    for item in items {
        if !out.contains(&item) {
            out.push(item);
            if out.len() == MAX_COLLAGE {
                break;
            }
        }
    }
    out
}

const MAX_COLLAGE: usize = 4;

/// Which covers fill the grid's four cells, the way Navidrome tiles its own. Reading order,
/// with leftover cells repeated so none is empty. A single cover fills the square.
fn collage_cells(count: usize) -> &'static [usize] {
    match count {
        0 => &[],
        1 => &[0],
        2 => &[0, 1, 1, 0],
        3 => &[0, 1, 2, 0],
        _ => &[0, 1, 2, 3],
    }
}

/// A 2x2 grid of covers, or one cover filling the square when there's only one.
fn collage(tiles: &[RgbaImage], size: u32) -> RgbaImage {
    collage_fill(tiles, size, size, |tile, w, h| cover_crop_at(tile, w, h, 0.5))
}

/// the collage stretched to `width` by `height`, each cell cropped by `crop` to fill its share.
fn collage_fill(tiles: &[RgbaImage], width: u32, height: u32, crop: impl Fn(&RgbaImage, u32, u32) -> RgbaImage) -> RgbaImage {
    let (width, height) = (width.max(1), height.max(1));
    let cells = collage_cells(tiles.len());
    let mut out = RgbaImage::from_pixel(width, height, Rgba([0x26, 0x26, 0x28, 255]));
    if let [only] = cells {
        let fill = crop(&tiles[*only], width, height);
        image::imageops::replace(&mut out, &fill, 0, 0);
        return out;
    }
    let (half_w, half_h) = (width / 2, height / 2);
    for (position, tile) in cells.iter().enumerate() {
        let (column, row) = (position as u32 % 2, position as u32 / 2);
        let cell_w = if column == 0 { half_w } else { width - half_w };
        let cell_h = if row == 0 { half_h } else { height - half_h };
        let cell = crop(&tiles[*tile], cell_w.max(1), cell_h.max(1));
        image::imageops::replace(&mut out, &cell, i64::from(column * half_w), i64::from(row * half_h));
    }
    out
}

/// The cover a playlist shows. The server's, a grid from its albums, or `None` for the
/// plain placeholder.
fn make_playlist_cover(library: &dyn Library, id: &str, size: u32) -> Option<Arc<RenderImage>> {
    match playlist_cover_pixels(library, id, size)? {
        CoverPixels::Server(art) => Some(thumbnail(&art, size)),
        CoverPixels::Grid(grid) => Some(into_render_image(grid)),
    }
}

enum CoverPixels {
    Server(RgbaImage),
    Grid(RgbaImage),
}

impl CoverPixels {
    fn image(&self) -> &RgbaImage {
        match self {
            Self::Server(image) | Self::Grid(image) => image,
        }
    }
}

/// The pixels a playlist's cover shows, for a thumbnail or its page tint.
fn playlist_cover_pixels(library: &dyn Library, id: &str, size: u32) -> Option<CoverPixels> {
    match library.playlist_cover(id, size) {
        PlaylistCover::Server(bytes) => image::load_from_memory(&bytes).ok().map(|i| CoverPixels::Server(i.into_rgba8())),
        PlaylistCover::Albums(albums) => {
            let cell = (size / 2).max(1);
            let tiles: Vec<RgbaImage> = albums.iter().filter_map(|a| library_pixels(library, a, cell)).collect();
            (!tiles.is_empty()).then(|| CoverPixels::Grid(collage(&tiles, size)))
        }
        PlaylistCover::Empty => None,
    }
}

/// A cover of albums laid out as a playlist grid, for a mix (`mix:<ids>`). `None` until every
/// album loads, so the thumbnail cache asks again.
fn make_album_grid(library: &dyn Library, ids: &str, size: u32) -> Option<Arc<RenderImage>> {
    album_grid_tiles(library, ids, size).map(|tiles| into_render_image(collage(&tiles, size)))
}

fn album_grid_tiles(library: &dyn Library, ids: &str, size: u32) -> Option<Vec<RgbaImage>> {
    let ids: Vec<&str> = ids.split('|').filter(|s| !s.is_empty()).collect();
    let cell = (size / 2).max(1);
    let tiles: Vec<RgbaImage> = ids.iter().filter_map(|id| library_pixels(library, id, cell)).collect();
    (!tiles.is_empty() && tiles.len() == ids.len()).then_some(tiles)
}

/// what a bake starts from: a cover, a photo, or a playlist's or mix's grid filling `width` by `height`, its cells cropped like a sheet's cover.
/// `size` is the pixels the bake draws from it (longest side).
fn bake_source(library: &dyn Library, id: &str, width: u32, height: u32, size: u32) -> Option<RgbaImage> {
    let crop = |tile: &RgbaImage, w: u32, h: u32| cover_crop_at(tile, w, h, crate::theme::size::SHEET_COVER_FOCUS_Y);
    if let Some(playlist) = id.strip_prefix("pl:") {
        return match library.playlist_cover(playlist, size) {
            PlaylistCover::Server(bytes) => image::load_from_memory(&bytes).ok().map(|i| i.into_rgba8()),
            PlaylistCover::Albums(albums) => {
                let cell = (size / 2).max(1);
                let tiles: Vec<RgbaImage> = albums.iter().filter_map(|a| library_pixels(library, a, cell)).collect();
                (!tiles.is_empty()).then(|| collage_fill(&tiles, width, height, crop))
            }
            PlaylistCover::Empty => None,
        };
    }
    if let Some(ids) = id.strip_prefix("mix:") {
        return album_grid_tiles(library, ids, size).map(|tiles| collage_fill(&tiles, width, height, crop));
    }
    if id == LIKED_COVER {
        return liked_cover_pixels();
    }
    library_pixels(library, id, size)
}

/// the art key of Navia's own Liked Songs cover, served like any thumbnail through the art cache.
pub const LIKED_COVER: &str = "nv:liked";

/// sized for the page header.
const LIKED_COVER_BYTES: &[u8] = include_bytes!("../assets/covers/liked-songs-512.webp");

fn liked_cover_pixels() -> Option<RgbaImage> {
    image::load_from_memory(LIKED_COVER_BYTES).ok().map(|i| i.into_rgba8())
}

/// the tint of a playlist's current cover, by the album rule; `None` for a placeholder. `key` is from `Shell::playlist_art_key`.
fn playlist_tint(library: &dyn Library, key: &str) -> Option<Srgb> {
    if let Some(ids) = key.strip_prefix("gtint:") {
        return grid_tint(library, ids);
    }
    if key == LIKED_COVER {
        return liked_cover_pixels().map(|pixels| tint_of(&pixels));
    }
    if let Some(picture) = key.strip_prefix("vivid:") {
        return vivid(library, picture);
    }
    if let Some(url) = key.strip_prefix(AVATAR_PREFIX) {
        let pixels = navia_core::lanyard::watch::fetch_image(url).and_then(|bytes| image::load_from_memory(&bytes).ok())?;
        return Some(tint_of(&pixels.into_rgba8()));
    }
    // the artist page's tone, its photo field's color.
    if let Some(photo) = key.strip_prefix("photo:") {
        let [r, g, b] = library.photo_field(photo)?.color;
        return Some(Srgb::hex(u32::from_be_bytes([0, r, g, b])));
    }
    if let Some(photo) = key.strip_prefix("photo-mean:") {
        let [r, g, b] = library.photo_field(photo)?.mean();
        return Some(Srgb::hex(u32::from_be_bytes([0, r, g, b])));
    }
    let id = key.strip_prefix("pl:")?;
    playlist_cover_pixels(library, id, 256).map(|pixels| tint_of(pixels.image()))
}

pub fn vivid_key(picture: &str) -> SharedString {
    format!("vivid:{picture}").into()
}

fn vivid(library: &dyn Library, picture: &str) -> Option<Srgb> {
    crate::color::vivid(&crate::color::picture_clusters(library, picture)?)
}

pub fn mix_wash_key(bottom: Srgb, photo: &str) -> SharedString {
    format!("mwash:{:06x}:{photo}", crate::color::to_hex(bottom)).into()
}

fn make_mix_wash(library: &dyn Library, key: &str, size: u32) -> Option<Arc<RenderImage>> {
    use crate::theme::size::{MIX_WASH_CONTRAST, MIX_WASH_TINT};
    let (hex, photo) = key.strip_prefix("mwash:")?.split_once(':')?;
    let bottom = Srgb::hex(u32::from_str_radix(hex, 16).ok()?);
    let top = crate::color::vivid_top(bottom);
    let side = size.max(1);
    let src = library_pixels(library, photo, side)?;
    let src = cover_crop_at(&src, side, side, 0.5);
    let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    // W3C SetLum with ClipColor: the gradient's color at the photo's lightness.
    let set_lum = |c: [f32; 3], l: f32| {
        let d = l - lum(c);
        let c = c.map(|v| v + d);
        let (l, n, x) = (lum(c), c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        c.map(|v| {
            let v = if n < 0.0 { l + (v - l) * l / (l - n).max(1e-6) } else { v };
            if x > 1.0 { l + (v - l) * (1.0 - l) / (x - l).max(1e-6) } else { v }
        })
    };
    let out = RgbaImage::from_fn(side, side, |x, y| {
        let p = src.get_pixel(x, y);
        let gray = 0.2126 * f32::from(p[0]) / 255.0 + 0.7152 * f32::from(p[1]) / 255.0 + 0.0722 * f32::from(p[2]) / 255.0;
        let gray = ((gray - 0.5) * MIX_WASH_CONTRAST + 0.5).clamp(0.0, 1.0);
        let k = (y as f32 + 0.5) / side as f32;
        let g = [top.r + (bottom.r - top.r) * k, top.g + (bottom.g - top.g) * k, top.b + (bottom.b - top.b) * k];
        let washed = set_lum(g, gray);
        let c = [0, 1, 2].map(|i| ((washed[i] + (g[i] - washed[i]) * MIX_WASH_TINT).clamp(0.0, 1.0) * 255.0).round() as u8);
        Rgba([c[0], c[1], c[2], 255])
    });
    Some(into_render_image(out))
}

pub fn photo_tint_key(photo: &str) -> SharedString {
    format!("photo:{photo}").into()
}

/// the mean color of the artist page's photo field, for the logo over it.
pub fn photo_mean_key(photo: &str) -> SharedString {
    format!("photo-mean:{photo}").into()
}

pub fn grid_tint_key(album_ids: &[SharedString]) -> SharedString {
    let ids: Vec<&str> = album_ids.iter().map(|s| s.as_ref()).collect();
    format!("gtint:{}", ids.join("|")).into()
}

fn grid_tint(library: &dyn Library, ids: &str) -> Option<Srgb> {
    let ids: Vec<&str> = ids.split('|').filter(|s| !s.is_empty()).collect();
    let tiles: Vec<RgbaImage> = ids.iter().filter_map(|id| library_pixels(library, id, 128)).collect();
    (!tiles.is_empty() && tiles.len() == ids.len()).then(|| tint_of(&collage(&tiles, 256)))
}

/// the drop shadow under a fanned cover, by the cover's side and the device pixels per token.
pub fn card_shadow_key(side_px: u32, px_per_token: f32) -> SharedString {
    format!("cshadow:{side_px}:{}", (px_per_token * 1000.0).round() as u32).into()
}

/// how far a fanned cover's shadow picture reaches past the cover on each side, and how far down its middle sits,
/// in device pixels.
pub fn card_shadow_reach(px_per_token: f32) -> (f32, f32) {
    let (_, y, blur, _) = crate::theme::size::SHADOW_ART;
    ((blur * px_per_token / 2.0 * 3.0).ceil(), y * px_per_token)
}

/// a fanned cover's shadow without its offset: the cover's rounded square grown by the shadow's spread and blurred,
/// in the shadow's color, on a square `card_shadow_reach` larger on each side. turned with the cover as it moves.
fn make_card_shadow(key: &str) -> Option<Arc<RenderImage>> {
    use crate::theme::size::{R_SM, SHADOW_ART};
    let mut parts = key.strip_prefix("cshadow:")?.split(':');
    let side = parts.next()?.parse::<f32>().ok()?.max(1.0);
    let scale = parts.next()?.parse::<f32>().ok()? / 1000.0;
    let (color, _, blur, spread) = SHADOW_ART;
    let (reach, _) = card_shadow_reach(scale);
    let n = (side + 2.0 * reach).round().max(1.0) as u32;
    let (half, radius) = ((side / 2.0 + spread * scale).max(0.0), (R_SM * scale + spread * scale).max(0.0));
    let mid = n as f32 / 2.0;
    let mask = image::GrayImage::from_fn(n, n, |x, y| {
        let (qx, qy) = (x as f32 + 0.5 - mid, y as f32 + 0.5 - mid);
        let d = gpui::corner_sdf((half - qx.abs(), half - qy.abs()), radius, (half, half), 0.5);
        image::Luma([((0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u8])
    });
    let sigma = blur * scale / 2.0;
    let mask = if sigma > 0.3 { image::imageops::blur(&mask, sigma) } else { mask };
    let alpha = (color & 0xff) as f32 / 255.0;
    let [r, g, b, _] = color.to_be_bytes();
    let out = RgbaImage::from_fn(n, n, |x, y| Rgba([r, g, b, (f32::from(mask.get_pixel(x, y).0[0]) * alpha).round() as u8]));
    Some(into_render_image(out))
}

/// The artist header's photo, `h` device pixels tall and as wide as its aspect, up to `max_w`.
/// A wider photo is cropped to that.
pub fn bake_artist_art(src: &RgbaImage, max_w: u32, h: u32) -> Arc<RenderImage> {
    let h = h.max(1);
    let natural = (src.width() as f32 / src.height().max(1) as f32 * h as f32).round() as u32;
    into_render_image(cover_crop_at(src, natural.clamp(1, max_w.max(1)), h, 0.5))
}

/// A cover sheet's picture filling `w` by `h`. Opaque down to `SHEET_COVER_FADE_FROM` of its
/// height, then fading out into the sheet.
pub fn bake_cover_fade(src: &RgbaImage, w: u32, h: u32) -> Arc<RenderImage> {
    use crate::theme::size::SHEET_COVER_FADE_FROM;
    let mut out = cover_crop_at(src, w.max(1), h.max(1), crate::theme::size::SHEET_COVER_FOCUS_Y);
    let h = out.height();
    for y in 0..h {
        let t = (y as f32 + 0.5) / h as f32;
        let a = if t < SHEET_COVER_FADE_FROM { 1.0 } else { ((1.0 - t) / (1.0 - SHEET_COVER_FADE_FROM)).clamp(0.0, 1.0) };
        for x in 0..out.width() {
            let p = out.get_pixel_mut(x, y);
            p.0[3] = (f32::from(p.0[3]) * a).round() as u8;
        }
    }
    into_render_image(out)
}

/// the banner's file and the foot blur in device pixels.
pub fn apple_banner_key(path: &std::path::Path, blur_px: u32) -> SharedString {
    format!("{blur_px}|{}", path.display()).into()
}

/// the logo's file, the banner picture under it and the page tone, which decide whether it keeps its own color.
pub fn apple_logo_key(logo: &std::path::Path, picture: &std::path::Path, page: Srgb) -> SharedString {
    format!("{:06x}|{}|{}", crate::color::to_hex(page), picture.display(), logo.display()).into()
}

/// the art cache's files have no image extension, so the format comes from the bytes.
fn file_pixels(path: &str) -> Option<RgbaImage> {
    image::load_from_memory(&std::fs::read(path).ok()?).ok().map(|i| i.into_rgba8())
}

/// Apple's art `w` wide and `h` tall with its stretched foot, the artist page's banner or the About sheet's picture:
/// the art fills the top `h / FADE_TO` from its center, its last row carries on below, blurred toward its foot and
/// faded evenly into what's under it, as the Mac draws it. the blur grows row by row over the stretched image, so the
/// stretched columns melt rather than showing through a cross-fade.
fn bake_apple_banner(key: &str, w: u32, h: u32) -> Option<Arc<RenderImage>> {
    use crate::theme::size::*;
    let (blur, path) = key.split_once('|')?;
    let blur_px: f32 = blur.parse().ok()?;
    let src = file_pixels(path)?;
    let (w, h) = (w.max(1), h.max(1));
    let sharp = cover_crop_at(&src, w, ((h as f32 / APPLE_BANNER_FADE_TO).round() as u32).clamp(1, h), 0.5);
    drop(src);
    let (w, art_h) = (sharp.width(), sharp.height());
    let h = h.max(art_h);
    let row_of = |y: u32| y.min(art_h - 1);
    let radius = |y: u32| {
        let t = (y as f32 + 0.5) / art_h as f32;
        blur_px * ((t - APPLE_BANNER_FOOT_BLUR_FROM) / (APPLE_BANNER_FOOT_BLUR_FULL - APPLE_BANNER_FOOT_BLUR_FROM)).clamp(0.0, 1.0)
    };
    // the blurred band starts where the blur does, with room above for the widest blur to read from.
    let blur_top = (0..h).find(|y| radius(*y) > 0.0).unwrap_or(h);
    let band_top = blur_top.saturating_sub((blur_px * BANNER_BLUR_REACH).ceil() as u32);
    let levels = BannerBlurLevels::of(&sharp, band_top, h, blur_px);
    let mut out = RgbaImage::new(w, h);
    for y in 0..h {
        let t = (y as f32 + 0.5) / art_h as f32;
        let alpha = (((APPLE_BANNER_FADE_TO - t) / (APPLE_BANNER_FADE_TO - APPLE_BANNER_FADE_FROM)).clamp(0.0, 1.0) * 255.0).round() as u8;
        let r = radius(y);
        for x in 0..w {
            let sharp_px = sharp.get_pixel(x, row_of(y)).0;
            let c = if r > 0.0 { levels.at(x, y, r, sharp_px) } else { [sharp_px[0], sharp_px[1], sharp_px[2]] };
            out.put_pixel(x, y, Rgba([c[0], c[1], c[2], alpha]));
        }
    }
    Some(into_render_image(out))
}

/// how far above the blurred rows the blur reads, in blur radii.
const BANNER_BLUR_REACH: f32 = 3.0;
/// the blurred copies a foot blur picks between: the full radius, then halved this many times.
const BANNER_BLUR_LEVELS: usize = 5;
/// the blurred copies are made at this fraction of the picture's size.
const BANNER_BLUR_SCALE: u32 = 4;

/// the stretched picture from `top` down, blurred at radii halving from the full one, kept small. a row's blur is the
/// two copies around its radius mixed, so nothing of the sharp picture shows once the blur has grown.
struct BannerBlurLevels {
    top: u32,
    /// radius in full-size pixels, image at `1 / BANNER_BLUR_SCALE`, smallest radius first.
    levels: Vec<(f32, Rgba16)>,
    scale: (f32, f32),
}

impl BannerBlurLevels {
    fn of(sharp: &RgbaImage, top: u32, h: u32, blur_px: f32) -> Self {
        let (w, art_h) = (sharp.width(), sharp.height());
        let rows = h.saturating_sub(top).max(1);
        let band = RgbaImage::from_fn(w, rows, |x, y| *sharp.get_pixel(x, (top + y).min(art_h - 1)));
        let (small_w, small_h) = ((w / BANNER_BLUR_SCALE).max(8), (rows / BANNER_BLUR_SCALE).max(8));
        let small = resize_rgba(&band, small_w, small_h, FilterType::Bilinear);
        drop(band);
        let small16: Rgba16 = ImageBuffer::from_fn(small_w, small_h, |x, y| Rgba(small.get_pixel(x, y).0.map(|c| u16::from(c) * 257)));
        let levels = (0..BANNER_BLUR_LEVELS)
            .rev()
            .map(|k| {
                let r = blur_px / (1u32 << k) as f32;
                (r, image::imageops::blur(&small16, (r / BANNER_BLUR_SCALE as f32).max(0.5)))
            })
            .collect();
        Self { top, levels, scale: (small_w as f32 / w as f32, small_h as f32 / rows as f32) }
    }

    /// the color at full-size `(x, y)` blurred by `r`, from the sharp pixel under the smallest copy's radius.
    fn at(&self, x: u32, y: u32, r: f32, sharp: [u8; 4]) -> [u8; 3] {
        let sample = |image: &Rgba16| -> [f32; 3] {
            let fx = ((x as f32 + 0.5) * self.scale.0 - 0.5).clamp(0.0, (image.width() - 1) as f32);
            let fy = ((y.saturating_sub(self.top) as f32 + 0.5) * self.scale.1 - 0.5).clamp(0.0, (image.height() - 1) as f32);
            let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
            let (x1, y1) = ((x0 + 1).min(image.width() - 1), (y0 + 1).min(image.height() - 1));
            let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
            let p = |x, y| image.get_pixel(x, y).0;
            let mut c = [0.0; 3];
            for (k, v) in c.iter_mut().enumerate() {
                let top = f32::from(p(x0, y0)[k]) * (1.0 - ax) + f32::from(p(x1, y0)[k]) * ax;
                let bottom = f32::from(p(x0, y1)[k]) * (1.0 - ax) + f32::from(p(x1, y1)[k]) * ax;
                *v = (top * (1.0 - ay) + bottom * ay) / 257.0;
            }
            c
        };
        let mix = |a: [f32; 3], b: [f32; 3], m: f32| [0, 1, 2].map(|k| a[k] * (1.0 - m) + b[k] * m);
        let (first_r, first) = &self.levels[0];
        let c = if r <= *first_r {
            mix([0, 1, 2].map(|k| f32::from(sharp[k])), sample(first), r / first_r)
        } else {
            let i = self.levels.iter().rposition(|(lr, _)| *lr <= r).unwrap_or(0);
            match self.levels.get(i + 1) {
                Some((next_r, next)) => mix(sample(&self.levels[i].1), sample(next), (r - self.levels[i].0) / (next_r - self.levels[i].0)),
                None => sample(&self.levels[i].1),
            }
        };
        [0, 1, 2].map(|k| c[k].round().clamp(0.0, 255.0) as u8)
    }
}

/// what the page needs to know of a banner's picture.
#[derive(Clone, Copy, Default)]
pub struct BannerRead {
    /// see [`bar_band`].
    pub band: Option<[f32; 4]>,
    /// its lightest part beside the sidebar, which it's mirrored under, and under the top bar's right end, 0 to 1.
    pub side: f32,
    pub top: f32,
}

pub fn read_banner(path: &std::path::Path) -> Option<BannerRead> {
    use crate::theme::size::{APPLE_LIGHT_COLUMNS, APPLE_LIGHT_ROWS, APPLE_LIGHT_SIDE, APPLE_LIGHT_TOP};
    let picture = file_pixels(path.to_str()?)?;
    let small = resize_rgba(&picture, APPLE_LIGHT_COLUMNS, APPLE_LIGHT_ROWS, FilterType::Bilinear);
    let light = |x: u32, y: u32| {
        let [r, g, b, _] = small.get_pixel(x, y).0.map(|c| f32::from(c) / 255.0);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let side = (0..APPLE_LIGHT_SIDE).flat_map(|x| (0..APPLE_LIGHT_ROWS - 1).map(move |y| (x, y))).map(|(x, y)| light(x, y)).fold(0.0, f32::max);
    let top = (APPLE_LIGHT_COLUMNS - APPLE_LIGHT_TOP..APPLE_LIGHT_COLUMNS).map(|x| light(x, 0)).fold(0.0, f32::max);
    Some(BannerRead { band: bar_band(&picture), side, top })
}

/// where a motion frame's art sits inside black bars (x, y, width, height as shares of the frame), as the Mac's
/// `BarBand` reads it: rows, then columns, almost all dark from each edge, the widest bar facing another one. `None`
/// for a frame with no bars, or a photo whose dark backdrop runs off one edge.
fn bar_band(picture: &RgbaImage) -> Option<[f32; 4]> {
    use crate::theme::size::{APPLE_BAR_INK, APPLE_BAR_LEAST, APPLE_BAR_SAMPLE, APPLE_BAR_SHARE};
    let side = APPLE_BAR_SAMPLE as usize;
    let small = resize_rgba(picture, APPLE_BAR_SAMPLE, APPLE_BAR_SAMPLE, FilterType::Bilinear);
    let dark = |x: usize, y: usize| small.get_pixel(x as u32, y as u32).0[..3].iter().all(|c| *c <= APPLE_BAR_INK);
    let least = (side as f32 * APPLE_BAR_SHARE).ceil() as usize;
    let row = |y: usize| (0..side).filter(|x| dark(*x, y)).count() >= least;
    let mut top = 0;
    while top < side && row(top) {
        top += 1;
    }
    if top == side {
        return None;
    }
    let mut bottom = 0;
    while row(side - 1 - bottom) {
        bottom += 1;
    }
    let rows = top..side - bottom;
    let row_least = (rows.len() as f32 * APPLE_BAR_SHARE).ceil() as usize;
    let column = |x: usize| rows.clone().filter(|y| dark(x, *y)).count() >= row_least;
    let mut left = 0;
    while left < side && column(left) {
        left += 1;
    }
    if left == side {
        return None;
    }
    let mut right = 0;
    while column(side - 1 - right) {
        right += 1;
    }
    let unit = 1.0 / side as f32;
    if top.max(bottom).max(left).max(right) as f32 * unit < APPLE_BAR_LEAST {
        return None;
    }
    // a letterbox's widest bar faces another one, where a photo's dark backdrop runs off one edge.
    let faced = if top.max(bottom) >= left.max(right) { top.min(bottom) > 0 } else { left.min(right) > 0 };
    if !faced {
        return None;
    }
    // one sample in from each bar, so the bar's soft edge never shows as a rim.
    let inset = |n: usize| n + usize::from(n > 0);
    let (top, bottom, left, right) = (inset(top), inset(bottom), inset(left), inset(right));
    Some([left as f32 * unit, top as f32 * unit, side.saturating_sub(left + right) as f32 * unit, side.saturating_sub(top + bottom) as f32 * unit])
}

/// the alpha-weighted average color from `from` (a share of the height, top down) to the bottom.
fn average_below(src: &RgbaImage, from: f32) -> Option<Srgb> {
    let small = resize_rgba(src, 64, 64, FilterType::Bilinear);
    let (mut sum, mut weight) = ([0f32; 3], 0f32);
    for (_, y, p) in small.enumerate_pixels() {
        if (y as f32) < from * 64.0 {
            continue;
        }
        let a = f32::from(p.0[3]) / 255.0;
        for k in 0..3 {
            sum[k] += f32::from(p.0[k]) / 255.0 * a;
        }
        weight += a;
    }
    (weight > 0.0).then(|| Srgb { r: sum[0] / weight, g: sum[1] / weight, b: sum[2] / weight })
}

/// Apple's logo at `w` by `h`, in its own color where that reads over the banner's lower part and over the
/// page, else white.
fn bake_apple_logo(key: &str, w: u32, h: u32) -> Option<Arc<RenderImage>> {
    use crate::theme::size::*;
    let mut parts = key.splitn(3, '|');
    let page = Srgb::hex(u32::from_str_radix(parts.next()?, 16).ok()?);
    let picture = parts.next()?;
    let logo = resize_rgba(&file_pixels(parts.next()?)?, w.max(1), h.max(1), FilterType::Lanczos3);
    let ink = average_below(&logo, 0.0)?;
    let below = file_pixels(picture).and_then(|p| average_below(&p, APPLE_LOGO_SAMPLE_FROM)).unwrap_or(page);
    let own = crate::color::contrast(ink, below) >= APPLE_LOGO_CONTRAST_MIN && crate::color::contrast(ink, page) >= APPLE_LOGO_CONTRAST_MIN;
    let mut out = logo;
    if !own {
        for p in out.pixels_mut() {
            p.0 = [255, 255, 255, p.0[3]];
        }
    }
    Some(into_render_image(out))
}

const PAGE_GLOW_SOURCE_PX: u32 = 256;

fn glow_peak(src: &RgbaImage) -> Srgb {
    const SIDE: u32 = 32;
    let cells = crate::theme::size::PAGE_GLOW_CELLS;
    let cell = SIDE / cells;
    let small = resize_rgba(src, SIDE, SIDE, FilterType::Bilinear);
    let mut peak = Srgb { r: 0.0, g: 0.0, b: 0.0 };
    for cy in 0..cells {
        for cx in 0..cells {
            let mut sum = [0.0f32; 3];
            for y in cy * cell..(cy + 1) * cell {
                for x in cx * cell..(cx + 1) * cell {
                    let p = small.get_pixel(x, y).0;
                    for k in 0..3 {
                        sum[k] += f32::from(p[k]);
                    }
                }
            }
            let n = (cell * cell) as f32 * 255.0;
            let patch = Srgb { r: sum[0] / n, g: sum[1] / n, b: sum[2] / n };
            if patch.luminance() > peak.luminance() {
                peak = patch;
            }
        }
    }
    peak
}

/// a photo's field of colors stretched over a page, dithered so it doesn't band.
fn bake_photo_field(field: &navia_core::artwork::PhotoField, w: u32, h: u32) -> Arc<RenderImage> {
    let side = navia_core::artwork::page::FIELD_SIDE;
    let small: Rgba16 = ImageBuffer::from_fn(side, side, |x, y| {
        let [r, g, b] = field.cells[(y * side + x) as usize];
        Rgba([r, g, b, u16::MAX])
    });
    let mut large = resize_rgba16(&small, w.max(1), h.max(1), FilterType::CatmullRom);
    let mut rng = Rng::new();
    let out = RgbaImage::from_fn(large.width(), large.height(), |x, y| {
        let n = rng.tri();
        let p = large.get_pixel_mut(x, y).0;
        let c = |v: u16| (f32::from(v) / 257.0 + n).round().clamp(0.0, 255.0) as u8;
        Rgba([c(p[0]), c(p[1]), c(p[2]), 255])
    });
    into_render_image(out)
}

pub fn bake_page_glow(src: &RgbaImage, w: u32, h: u32) -> Arc<RenderImage> {
    let (w, h) = (w.max(1), h.max(1));
    let brightness = crate::page_tone::PageLegibility::NEUTRAL.glow_brightness(glow_peak(src), Srgb::hex(crate::theme::BG));
    let cover = cover_crop_at(src, w.min(PAGE_GLOW_SOURCE_PX).max(16), h.min(160).max(16), 0.3);
    let small = resize_rgba(&cover, 48, 32, FilterType::Bilinear);
    let small16: Rgba16 = ImageBuffer::from_fn(48, 32, |x, y| {
        let p = small.get_pixel(x, y).0;
        let [r, g, b] = saturate([f32::from(p[0]) / 255.0, f32::from(p[1]) / 255.0, f32::from(p[2]) / 255.0], crate::theme::size::PAGE_GLOW_SATURATION);
        Rgba([r * brightness, g * brightness, b * brightness, 1.0].map(|c: f32| c.clamp(0.0, 1.0)).map(|c| (c * 65535.0) as u16))
    });
    let blurred = image::imageops::blur(&small16, 6.0);
    let large = resize_rgba16(&blurred, w, h, FilterType::CatmullRom);
    let mut rng = Rng::new();
    let mut out = RgbaImage::new(w, h);
    for y in 0..h {
        let t = y as f32 / (h.max(2) - 1) as f32;
        let mask = if t < 0.45 { 1.0 } else { ((1.0 - t) / 0.55).clamp(0.0, 1.0) };
        for x in 0..w {
            let n = rng.tri();
            let p = large.get_pixel(x, y).0;
            let c = |v: u16| (f32::from(v) / 257.0 + n).round().clamp(0.0, 255.0) as u8;
            let alpha = (crate::theme::size::PAGE_GLOW_OPACITY * mask * 255.0 + n * 0.5).round().clamp(0.0, 255.0) as u8;
            out.put_pixel(x, y, Rgba([c(p[0]), c(p[1]), c(p[2]), alpha]));
        }
    }
    into_render_image(out)
}

/// rows the glow is blurred at. it's smooth, so it loses nothing scaled up from there.
const HERO_GLOW_ROWS: u32 = 48;

/// a card's picture blurred over the whole card, dithered so it doesn't band.
pub fn bake_hero_glow(src: &RgbaImage, w: u32, h: u32) -> Arc<RenderImage> {
    use crate::theme::size::{HERO_GLOW_BLUR, HERO_GLOW_OVERSIZE, HERO_GLOW_SATURATION};
    let (w, h) = (w.max(1), h.max(1));
    let across = (HERO_GLOW_ROWS * w / h).max(HERO_GLOW_ROWS / 4);
    let over = |v: u32| (v as f32 * HERO_GLOW_OVERSIZE).round() as u32;
    let art = cover_crop_at(src, over(across), over(HERO_GLOW_ROWS), 0.5);
    // clear parts of a logo mustn't bleed their own color in.
    let deep: Rgba16 = ImageBuffer::from_fn(art.width(), art.height(), |x, y| {
        let [r, g, b, a] = art.get_pixel(x, y).0.map(u32::from);
        Rgba([r * a, g * a, b * a, a * 255].map(|v| (v * 257 / 255) as u16))
    });
    let blurred = image::imageops::blur(&deep, HERO_GLOW_ROWS as f32 * HERO_GLOW_BLUR);
    let card = image::imageops::crop_imm(&blurred, (art.width() - across) / 2, (art.height() - HERO_GLOW_ROWS) / 2, across, HERO_GLOW_ROWS).to_image();
    let large = resize_rgba16(&card, w, h, FilterType::CatmullRom);
    let mut rng = Rng::new();
    into_render_image(RgbaImage::from_fn(w, h, |x, y| {
        let n = rng.tri();
        let [r, g, b, a] = large.get_pixel(x, y).0.map(|v| f32::from(v) / 65535.0);
        let solid = a.max(1.0 / 255.0);
        let [r, g, b] = saturate([r / solid, g / solid, b / solid], HERO_GLOW_SATURATION).map(|c| (c * 255.0 + n).round().clamp(0.0, 255.0) as u8);
        Rgba([r, g, b, (a * 255.0).round() as u8])
    }))
}

/// `src` scaled to cover `w` by `h` and cropped there, centered across and `anchor_y` of the way down (0 the top, 1
/// the bottom), like CSS `object-fit: cover`.
fn cover_crop_at(src: &RgbaImage, w: u32, h: u32, anchor_y: f32) -> RgbaImage {
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let scale = (w as f32 / sw).max(h as f32 / sh);
    let (rw, rh) = ((sw * scale).ceil() as u32, (sh * scale).ceil() as u32);
    let resized = resize_rgba(src, rw, rh, FilterType::Lanczos3);
    let x = (rw - w.min(rw)) / 2;
    let y = (((rh - h.min(rh)) as f32) * anchor_y) as u32;
    image::imageops::crop_imm(&resized, x, y, w, h).to_image()
}

/// Requests served by the worker threads.
pub enum Job {
    Thumb { album_id: SharedString, size: u32 },
    Dock { album_id: SharedString, geometry: DockGeometry },
    Expanded { album_id: SharedString, width: u32, height: u32, blur_px: f32 },
    Tint { album_id: SharedString },
    PlaylistTint { key: SharedString, generation: u64 },
    Bake { kind: BakeKind, id: SharedString, width: u32, height: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum BakeKind {
    /// The artist header's photo, uncropped.
    ArtistArt,
    /// A cover sheet's picture fading out.
    CoverFade,
    PageGlow,
    /// a card's own picture blurred behind it (Discover, Radio).
    HeroGlow,
    PhotoField,
    /// Apple's still artist banner, from a file, keyed by [`apple_banner_key`].
    AppleBanner,
    /// Apple's own picture of the artist at the top of the About sheet, keyed the same way.
    ApplePortrait,
    /// Apple's artist logo, from a file, keyed by [`apple_logo_key`].
    AppleLogo,
    /// a letterboxed motion frame drawn whole, as it is, keyed by its path.
    AppleBannerBand,
}

pub enum ArtEvent {
    /// `placeholder`: the server's no-cover placeholder, kept only until it expires.
    Thumb { album_id: SharedString, size: u32, image: Option<Arc<RenderImage>>, placeholder: bool },
    Dock { album_id: SharedString, bake: Arc<DockBake> },
    Expanded { album_id: SharedString, width: u32, height: u32, image: Arc<RenderImage>, peaks: Arc<PeakGrid> },
    Tint { album_id: SharedString, tint: Option<Srgb>, palette: Vec<Srgb> },
    PlaylistTint { key: SharedString, generation: u64, tint: Option<Srgb> },
    Bake { kind: BakeKind, id: SharedString, width: u32, height: u32, image: Option<Arc<RenderImage>> },
    LyricLayout { key: crate::lyrics::LyricKey, layout: crate::lyrics::LyricLayout },
    LyricLine { key: crate::lyrics::LyricKey, ix: usize, sprite: crate::lyrics::LineSprite },
}

struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    signal: Condvar,
    closed: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct DecodeCache {
    entries: Vec<((SharedString, u32), Arc<RgbaImage>)>,
}

impl DecodeCache {
    const MAX: usize = 2;

    fn get(&self, key: &(SharedString, u32)) -> Option<Arc<RgbaImage>> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    fn put(&mut self, key: (SharedString, u32), img: Arc<RgbaImage>) {
        self.entries.retain(|(k, _)| k != &key);
        if self.entries.len() >= Self::MAX {
            self.entries.remove(0);
        }
        self.entries.push((key, img));
    }
}

/// Prefix for thumbnail ids of an image at a URL, such as a friend's avatar.
pub const AVATAR_PREFIX: &str = "avatar:";

/// Worker pool, serving the newest request first so fast scrolling stays responsive.
pub struct ArtWorkers {
    queue: Arc<Queue>,
}

impl ArtWorkers {
    /// A screenful of thumbnails is about 15, and old requests are for rows already scrolled past.
    const MAX_QUEUED: usize = 96;

    pub fn start(library: Arc<dyn Library>, events: UnboundedSender<ArtEvent>) -> Arc<Self> {
        let queue = Arc::new(Queue { jobs: Mutex::new(VecDeque::new()), signal: Condvar::new(), closed: std::sync::atomic::AtomicBool::new(false) });
        let this = Arc::new(Self { queue: queue.clone() });
        let cache = Arc::new(Mutex::new(DecodeCache::default()));
        for _ in 0..3 {
            let (queue, library, events, cache) = (queue.clone(), library.clone(), events.clone(), cache.clone());
            std::thread::Builder::new()
                .name("navia-art".into())
                .spawn(move || worker_loop(&queue, library, &events, &cache))
                .expect("spawn art worker");
        }
        this
    }

    /// A pool with no threads, used until the library has loaded.
    pub fn idle() -> Arc<Self> {
        Arc::new(Self { queue: Arc::new(Queue { jobs: Mutex::new(VecDeque::new()), signal: Condvar::new(), closed: std::sync::atomic::AtomicBool::new(false) }) })
    }

    /// takes over what was asked for meanwhile, since the idle pool has no threads and those jobs would wait forever.
    pub fn replace_with(&self, library: Arc<dyn Library>, events: UnboundedSender<ArtEvent>) -> Arc<Self> {
        let pending: Vec<Job> = self.queue.jobs.lock().unwrap().drain(..).collect();
        self.close();
        let next = Self::start(library, events);
        next.queue.jobs.lock().unwrap().extend(pending);
        next.queue.signal.notify_all();
        next
    }

    /// Stops the workers and drops what's queued, releasing the library they hold.
    pub fn close(&self) {
        self.queue.closed.store(true, std::sync::atomic::Ordering::Release);
        self.queue.jobs.lock().unwrap().clear();
        self.queue.signal.notify_all();
    }

    /// queues a job, newest first. when full, the oldest thumbnail is dropped and returned so the
    /// caller can forget it and ask again if still needed. other jobs are asked for once, so they stay.
    pub fn request(&self, job: Job) -> Option<Job> {
        let mut jobs = self.queue.jobs.lock().unwrap();
        jobs.push_front(job);
        let dropped = if jobs.len() > Self::MAX_QUEUED { jobs.iter().rposition(|j| matches!(j, Job::Thumb { .. })).and_then(|at| jobs.remove(at)) } else { None };
        drop(jobs);
        self.queue.signal.notify_one();
        dropped
    }
}

fn decode(library: &dyn Library, cache: &Mutex<DecodeCache>, album_id: &SharedString, px: u32) -> Option<Arc<RgbaImage>> {
    let key = (album_id.clone(), navia_core::artwork::cover_step(px));
    if let Some(img) = cache.lock().unwrap().get(&key) {
        return Some(img);
    }
    let img = Arc::new(library_pixels(library, album_id, px)?);
    if !library.artwork_is_placeholder(album_id) {
        cache.lock().unwrap().put(key, img.clone());
    }
    Some(img)
}

const SMALL_SOURCE_PX: u32 = 128;

fn worker_loop(queue: &Queue, library: Arc<dyn Library>, events: &UnboundedSender<ArtEvent>, cache: &Mutex<DecodeCache>) {
    loop {
        let job = {
            let mut jobs = queue.jobs.lock().unwrap();
            loop {
                if queue.closed.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                if let Some(job) = jobs.pop_front() {
                    break job;
                }
                jobs = queue.signal.wait(jobs).unwrap();
            }
        };
        let event = match job {
            Job::Thumb { album_id, size } if album_id.starts_with("pl:") => {
                let image = make_playlist_cover(&*library, &album_id[3..], size);
                let placeholder = library.artwork_is_placeholder(&album_id);
                ArtEvent::Thumb { album_id, size, image, placeholder }
            }
            Job::Thumb { album_id, size } if album_id == LIKED_COVER => {
                let image = liked_cover_pixels().map(|pixels| thumbnail(&pixels, size));
                ArtEvent::Thumb { album_id, size, image, placeholder: false }
            }
            Job::Thumb { album_id, size } if album_id.starts_with("mix:") => {
                let image = make_album_grid(&*library, &album_id[4..], size);
                ArtEvent::Thumb { album_id, size, image, placeholder: false }
            }
            // A Spotify friend's Discord avatar, from its URL.
            Job::Thumb { album_id, size } if album_id.starts_with(AVATAR_PREFIX) => {
                let image = navia_core::lanyard::watch::fetch_image(&album_id[AVATAR_PREFIX.len()..]).and_then(|bytes| image::load_from_memory(&bytes).ok()).map(|i| thumbnail(&i.into_rgba8(), size));
                ArtEvent::Thumb { album_id, size, image, placeholder: false }
            }
            Job::Thumb { album_id, size } if album_id.starts_with("cshadow:") => {
                let image = make_card_shadow(&album_id);
                ArtEvent::Thumb { album_id, size, image, placeholder: false }
            }
            Job::Thumb { album_id, size } if album_id.starts_with("mwash:") => {
                let image = make_mix_wash(&*library, &album_id, size);
                ArtEvent::Thumb { album_id, size, image, placeholder: false }
            }
            Job::Bake { kind: kind @ (BakeKind::AppleBanner | BakeKind::ApplePortrait | BakeKind::AppleLogo | BakeKind::AppleBannerBand), id, width, height } => {
                let image = match kind {
                    BakeKind::AppleBanner | BakeKind::ApplePortrait => bake_apple_banner(&id, width, height),
                    BakeKind::AppleBannerBand => file_pixels(&id).map(|src| into_render_image(cover_crop_at(&src, width.max(1), height.max(1), 0.5))),
                    _ => bake_apple_logo(&id, width, height),
                };
                ArtEvent::Bake { kind, id, width, height, image }
            }
            Job::Bake { kind: BakeKind::PhotoField, id, width, height } => {
                let image = library.photo_field(&id).map(|field| bake_photo_field(&field, width, height));
                ArtEvent::Bake { kind: BakeKind::PhotoField, id, width, height, image }
            }
            Job::Bake { kind, id, width, height } => {
                let size = if matches!(kind, BakeKind::PageGlow | BakeKind::HeroGlow) { PAGE_GLOW_SOURCE_PX } else { width.max(height) };
                let image = bake_source(&*library, &id, width, height, size).map(|img| match kind {
                    BakeKind::ArtistArt => bake_artist_art(&img, width, height),
                    BakeKind::CoverFade => bake_cover_fade(&img, width, height),
                    BakeKind::PageGlow => bake_page_glow(&img, width, height),
                    BakeKind::HeroGlow => bake_hero_glow(&img, width, height),
                    BakeKind::AppleBanner | BakeKind::ApplePortrait | BakeKind::AppleLogo | BakeKind::AppleBannerBand | BakeKind::PhotoField => unreachable!("baked above"),
                });
                ArtEvent::Bake { kind, id, width, height, image }
            }
            Job::Thumb { album_id, size } => {
                let image = library_pixels(library.as_ref(), &album_id, size).map(|i| thumbnail(&i, size));
                let placeholder = library.artwork_is_placeholder(&album_id);
                ArtEvent::Thumb { album_id, size, image, placeholder }
            }
            Job::Tint { album_id } => {
                let src = decode(&*library, cache, &album_id, SMALL_SOURCE_PX).filter(|_| !library.artwork_is_placeholder(&album_id));
                let tint = src.as_ref().map(|src| tint_of(src));
                let palette = src.map(|src| palette(&src)).unwrap_or_default();
                ArtEvent::Tint { album_id, tint, palette }
            }
            Job::PlaylistTint { key, generation } => {
                let tint = playlist_tint(&*library, &key);
                ArtEvent::PlaylistTint { key, generation, tint }
            }
            Job::Dock { album_id, geometry } => {
                let src = decode(&*library, cache, &album_id, geometry.width.max(geometry.art_h)).unwrap_or_else(|| Arc::new(RgbaImage::from_pixel(64, 64, Rgba([0x34, 0x50, 0x6b, 255]))));
                let tint = decode(&*library, cache, &album_id, SMALL_SOURCE_PX).map_or_else(|| tint_of(&src), |small| tint_of(&small));
                let bake = bake_dock(&src, geometry, tint);
                ArtEvent::Dock { album_id, bake: Arc::new(bake) }
            }
            Job::Expanded { album_id, width, height, blur_px } => {
                let src = decode(&*library, cache, &album_id, SMALL_SOURCE_PX).unwrap_or_else(|| Arc::new(RgbaImage::from_pixel(64, 64, Rgba([0x34, 0x50, 0x6b, 255]))));
                let tint = tint_of(&src);
                {
                    let (image, peaks) = bake_expanded(&src, width, height, tint, blur_px);
                    ArtEvent::Expanded { album_id, width, height, image, peaks }
                }
            }
        };
        if events.unbounded_send(event).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_letterboxed_frame_is_a_band_and_a_dark_backdrop_is_not() {
        // bars on all four sides around the art.
        let framed = RgbaImage::from_fn(640, 360, |x, y| if (32..608).contains(&x) && (12..190).contains(&y) { Rgba([120, 90, 80, 255]) } else { Rgba([0, 0, 0, 255]) });
        // a photo dark down its left side and along its top, with nothing facing either.
        let photo = RgbaImage::from_fn(640, 360, |x, y| if x < 120 || y < 60 { Rgba([3, 3, 3, 255]) } else { Rgba([160, 140, 120, 255]) });
        let [x, y, w, h] = bar_band(&framed).expect("a band");
        assert!((x - 0.05).abs() < 0.01 && (y - 12.0 / 360.0).abs() < 0.01, "band at {x}, {y}");
        assert!((w - 0.9).abs() < 0.01 && (h - 178.0 / 360.0).abs() < 0.01, "band size {w} x {h}");
        assert_eq!(bar_band(&photo), None);
    }

    #[test]
    fn a_banners_light_is_read_where_the_sidebar_and_the_buttons_are() {
        let path = std::env::temp_dir().join(format!("navia-banner-{}.png", std::process::id()));
        // white down the left side, dark elsewhere.
        RgbaImage::from_fn(640, 320, |x, _| if x < 160 { Rgba([255, 255, 255, 255]) } else { Rgba([20, 20, 20, 255]) }).save(&path).unwrap();
        let read = read_banner(&path);
        let _ = std::fs::remove_file(&path);
        let read = read.expect("a picture");
        assert!(read.side > 0.95 && read.top < 0.2, "side {} top {}", read.side, read.top);
    }

    #[test]
    fn the_liked_cover_decodes() {
        assert_eq!(liked_cover_pixels().map(|p| p.dimensions()), Some((512, 512)));
    }

    use gpui::SharedString;
    use image::{Rgba, RgbaImage};

    #[test]
    fn collage_cells_repeat_like_the_server() {
        assert_eq!(collage_cells(0), &[] as &[usize]);
        assert_eq!(collage_cells(1), &[0]);
        assert_eq!(collage_cells(2), &[0, 1, 1, 0]);
        assert_eq!(collage_cells(3), &[0, 1, 2, 0]);
        assert_eq!(collage_cells(4), &[0, 1, 2, 3]);
    }

    #[test]
    fn first_distinct_keeps_order_and_stops_at_four() {
        let ids = ["a", "a", "b", "c", "b", "d", "e"].map(SharedString::from);
        assert_eq!(first_distinct(ids), ["a", "b", "c", "d"].map(SharedString::from));
    }

    #[test]
    fn collage_fills_every_pixel() {
        let color = |c| RgbaImage::from_pixel(50, 30, Rgba([c, c, c, 255]));
        let out = collage(&[color(10), color(90), color(170), color(250)], 41);
        assert_eq!(out.dimensions(), (41, 41));
        for (x, y, expect) in [(1, 1, 10), (39, 1, 90), (1, 39, 170), (39, 39, 250)] {
            assert_eq!(out.get_pixel(x, y).0[0], expect);
        }
        assert!(out.pixels().all(|p| p.0[0] != 0x26));
    }

    use super::*;

    #[test]
    fn tint_of_flat_color_keeps_saturation_cap() {
        let img = RgbaImage::from_pixel(32, 32, Rgba([16, 43, 67, 255]));
        let t = tint_of(&img);
        assert!((t.r - 16.0 / 255.0).abs() < 0.02, "{t:?}");
    }
}
