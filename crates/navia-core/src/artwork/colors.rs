//! a picture's background and text colors, computed the way the Apple Music catalog computes `bgColor` and
//! `textColor1`–`4`: the picture drawn at 22 x 22, its inner 20 x 20 grouped into colors (the left and top edges count
//! more), the most common color the background unless a close rival stands out more from mid gray, and text colors
//! picked from the picture to read on it.

use image::RgbaImage;
use serde::{Deserialize, Serialize};

/// the background and four text colors, sRGB in the picture's own color space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtColors {
    pub bg: [u8; 3],
    /// primary, secondary, then each of them mixed a fifth of the way toward the background.
    pub text: [[u8; 3]; 4],
}

/// the colors are read from a copy this long on its longest side or more: the size they were matched at.
pub const SOURCE_SIDE: u32 = 600;

type Rgb = [f64; 3];

const GRID: usize = 22;
const INNER: usize = GRID - 2;
const SAMPLES: usize = INNER * INNER;
/// block sizes tried, largest first: the picture is averaged in blocks while `GRID` of them still fit across.
const BLOCKS: [usize; 4] = [8, 4, 2, 1];
/// the tent filter's reach, in steps of the output grid.
const TENT_RADIUS: f64 = 0.85;
const LEVELS: f64 = 255.0;

/// the analyzer's constants are single-precision literals used in double precision.
const fn single(v: f32) -> f64 {
    v as f64
}

/// luminance at or above this is light.
const LIGHT: f64 = single(0.18);
const MID_GRAY: f64 = single(0.23);
/// the contrast ratio's flare term.
const FLARE: f64 = single(0.05);
/// the background's least contrast against mid gray before a rival or a darker, richer version is tried.
const BG_MIN: f64 = single(1.3);
/// hue, saturation and value closeness for grouping pixels, then for merging the groups.
const QUANTIZE: f64 = single(0.08);
const MERGE: f64 = single(0.07);
/// grays and near blacks merge by luminance instead, within this contrast.
const GRAY_SAT: f64 = single(0.05);
const DARK_LUM: f64 = single(0.015);
const LUM_CLOSE: f64 = single(1.66);
/// contrast a primary text color needs, and what any text color needs.
const PRIMARY: f64 = single(4.6);
const ENOUGH: f64 = single(3.1);
/// how far a text color's value is pushed away from the background, then the weaker push tried first for a fallback.
const PUSH: f64 = single(0.45);
const PUSH_FALLBACK: f64 = single(0.2);
const SAT_UP: f64 = single(1.1);
const VAL_DOWN: f64 = single(0.8);
/// a rival background's weight against the first's, as a ratio of the two, and how many colors are considered.
const RIVAL_LOW: f64 = 0.9;
const RIVAL_HIGH: f64 = 1.112;
const RIVALS: usize = 3;
/// the left edge, and the top edge near both corners: a sample's weight there falls by `EDGE_SCALE` per column or row,
/// never below one.
const EDGE_NEAR: f64 = single(4.000_000_1);
const EDGE_FAR: f64 = 15.999_999_940_395_355;
const EDGE_SCALE: f64 = 0.75;
const EDGE_BAND: usize = 4;
const FAR_BAND: usize = 16;
const TEXT_MIX: f64 = single(0.8);
const BG_MIX: f64 = single(0.2);
/// text colors when the picture offers none: near black on light, near white on dark.
const PRIMARY_SHARE: f64 = FLARE;
const PRIMARY_LIGHT_BASE: f64 = single(0.95);
const SECONDARY_SHARE: f64 = single(0.1);
const SECONDARY_LIGHT_BASE: f64 = single(0.9);
const LIN_KNEE: f64 = single(0.039_28);
const LIN_SLOPE: f64 = single(12.92);
const LIN_OFFSET: f64 = single(0.055);
const LIN_SCALE: f64 = single(1.055);
const LIN_GAMMA: f64 = 2.4;
const LUM_WEIGHTS: Rgb = [single(0.2126), single(0.7152), single(0.0722)];

/// the colors for a decoded picture, `None` when it's under 22 pixels on a side.
pub fn art_colors(image: &RgbaImage) -> Option<ArtColors> {
    sample(image).map(|grid| steady(&grid))
}

/// how many slightly different readings of a drawing the colors are taken from.
const READINGS: u32 = 9;

/// the middle answer of the drawing and near copies of it. where two colors are about as common, a level of difference
/// between decoders would otherwise decide between them.
fn steady(grid: &[Rgb]) -> ArtColors {
    middle(&(0..READINGS).map(|reading| analyze(&nudged(grid, reading))).collect::<Vec<_>>())
}

