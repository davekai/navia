//! the colors a page takes from a picture: a banner's color brought down to where light text reads, and for a photo a
//! small field of its own colors that fills the page.

use image::RgbaImage;
use image::imageops::FilterType;

/// lightness (OKLab) up to here is kept. above it lighter colors crowd toward `LIGHT_CAP`.
const LIGHT_KNEE: f32 = 0.315;
const LIGHT_CAP: f32 = 0.49;

/// the field's cells per side.
pub const FIELD_SIDE: u32 = 32;
/// the blur's deviation as a share of the photo's side.
const FIELD_BLUR: f32 = 0.18;
/// the field's lightness, how much of the photo's own light and dark it keeps, and its range.
const FIELD_LIGHT: f32 = 0.45;
const FIELD_RELIEF: f32 = 0.25;
const FIELD_DARKEST: f32 = 0.40;
const FIELD_LIGHTEST: f32 = 0.48;
/// a strong color counts for more than a weak one, by its strength squared, so black, white and gray take the colors
/// beside them. a photo with no color stronger than this keeps its grays.
const FIELD_GRAY: f32 = 0.02;
/// the photo's color is made this much stronger, up to a limit.
const FIELD_CHROMA: f32 = 1.3;
const FIELD_CHROMA_MAX: f32 = 0.13;
/// near black has no color to speak of, so darker cells are scaled as if this light.
const FIELD_SCALE_FROM: f32 = 0.15;
const GAMUT_STEP: f32 = 0.96;

/// a photo's colors, blurred and evened out in lightness, to stretch over a page.
#[derive(Clone, Debug, PartialEq)]
pub struct PhotoField {
    /// `FIELD_SIDE` rows of as many sRGB colors, 16 bits a channel so the stretched field doesn't band.
    pub cells: Vec<[u16; 3]>,
    /// the field's mean color at its lightest, which text over it is checked against.
    pub color: [u8; 3],
}

impl PhotoField {
    /// the field's mean color as it shows, which large lettering over it is checked against.
    pub fn mean(&self) -> [u8; 3] {
        let sum = self.cells.iter().fold([0u64; 3], |sum, cell| [0, 1, 2].map(|c| sum[c] + u64::from(cell[c])));
        sum.map(|total| (total / self.cells.len().max(1) as u64 / 257) as u8)
    }
}

pub fn page_color(bg: [u8; 3]) -> [u8; 3] {
    let [l, a, b] = to_oklab(bg.map(|c| f32::from(c) / 255.0));
    if l <= LIGHT_KNEE {
        return bg;
    }
    let room = LIGHT_CAP - LIGHT_KNEE;
    let light = LIGHT_CAP - room * (-(l - LIGHT_KNEE) / room).exp();
    fitted([light, a, b]).map(|c| (c * 255.0).round() as u8)
}

/// `None` for an empty picture.
pub fn photo_field(image: &RgbaImage) -> Option<PhotoField> {
    if image.width() == 0 || image.height() == 0 {
        return None;
    }
    let rgb = image::DynamicImage::ImageRgba8(image.clone()).into_rgb32f();
    let small = image::imageops::resize(&rgb, FIELD_SIDE, FIELD_SIDE, FilterType::Triangle);
    let cells = spread(&small.pixels().map(|p| to_oklab(p.0)).collect::<Vec<_>>());
    let mean = cells.iter().map(|c| c[0]).sum::<f32>() / cells.len() as f32;
    let toned: Vec<[f32; 3]> = cells
        .iter()
        .map(|&[l, a, b]| {
            let light = (FIELD_LIGHT + (l - mean) * FIELD_RELIEF).clamp(FIELD_DARKEST, FIELD_LIGHTEST);
            let gain = light / l.max(FIELD_SCALE_FROM) * FIELD_CHROMA;
            let gain = gain.min(FIELD_CHROMA_MAX / a.hypot(b).max(f32::EPSILON));
            [light, a * gain, b * gain]
        })
        .collect();
    let n = toned.len() as f32;
    let lightest = toned.iter().map(|c| c[0]).fold(0.0, f32::max);
    let color = [lightest, toned.iter().map(|c| c[1]).sum::<f32>() / n, toned.iter().map(|c| c[2]).sum::<f32>() / n];
    Some(PhotoField {
        cells: toned.into_iter().map(|c| fitted(c).map(|v| (v * f32::from(u16::MAX)).round() as u16)).collect(),
        color: fitted(color).map(|c| (c * 255.0).round() as u8),
    })
}

