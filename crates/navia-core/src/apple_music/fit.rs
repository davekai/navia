//! where an album's square loop sits inside its 3:4 one, worked out from their first frames, so a change between the two
//! can keep the picture in place. some tall loops add to the square one above and below, most are cut from it at the
//! sides and show it larger, and a few show something else, which has no fit.

use image::{GrayImage, RgbaImage, imageops};
use serde::{Deserialize, Serialize};

/// both drawn equally wide and centered on each other, the tall loop matches the square one once it's drawn at `scale` and
/// moved by `x` and `y`. in thousandths, the moves of the width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TallFit {
    pub scale: i32,
    pub x: i32,
    pub y: i32,
}

/// the width the first frames are compared at, and the one the whole range is searched at before.
pub(crate) const WIDTH: u32 = 160;
const ROUGH: u32 = 40;
/// the correlation from which two pictures count as the same. in 22 albums the same ones gave 0.90 to 1.00, others at most
/// 0.84.
const SAME: f32 = 0.88;
/// the share of the square one that has to lie on the tall one.
const OVERLAP: f32 = 0.6;

struct Gray {
    width: i32,
    height: i32,
    pixels: Vec<f32>,
}

impl Gray {
    fn scaled(image: &GrayImage, width: u32) -> Self {
        let height = (width * image.height()).div_ceil(image.width()).max(1);
        let small = imageops::resize(image, width.max(1), height, imageops::FilterType::Triangle);
        Self { width: small.width() as i32, height: small.height() as i32, pixels: small.into_raw().into_iter().map(f32::from).collect() }
    }

    fn row(&self, y: i32, from: i32, to: i32) -> &[f32] {
        let start = y * self.width;
        &self.pixels[(start + from) as usize..(start + to) as usize]
    }
}

/// how alike the two are where they overlap, centered and the tall one moved by `x`, `y` pixels: 1 for the same picture.
fn likeness(square: &Gray, tall: &Gray, x: i32, y: i32) -> f32 {
    let (left, top) = ((tall.width - square.width) / 2 - x, (tall.height - square.height) / 2 - y);
    let (x0, y0) = ((-left).max(0), (-top).max(0));
    let (x1, y1) = (square.width.min(tall.width - left), square.height.min(tall.height - top));
    let count = ((x1 - x0).max(0) * (y1 - y0).max(0)) as f32;
    if count < OVERLAP * (square.width * square.height) as f32 {
        return -1.0;
    }
    let (mut a, mut b, mut aa, mut bb, mut ab) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for row in y0..y1 {
        for (s, t) in square.row(row, x0, x1).iter().zip(tall.row(row + top, x0 + left, x1 + left)) {
            a += s;
            b += t;
            aa += s * s;
            bb += t * t;
            ab += s * t;
        }
    }
    let (va, vb) = (aa - a * a / count, bb - b * b / count);
    if va * vb > 1.0 { (ab - a * b / count) / (va * vb).sqrt() } else { 0.0 }
}

/// the best of `scales` (in thousandths) and moves, with its likeness.
fn search(square: &GrayImage, tall: &GrayImage, width: u32, scales: impl Iterator<Item = i32>, xs: std::ops::RangeInclusive<i32>, ys: std::ops::RangeInclusive<i32>) -> (f32, TallFit) {
    let small = Gray::scaled(square, width);
    let thousandths = |pixels: i32| pixels * 1000 / width as i32;
    let mut best = (-1.0, TallFit { scale: 1000, x: 0, y: 0 });
    for scale in scales {
        let other = Gray::scaled(tall, (width * scale as u32 + 500) / 1000);
        for y in ys.clone() {
            for x in xs.clone() {
                let alike = likeness(&small, &other, x, y);
                if alike > best.0 {
                    best = (alike, TallFit { scale, x: thousandths(x), y: thousandths(y) });
                }
            }
        }
    }
    best
}

/// `None` when the two show different pictures.
pub(crate) fn find(square: &RgbaImage, tall: &RgbaImage) -> Option<TallFit> {
    let (square, tall) = (imageops::grayscale(square), imageops::grayscale(tall));
    let (_, rough) = search(&square, &tall, ROUGH, (640..=1060).step_by(20), -7..=7, -12..=12);
    let near = |thousandths: i32| {
        let at = thousandths * WIDTH as i32 / 1000;
        at - 4..=at + 4
    };
    let (alike, fit) = search(&square, &tall, WIDTH, (rough.scale - 20..=rough.scale + 20).step_by(5), near(rough.x), near(rough.y));
    (alike >= SAME).then_some(fit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, imageops::crop_imm};

    /// a picture with no repeats: blobs of different sizes and shades.
    fn scene(width: u32, height: u32, seed: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let mut light = 40.0;
            for k in 0..9u32 {
                let (cx, cy) = (((k * 73 + seed * 31) % 97) as f32 / 97.0 * width as f32, ((k * 41 + seed * 17) % 89) as f32 / 89.0 * height as f32);
                let r = (12 + (k * 29 + seed) % 40) as f32;
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                light += (1.0 - d / r).max(0.0) * (60 + k * 20) as f32;
            }
            let v = light.min(255.0) as u8;
            Rgba([v, v, v, 255])
        })
    }

    fn close(fit: Option<TallFit>, scale: i32, x: i32, y: i32) {
        let fit = fit.expect("the same picture");
        assert!((fit.scale - scale).abs() <= 15 && (fit.x - x).abs() <= 15 && (fit.y - y).abs() <= 15, "{fit:?} for {scale} {x} {y}");
    }

    #[test]
    fn a_tall_loop_fits_where_its_square_one_came_from() {
        // the square one is the middle of the tall one.
        let whole = scene(240, 320, 1);
        close(find(&crop_imm(&whole, 0, 40, 240, 240).to_image(), &whole), 1000, 0, 0);
        // the tall one is the middle of the square one, then one cut further left.
        let whole = scene(320, 320, 2);
        close(find(&whole, &crop_imm(&whole, 40, 0, 240, 320).to_image()), 750, 0, 0);
        close(find(&whole, &crop_imm(&whole, 10, 0, 240, 320).to_image()), 750, -94, 0);
        assert_eq!(find(&scene(240, 240, 3), &scene(240, 320, 8)), None, "two different pictures");
    }
}