/// the answer whose background is nearest to at least half of them, the first of equals.
fn middle(answers: &[ArtColors]) -> ArtColors {
    let places: Vec<[f32; 3]> = answers.iter().map(|a| super::page::to_oklab(a.bg.map(|c| f32::from(c) / 255.0))).collect();
    let reach = |from: &[f32; 3]| {
        let mut gaps: Vec<f32> = places.iter().map(|to| (0..3).map(|i| (from[i] - to[i]).powi(2)).sum()).collect();
        gaps.sort_by(f32::total_cmp);
        gaps[gaps.len() / 2]
    };
    let reaches: Vec<f32> = places.iter().map(reach).collect();
    let best = (0..answers.len()).min_by(|a, b| reaches[*a].total_cmp(&reaches[*b])).unwrap_or(0);
    answers[best]
}

/// `grid` with each value moved by at most one level, the same way every time. reading 0 is `grid` itself.
fn nudged(grid: &[Rgb], reading: u32) -> Vec<Rgb> {
    if reading == 0 {
        return grid.to_vec();
    }
    // splitmix64.
    let mut state = u64::from(reading);
    let mut step = || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % 3) as f64 - 1.0
    };
    grid.iter().map(|c| c.map(|v| (v + step()).clamp(0.0, LEVELS))).collect()
}

/// the picture drawn at `GRID` x `GRID` as Core Graphics draws a JPEG that small: whole-block means (a scaled JPEG
/// decode), then a tent filter over the block grid, corners aligned, edges clamped. the whole picture is stretched to
/// the square. values are 0 to 255.
pub(crate) fn sample(image: &RgbaImage) -> Option<Vec<Rgb>> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let k = BLOCKS.into_iter().find(|k| width.min(height) / k >= GRID).unwrap_or(1);
    let (bw, bh) = (width / k, height / k);
    // fewer blocks than the grid would leave gaps in the tent's reach.
    if bw < GRID || bh < GRID {
        return None;
    }
    let raw = image.as_raw();
    let mut sums = vec![[0u32; 3]; bw * bh];
    for y in 0..bh * k {
        let row = &raw[y * width * 4..(y * width + bw * k) * 4];
        for (sum, pixels) in sums[(y / k) * bw..(y / k + 1) * bw].iter_mut().zip(row.chunks_exact(k * 4)) {
            for px in pixels.chunks_exact(4) {
                sum[0] += u32::from(px[0]);
                sum[1] += u32::from(px[1]);
                sum[2] += u32::from(px[2]);
            }
        }
    }
    let count = (k * k) as f64;
    let blocks: Vec<Rgb> = sums.into_iter().map(|s| s.map(|c| f64::from(c) / count)).collect();
    let (wy, wx) = (tent(bh), tent(bw));
    let mut rows = vec![[0.0; 3]; GRID * bw];
    for i in 0..GRID {
        for (y, w) in wy[i * bh..(i + 1) * bh].iter().enumerate().filter(|(_, w)| **w != 0.0) {
            for x in 0..bw {
                for c in 0..3 {
                    rows[i * bw + x][c] += w * blocks[y * bw + x][c];
                }
            }
        }
    }
    let mut grid = vec![[0.0; 3]; GRID * GRID];
    for i in 0..GRID {
        for j in 0..GRID {
            let px = &mut grid[i * GRID + j];
            for (x, w) in wx[j * bw..(j + 1) * bw].iter().enumerate().filter(|(_, w)| **w != 0.0) {
                for c in 0..3 {
                    px[c] += w * rows[i * bw + x][c];
                }
            }
            px.iter_mut().for_each(|c| *c = c.round_ties_even().clamp(0.0, LEVELS));
        }
    }
    Some(grid)
}

/// `GRID` rows of weights over `n` source pixels.
fn tent(n: usize) -> Vec<f64> {
    let step = (n - 1) as f64 / (GRID - 1) as f64;
    let reach = TENT_RADIUS * step;
    let pad = reach.ceil() as isize + 2;
    let last = n as isize - 1;
    let mut folded = vec![0.0; GRID * n];
    let mut raw = Vec::new();
    for i in 0..GRID {
        let center = i as f64 * step;
        raw.clear();
        raw.extend((-pad..=last + pad).map(|x| (1.0 - ((x as f64 - center) / reach).abs()).max(0.0)));
        let total: f64 = raw.iter().sum();
        for (j, w) in raw.iter().enumerate() {
            folded[i * n + (j as isize - pad).clamp(0, last) as usize] += w / total;
        }
    }
    folded
}