/// `cells` blurred, each color counting by its strength.
fn spread(cells: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let side = FIELD_SIDE as usize;
    let reach = 2.0 * (FIELD_BLUR * FIELD_SIDE as f32).powi(2);
    let near: Vec<f32> = (0..side).map(|d| (-((d * d) as f32) / reach).exp()).collect();
    let weighed: Vec<[f32; 4]> = cells
        .iter()
        .map(|&[l, a, b]| {
            let weight = a * a + b * b + FIELD_GRAY * FIELD_GRAY;
            [l * weight, a * weight, b * weight, weight]
        })
        .collect();
    let along = |from: &[[f32; 4]], at: fn(usize, usize, usize) -> usize| -> Vec<[f32; 4]> {
        (0..side * side)
            .map(|i| {
                let (line, place) = (i / side, i % side);
                (0..side).fold([0.0; 4], |sum, other| {
                    let (cell, share) = (from[at(side, line, other)], near[place.abs_diff(other)]);
                    [0, 1, 2, 3].map(|c| sum[c] + cell[c] * share)
                })
            })
            .collect()
    };
    let rows = along(&weighed, |side, line, other| line * side + other);
    let turned = along(&rows, |side, line, other| other * side + line);
    (0..side * side).map(|i| turned[(i % side) * side + i / side]).map(|[l, a, b, weight]| [l / weight, a / weight, b / weight]).collect()
}

pub(super) fn to_oklab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) });
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn to_linear([l, a, b]: [f32; 3]) -> [f32; 3] {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ]
}

/// the sRGB color, its strength lowered until the screen can show it, its lightness and hue kept.
fn fitted([l, mut a, mut b]: [f32; 3]) -> [f32; 3] {
    const SLACK: f32 = 1e-3;
    while a.hypot(b) > SLACK && to_linear([l, a, b]).iter().any(|c| !(-SLACK..=1.0 + SLACK).contains(c)) {
        a *= GAMUT_STEP;
        b *= GAMUT_STEP;
    }
    to_linear([l, a, b]).map(|c| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn cells_of(field: &PhotoField) -> Vec<[f32; 3]> {
        field.cells.iter().map(|c| to_oklab(c.map(|v| f32::from(v) / f32::from(u16::MAX)))).collect()
    }

    #[test]
    fn dark_colors_are_kept_and_light_ones_end_at_a_medium_shade_in_the_same_order() {
        for dark in [[0, 0, 0], [0x18, 0x0b, 0x00], [0x39, 0x06, 0x06], [0x11, 0x12, 0x14]] {
            assert_eq!(page_color(dark), dark);
        }
        let light = |c: [u8; 3]| to_oklab(page_color(c).map(|v| f32::from(v) / 255.0))[0];
        let steps = [[60, 60, 60], [93, 110, 110], [152, 162, 161], [242, 242, 242], [255, 255, 255]].map(light);
        assert!(steps.windows(2).all(|w| w[0] <= w[1] + 1e-3), "{steps:?}");
        assert!(steps[4] < LIGHT_CAP + 0.005 && steps[1] < 0.45, "{steps:?}");
    }

    #[test]
    fn a_photo_fills_the_page_with_its_colors_where_they_are_in_it() {
        let photo = RgbaImage::from_fn(200, 200, |x, _| if x < 100 { Rgba([210, 150, 100, 255]) } else { Rgba([30, 45, 60, 255]) });
        let field = photo_field(&photo).unwrap();
        assert_eq!(field.cells.len(), (FIELD_SIDE * FIELD_SIDE) as usize);
        let row = &cells_of(&field)[..FIELD_SIDE as usize];
        assert!(row[0][2] > 0.03, "warm on the left: {:?}", row[0]);
        assert!(field.mean().iter().zip(field.color).all(|(mean, lightest)| *mean <= lightest), "{:?} {:?}", field.mean(), field.color);
        assert!(row[FIELD_SIDE as usize - 1][2] < 0.0, "cool on the right: {:?}", row[FIELD_SIDE as usize - 1]);
    }

    #[test]
    fn every_photo_lands_in_the_same_lightness_and_a_gray_one_stays_gray() {
        let flat = |c: [u8; 3]| RgbaImage::from_pixel(64, 64, Rgba([c[0], c[1], c[2], 255]));
        let mark_on_black = RgbaImage::from_fn(300, 300, |x, y| if (100..200).contains(&x) && (100..200).contains(&y) { Rgba([230, 120, 20, 255]) } else { Rgba([19, 19, 19, 255]) });
        for photo in [flat([0, 0, 0]), flat([255, 255, 255]), flat([20, 60, 160]), mark_on_black.clone()] {
            let field = photo_field(&photo).unwrap();
            assert!(cells_of(&field).iter().all(|c| (FIELD_DARKEST - 0.01..=FIELD_LIGHTEST + 0.01).contains(&c[0])));
        }
        assert!(cells_of(&photo_field(&flat([128, 128, 128])).unwrap()).iter().all(|c| c[1].hypot(c[2]) < 0.005));
        let field = photo_field(&mark_on_black).unwrap();
        let [r, g, b] = field.color;
        assert!(r > g && g > b && r - b > 60, "a mark on black gives its color, not the black: {r} {g} {b}");
        assert!(cells_of(&field).iter().all(|c| c[2] > 0.03), "and it reaches the page's corners");
    }
}