#[derive(Clone, Copy)]
struct Hsvl {
    h: f64,
    s: f64,
    v: f64,
    l: f64,
}

impl Hsvl {
    fn of(c: Rgb) -> Self {
        let [h, s, v] = rgb_to_hsv(c);
        Self { h, s, v, l: luminance(c) }
    }
}

struct Group {
    weight: f64,
    rgb: Rgb,
    hsvl: Hsvl,
    /// the luminance of its color read back from hsv, which the gray rule compares.
    gray_lum: f64,
}

/// the colors for a `GRID` x `GRID` drawing with values 0 to 255.
pub(crate) fn analyze(grid: &[Rgb]) -> ArtColors {
    let pixels: Vec<Hsvl> = (1..=INNER).flat_map(|y| (1..=INNER).map(move |x| y * GRID + x)).map(|i| Hsvl::of(grid[i].map(|c| c / LEVELS))).collect();
    let average = compensated_sum(pixels.iter().map(|p| p.l)) / SAMPLES as f64;

    // greedy groups in scan order, each seed weighing what it gathered.
    let mut seen = [false; SAMPLES];
    let mut seeds = Vec::new();
    for i in 0..SAMPLES {
        if seen[i] {
            continue;
        }
        seen[i] = true;
        let mut total = edge_weight(i);
        for j in i + 1..SAMPLES {
            if !seen[j] && close(&pixels[i], &pixels[j], QUANTIZE) {
                total += edge_weight(j);
                seen[j] = true;
            }
        }
        seeds.push((i, total));
    }

    let mut groups: Vec<Group> = Vec::new();
    for (i, weight) in seeds {
        let p = pixels[i];
        let rgb = hsv_to_rgb(p.h, p.s, p.v);
        let hsvl = Hsvl::of(rgb);
        let gray_lum = luminance(hsv_to_rgb(hsvl.h, hsvl.s, hsvl.v));
        match groups.iter_mut().find(|g| merges(&hsvl, gray_lum, &g.hsvl, g.gray_lum)) {
            Some(g) => g.weight += weight,
            None => groups.push(Group { weight, rgb, hsvl, gray_lum }),
        }
    }
    groups.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    let n = groups.len();

    let mut bg = groups[0].rgb;
    let mut best = mid_contrast(bg);
    if best < BG_MIN {
        for rival in &groups[1..n.min(RIVALS)] {
            let ratio = groups[0].weight / rival.weight;
            if ratio <= RIVAL_LOW || ratio >= RIVAL_HIGH {
                break;
            }
            let r = mid_contrast(rival.rgb);
            if r > best {
                bg = rival.rgb;
                best = r;
            }
        }
    }
    if mid_contrast(bg) < BG_MIN {
        let [h, s, v] = rgb_to_hsv(bg);
        bg = if average.min(luminance(bg)) >= LIGHT { hsv_to_rgb(h, s, v) } else { hsv_to_rgb(h, s * SAT_UP, v * VAL_DOWN) };
    }

    let bg_l = luminance(bg);
    let light = bg_l >= LIGHT;
    let across = |c: Rgb| (luminance(c) >= LIGHT) != light;
    let enough = |c: Rgb| across(c) && contrast(luminance(c), bg_l) >= ENOUGH;
    let push = |c: Rgb, amount: f64| {
        let [h, s, v] = rgb_to_hsv(c);
        hsv_to_rgb(h, s, if light { amount * v } else { 1.0 - amount * (1.0 - v) })
    };
    let (mut primary, mut secondary) = (None, None);
    if n > 1 {
        let first = contrast(luminance(groups[1].rgb), bg_l);
        let (mut top, mut second, mut i_top, mut i_second) = (first, first, 1, 1);
        let mut found = None;
        for (k, g) in groups.iter().enumerate() {
            let lk = luminance(g.rgb);
            let r = contrast(lk, bg_l);
            if found.is_none() && (lk >= LIGHT) != light && r >= PRIMARY {
                primary = Some(push(g.rgb, PUSH));
                found = Some(k);
            }
            if r <= second {
            } else if r <= top {
                (second, i_second) = (r, k);
            } else {
                (second, i_second) = (top, i_top);
                (top, i_top) = (r, k);
            }
        }
        match found {
            Some(k) => secondary = groups[k + 1..].iter().find(|g| enough(g.rgb)).map(|g| push(g.rgb, PUSH)),
            None => {
                let t = push(groups[i_top].rgb, PUSH_FALLBACK);
                primary = enough(t).then(|| push(t, PUSH));
            }
        }
        if secondary.is_none() {
            let t = push(groups[i_second].rgb, PUSH_FALLBACK);
            secondary = enough(t).then(|| push(t, PUSH));
        }
    }
    let mut primary = primary.filter(|c| across(*c)).unwrap_or_else(|| if light { bg.map(|c| c * PRIMARY_SHARE) } else { bg.map(|c| PRIMARY_LIGHT_BASE + PRIMARY_SHARE * c) });
    let mut secondary = secondary.filter(|c| across(*c)).unwrap_or_else(|| if light { bg.map(|c| c * SECONDARY_SHARE) } else { bg.map(|c| SECONDARY_LIGHT_BASE + SECONDARY_SHARE * c) });
    if contrast(luminance(secondary), bg_l) > contrast(luminance(primary), bg_l) {
        std::mem::swap(&mut primary, &mut secondary);
    }
    let toward_bg = |c: Rgb| [0, 1, 2].map(|i| TEXT_MIX * c[i] + BG_MIX * bg[i]);
    ArtColors { bg: levels(bg), text: [levels(primary), levels(secondary), levels(toward_bg(primary)), levels(toward_bg(secondary))] }
}

/// 8-bit levels by truncation, as the catalog writes its hex.
fn levels(c: Rgb) -> [u8; 3] {
    c.map(|v| (v.clamp(0.0, 1.0) * LEVELS).floor() as u8)
}

/// a float sum with Neumaier's compensation, which the reference implementation's sum uses.
fn compensated_sum(values: impl Iterator<Item = f64>) -> f64 {
    let (mut sum, mut lost) = (0.0f64, 0.0f64);
    for x in values {
        let t = sum + x;
        lost += if sum.abs() >= x.abs() { (sum - t) + x } else { (x - t) + sum };
        sum = t;
    }
    if lost != 0.0 && lost.is_finite() { sum + lost } else { sum }
}

fn edge_weight(i: usize) -> f64 {
    let (x, y) = (i % INNER, i / INNER);
    let near = |d: usize| (EDGE_NEAR - d as f64).max(1.0) * EDGE_SCALE;
    let far = |d: usize| (EDGE_FAR - d as f64).max(1.0) * EDGE_SCALE;
    let w = match (x <= EDGE_BAND, x >= FAR_BAND, y <= EDGE_BAND) {
        (true, _, true) => near(x).max(near(y)),
        (true, _, false) => near(x),
        (_, true, true) => far(x).max(near(y)),
        (_, true, false) => far(x),
        _ => 1.0,
    };
    w.max(1.0)
}

fn close(a: &Hsvl, b: &Hsvl, gap: f64) -> bool {
    if (a.s - b.s).abs() > gap || (a.v - b.v).abs() > gap {
        return false;
    }
    if (a.h - b.h).abs() <= gap {
        return true;
    }
    let wrap = |h: f64| if h < gap { h + 1.0 } else { h };
    (wrap(a.h) - wrap(b.h)).abs() <= gap
}

/// grays and near blacks merge when their luminance is close, other colors by hue, saturation and value.
fn merges(a: &Hsvl, a_lum: f64, b: &Hsvl, b_lum: f64) -> bool {
    let gray = (a.s < GRAY_SAT && b.s < GRAY_SAT) || (a.l < DARK_LUM && b.l < DARK_LUM);
    (gray && contrast(a_lum, b_lum) <= LUM_CLOSE) || close(a, b, MERGE)
}

fn mid_contrast(c: Rgb) -> f64 {
    let l = luminance(c);
    if l > LIGHT { (l + FLARE) / MID_GRAY } else { MID_GRAY / (l + FLARE) }
}

fn contrast(a: f64, b: f64) -> f64 {
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    (hi + FLARE) / (lo + FLARE)
}

fn luminance(c: Rgb) -> f64 {
    let lin = |c: f64| if c <= LIN_KNEE { c / LIN_SLOPE } else { ((c + LIN_OFFSET) / LIN_SCALE).powf(LIN_GAMMA) };
    (LUM_WEIGHTS[0] * lin(c[0]) + LUM_WEIGHTS[1] * lin(c[1]) + LUM_WEIGHTS[2] * lin(c[2])).clamp(0.0, 1.0)
}

fn rgb_to_hsv(c: Rgb) -> Rgb {
    let [r, g, b] = c.map(|v| v.clamp(0.0, 1.0));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max == 0.0 {
        return [0.0; 3];
    }
    let d = max - min;
    let s = d / max;
    if s == 0.0 {
        return [0.0, 0.0, max.min(1.0)];
    }
    let (rc, gc, bc) = if d != 0.0 { ((max - r) / d, (max - g) / d, (max - b) / d) } else { (0.0, 0.0, 0.0) };
    let sector = if r == max {
        bc - gc
    } else if g == max {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    let mut h = sector / 6.0;
    if h < 0.0 {
        h += 1.0;
    }
    [h.min(1.0), s.min(1.0), max.min(1.0)]
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> Rgb {
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    if s == 0.0 {
        return [v; 3];
    }
    let h = h.clamp(0.0, 1.0) * 6.0;
    let i = h as usize;
    let f = h - i as f64;
    let p = v - s * v;
    let t = (p + s * v * f).min(1.0);
    let q = (v - s * v * f).min(1.0);
    let p = p.min(1.0);
    let mid = if i % 2 == 0 { t } else { q };
    match i {
        0 => [v, mid, p],
        1 => [mid, v, p],
        2 => [p, v, mid],
        3 => [p, mid, v],
        4 => [mid, p, v],
        5 => [v, p, mid],
        _ => [p; 3],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb as Px;

    fn hex(c: [u8; 3]) -> String {
        format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    }

    fn hexes(colors: ArtColors) -> Vec<String> {
        std::iter::once(colors.bg).chain(colors.text).map(hex).collect()
    }

    fn picture(width: u32, height: u32, f: impl Fn(u32, u32) -> [u32; 3]) -> RgbaImage {
        let rgb = image::ImageBuffer::from_fn(width, height, |x, y| Px(f(x, y).map(|c| c as u8)));
        image::DynamicImage::ImageRgb8(rgb).into_rgba8()
    }

    /// the reference implementation's answers for the same pictures through its 22 x 22 drawing, which
    /// takes one reading.
    #[test]
    fn pictures_get_the_reference_colors() {
        let cases: [(&str, RgbaImage, [&str; 5]); 6] = [
            ("split", picture(600, 600, |x, y| if (400..460).contains(&y) { [20, 20, 24] } else if x < 330 { [178, 34, 52] } else { [238, 229, 206] }), ["b22133", "fce0cc", "fce0cc", "edbaad", "edbaad"]),
            (
                "banner",
                picture(600, 300, |x, y| if (250..350).contains(&x) && (100..200).contains(&y) { [250, 240, 120] } else { [10 + x * 60 / 600, 30 + y * 120 / 300, 90 + (x + y) * 100 / 900] }),
                ["0c255f", "fcf279", "e4e68c", "ccc974", "b9bf83"],
            ),
            ("gray", picture(600, 600, |x, y| if x % 50 < 5 { [200, 200, 205] } else if x + y < 300 { [40, 40, 44] } else { [128; 3] }), ["7b7b7c", "040404", "040404", "1b1b1c", "1b1b1c"]),
            ("halves", picture(600, 600, |_, y| if y < 300 { [60, 90, 160] } else { [200, 120, 60] }), ["3c59a0", "f5f6fa", "ebeef5", "d0d7e8", "c8d0e4"]),
            ("white", picture(600, 600, |_, _| [245; 3]), ["f5f5f5", "0c0c0c", "181818", "3a3a3a", "444444"]),
            ("dark", picture(600, 600, |_, _| [12, 10, 14]), ["0c0a0e", "f2f2f2", "e6e6e6", "c4c4c5", "bababb"]),
        ];
        for (name, image, want) in cases {
            assert_eq!(hexes(analyze(&sample(&image).unwrap())), want, "{name}");
        }
    }

    #[test]
    fn a_stray_reading_never_decides_the_color() {
        let answer = |bg: [u8; 3]| ArtColors { bg, text: [[255; 3]; 4] };
        let (road, bus) = ([112, 104, 100], [161, 28, 23]);
        let near = |by: u8| answer(road.map(|c| c + by));
        let picked = middle(&[answer(bus), near(0), near(1), answer(bus), near(2), near(1), answer(bus), near(0), near(1)]).bg;
        assert!((road[0]..=road[0] + 1).contains(&picked[0]), "{picked:?}");
        assert_eq!(middle(&[near(0), near(0)]).bg, road);
    }

    #[test]
    fn readings_are_the_same_every_time_and_at_most_a_level_apart() {
        let grid = vec![[0.0, 128.0, 255.0]; GRID * GRID];
        assert_eq!(nudged(&grid, 0), grid);
        let moved = nudged(&grid, 3);
        assert_eq!(moved, nudged(&grid, 3));
        assert!(moved != grid && moved != nudged(&grid, 4));
        assert!(moved.iter().flatten().zip(grid.iter().flatten()).all(|(a, b)| (a - b).abs() <= 1.0 && (0.0..=LEVELS).contains(a)));
    }
}
