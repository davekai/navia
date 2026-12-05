
use navia_core::library::roundup::RoundupCard;
use tiny_skia::{BlendMode, Pixmap};

use crate::color::{Srgb, fit_oklch, oklab, picture_clusters, warmed};
use crate::i18n::{fmt_int, tr};
use crate::model::{Library, RoundupPage};
use crate::roundup_export::{Align, Canvas, Labels, WHITE, Weight, cover_image, pixmap};
use crate::roundup_field;
use crate::theme::BASE_SCALE;
use crate::theme::size::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Style {
    #[default]
    Color,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Source {
    #[default]
    Artist,
    Album,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Look {
    #[default]
    Fade,
    Square,
    Tilted,
    Disc,
    Mosaic,
    Poster,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PosterHead {
    #[default]
    Roundup,
    Picture,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lists {
    #[default]
    ArtistsSongs,
    ArtistsAlbums,
    SongsAlbums,
}

impl Style {
    pub const ALL: [Style; 3] = [Style::Color, Style::Light, Style::Dark];
    pub fn name(self) -> &'static str {
        match self {
            Style::Color => tr("Color"),
            Style::Light => tr("Light"),
            Style::Dark => tr("Dark"),
        }
    }
}

impl Look {
    pub const ALL: [Look; 6] = [Look::Fade, Look::Square, Look::Tilted, Look::Disc, Look::Mosaic, Look::Poster];
    pub fn name(self) -> &'static str {
        match self {
            Look::Fade => tr("Fade"),
            Look::Square => tr("Square"),
            Look::Tilted => tr("Tilted"),
            Look::Disc => tr("Disc"),
            Look::Mosaic => tr("Mosaic"),
            Look::Poster => tr("Poster"),
        }
    }
}

impl Lists {
    pub const ALL: [Lists; 3] = [Lists::ArtistsSongs, Lists::ArtistsAlbums, Lists::SongsAlbums];
    pub fn name(self) -> &'static str {
        match self {
            Lists::ArtistsSongs => tr("Artists & Songs"),
            Lists::ArtistsAlbums => tr("Artists & Albums"),
            Lists::SongsAlbums => tr("Songs & Albums"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Choices {
    pub style: Style,
    pub source: Source,
    pub look: Look,
    pub poster_head: PosterHead,
    pub lists: Lists,
}

impl Choices {
    #[cfg(test)]
    pub fn every() -> Vec<Choices> {
        let mut out = vec![Choices::default()];
        for style in Style::ALL {
            for look in Look::ALL {
                for source in [Source::Artist, Source::Album] {
                    let heads: &[PosterHead] = if look == Look::Poster { &[PosterHead::Roundup, PosterHead::Picture] } else { &[PosterHead::Roundup] };
                    for &poster_head in heads {
                        out.push(Choices { style, source, look, poster_head, lists: Lists::SongsAlbums });
                    }
                }
            }
        }
        out
    }
}

#[derive(Clone, Debug)]
pub struct Words {
    pub artists: String,
    pub songs: String,
    pub albums: String,
    pub minutes: String,
    pub genre: String,
}

impl Words {
    pub fn now() -> Self {
        Self { artists: tr("Top Artists").into(), songs: tr("Top Songs").into(), albums: tr("Top Albums").into(), minutes: tr("Minutes Listened").into(), genre: tr("Top Genre").into() }
    }
}

struct SummaryLines {
    first: (String, Vec<String>),
    second: (String, Vec<String>),
    genre: String,
    picture: Option<String>,
    caption: String,
    covers: Vec<Option<String>>,
}

impl SummaryLines {
    fn new(page: &RoundupPage, choices: Choices, words: &Words) -> Self {
        let names = |list: &[crate::model::RoundupItem]| list.iter().take(5).map(|i| i.title.to_string()).collect::<Vec<_>>();
        let artists = (words.artists.clone(), names(&page.top_artists));
        let songs = (words.songs.clone(), names(&page.top_songs));
        let albums = (words.albums.clone(), names(&page.top_albums));
        let chosen = match choices.lists {
            Lists::ArtistsSongs => [artists.clone(), songs.clone()],
            Lists::ArtistsAlbums => [artists.clone(), albums.clone()],
            Lists::SongsAlbums => [songs.clone(), albums.clone()],
        };
        let mut pair: Vec<(String, Vec<String>)> = Vec::new();
        for list in chosen.into_iter().chain([artists.clone(), songs, albums]) {
            if !list.1.is_empty() && !pair.iter().any(|p| p.0 == list.0) && pair.len() < 2 {
                pair.push(list);
            }
        }
        let first = pair.first().cloned().unwrap_or(artists);
        let second = pair.get(1).cloned().unwrap_or_default();
        let album_art: Vec<Option<String>> = page.top_albums.iter().map(|a| a.art.as_ref().map(|s| s.to_string())).collect();
        let lead_album = album_art.first().cloned().flatten();
        let photos: Vec<Option<String>> = page.top_artists.iter().map(|a| a.art.as_ref().map(|s| s.to_string()).or_else(|| lead_album.clone())).collect();
        let by_artist = choices.source == Source::Artist && !photos.is_empty();
        let covers: Vec<Option<String>> = if by_artist { photos } else { album_art }.into_iter().take(4).collect();
        let caption = if by_artist { page.top_artists.first() } else { page.top_albums.first() }.map(|i| i.title.to_string()).unwrap_or_default();
        Self { first, second, genre: page.genres.first().map(|g| g.0.to_string()).unwrap_or_default(), picture: covers.first().cloned().flatten(), caption, covers }
    }
}

fn clusters(image: &image::RgbaImage) -> Vec<(f32, f32, f32)> {
    let small = image::imageops::resize(image, ROUNDUP_COLOR_SIDE, ROUNDUP_COLOR_SIDE, image::imageops::FilterType::Triangle);
    let px: Vec<[f32; 3]> = small.pixels().map(|p| oklab(Srgb { r: f32::from(p[0]) / 255.0, g: f32::from(p[1]) / 255.0, b: f32::from(p[2]) / 255.0 })).collect();
    picture_clusters(&px).into_iter().map(|(p, _)| (p[0], p[1].hypot(p[2]), p[2].atan2(p[1]).to_degrees().rem_euclid(360.0))).collect()
}

fn lifted(c: f32) -> f32 {
    (c * ROUNDUP_COLOR_BOOST).clamp(ROUNDUP_COLOR_CHROMA.0, ROUNDUP_COLOR_CHROMA.1)
}

fn colors(style: Style, found: &[(f32, f32, f32)]) -> ([Srgb; 5], Srgb, f32) {
    let colorful = found.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1));
    let own = (style == Style::Color && found.len() == ROUNDUP_COLOR_K && found.iter().any(|c| c.1 > ROUNDUP_COLOR_CHROMA.0 / ROUNDUP_COLOR_BOOST))
        .then(|| std::array::from_fn(|i| fit_oklch(ROUNDUP_COLOR_L[i], lifted(found[i].1), warmed(found[i].2))));
    let field = own.unwrap_or_else(|| roundup_field::flow_colors(colorful.map_or(crate::view_roundup::card_hue(RoundupCard::Summary), |c| warmed(c.2))));
    let (rank, alpha) = match style {
        Style::Light => (field[4], 1.0),
        Style::Color => match colorful {
            Some(c) => (fit_oklch(ROUNDUP_RANK_L, c.1.max(ROUNDUP_COLOR_CHROMA.0), warmed(c.2)), 1.0),
            None => (WHITE, 0.6),
        },
        Style::Dark => (WHITE, 0.6),
    };
    (field, rank, alpha)
}

fn points((rgba, blur, drop): (u32, f32, f32)) -> (u32, f32, f32) {
    (rgba, blur * BASE_SCALE, drop * BASE_SCALE)
}

pub fn render(page: &RoundupPage, labels: &Labels, library: &dyn Library, k: f32) -> Option<Pixmap> {
    let (w, h) = ROUNDUP_EXPORT_POINTS;
    let choices = labels.summary;
    let lines = SummaryLines::new(page, choices, &labels.words);
    let side_px = labels.art_px;
    let load = |key: &Option<String>| cover_image(library, key.as_deref(), side_px);
    let picture_image = load(&lines.picture);
    let found = picture_image.as_ref().map(clusters).unwrap_or_default();
    let (field, rank, rank_alpha) = colors(choices.style, &found);
    let picture = picture_image.as_ref().and_then(pixmap);
    let mut c = Canvas::new((w * k).round() as u32, (h * k).round() as u32, k)?;
    let minutes = fmt_int(page.minutes as i64);
    if choices.look == Look::Poster {
        poster(&mut c, page, labels, &lines, picture.as_ref(), &field, &minutes);
        return Some(c.px);
    }
    let light = choices.style == Style::Light;
    let ink = if light { Srgb::hex(ROUNDUP_FACE_INK) } else { WHITE };
    let ground = match choices.style {
        Style::Color => {
            let image = roundup_field::flow(c.px.width(), c.px.height(), false, &field);
            c.layer(&pixmap(&image)?, None, BlendMode::SourceOver);
            field[0]
        }
        Style::Light | Style::Dark => {
            let ground = Srgb::hex(if light { ROUNDUP_FACE_LIGHT } else { ROUNDUP_FACE_DARK });
            c.px.fill(crate::roundup_export::color(ground, 1.0));
            if choices.look != Look::Fade {
                let tall = ROUNDUP_FACE_HERO_TOP + ROUNDUP_FACE_HERO_H + ROUNDUP_FACE_EDGE;
                let image = roundup_field::flow(c.px.width(), (tall * k).round() as u32, true, &field);
                let mut layer = Pixmap::new(c.px.width(), c.px.height())?;
                layer.draw_pixmap(0, 0, pixmap(&image)?.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
                let mask = c.fade_mask(0.0, tall, &[(0.0, 1.0), (0.62, 1.0), (1.0, 0.0)]);
                c.layer(&layer, mask.as_ref(), BlendMode::SourceOver);
            }
            ground
        }
    };

    let edge = ROUNDUP_FACE_EDGE;
    let (hw, hh, top) = (w - edge * 2.0, ROUNDUP_FACE_HERO_H, ROUNDUP_FACE_HERO_TOP);
    let side = hw.min(hh);
    let shadow = points(if light { ROUNDUP_LIGHT_SHADOW } else { ROUNDUP_ART_SHADOW });
    let mid_x = edge + hw / 2.0;
    match choices.look {
        Look::Square => {
            c.shadow(mid_x - side / 2.0, top, side, side, ROUNDUP_FACE_ART_R, shadow);
            c.art(picture.as_ref(), mid_x - side / 2.0, top, side, side, ROUNDUP_FACE_ART_R, 1.0);
        }
        Look::Tilted => {
            let s = side * 0.9;
            let (x, y) = (mid_x - s / 2.0, top + (hh - s) / 2.0);
            c.turn = Some((ROUNDUP_SONG_TURN, x + s / 2.0, y + s / 2.0));
            c.shadow(x, y, s, s, ROUNDUP_FACE_ART_R, shadow);
            c.art(picture.as_ref(), x, y, s, s, ROUNDUP_FACE_ART_R, 1.0);
            c.turn = None;
        }
        Look::Fade => {
            let mask = c.fade_mask(0.0, w, &[(0.0, 1.0), (0.5, 1.0), (0.92, 0.0)]);
            c.art_masked(picture.as_ref(), 0.0, 0.0, w, w, 0.0, 1.0, mask.as_ref());
        }
        Look::Disc => disc(&mut c, picture.as_ref(), mid_x, top + hh / 2.0, side * 0.94, ground, shadow),
        Look::Mosaic => {
            let g = 12.0;
            let t = (side - g) / 2.0;
            let left = mid_x - side / 2.0;
            for i in 0..4 {
                let key = lines.covers.get(i).cloned().flatten().or_else(|| lines.picture.clone());
                let tile = if key == lines.picture { picture.clone() } else { load(&key).as_ref().and_then(pixmap) };
                let (x, y) = (left + (i % 2) as f32 * (t + g), top + (hh - side) / 2.0 + (i / 2) as f32 * (t + g));
                c.shadow(x, y, t, t, ROUNDUP_FACE_ART_R * 0.7, shadow);
                c.art(tile.as_ref(), x, y, t, t, ROUNDUP_FACE_ART_R * 0.7, 1.0);
            }
        }
        Look::Poster => {}
    }

    c.ink = ink;
    let label_alpha = match choices.style {
        Style::Light => 0.6,
        Style::Color => 0.85,
        Style::Dark => 0.72,
    };
    let col_gap = 36.0;
    let two = !lines.second.1.is_empty();
    let col_w = if two { (hw - col_gap) / 2.0 } else { hw };
    let label_h = ROUNDUP_FACE_LABEL * 1.2;
    let row_h = ROUNDUP_FACE_ROW * 1.2;
    let lists_top = top + hh + 60.0;
    let mut tallest = 0usize;
    for (i, (title, names)) in [&lines.first, &lines.second].into_iter().enumerate() {
        if names.is_empty() && i > 0 {
            continue;
        }
        let x = edge + i as f32 * (col_w + col_gap);
        c.text(title, ROUNDUP_FACE_LABEL, Weight::Semi, label_alpha, x, lists_top, col_w, Align::Left);
        for (r, name) in names.iter().enumerate() {
            let y = lists_top + label_h + 4.0 + 12.0 + r as f32 * (row_h + 12.0);
            let number = fmt_int(r as i64 + 1);
            let number_w = c.width(&number, ROUNDUP_FACE_ROW, Weight::Heavy);
            c.ink = rank;
            c.text(&number, ROUNDUP_FACE_ROW, Weight::Heavy, rank_alpha, x, y, number_w + 1.0, Align::Left);
            c.ink = ink;
            c.text(name, ROUNDUP_FACE_ROW, Weight::Bold, 1.0, x + number_w + 12.0, y, col_w - number_w - 12.0, Align::Left);
        }
        tallest = tallest.max(names.len());
    }
    let lists_h = label_h + 4.0 + tallest as f32 * (12.0 + row_h);
    let stats_top = lists_top + lists_h + 44.0;
    let stat_w = (hw - col_gap) / 2.0;
    let mut stats = vec![(labels.words.minutes.as_str(), minutes.as_str())];
    if !lines.genre.is_empty() {
        stats.push((labels.words.genre.as_str(), lines.genre.as_str()));
    }
    for (i, (title, value)) in stats.into_iter().enumerate() {
        let x = edge + i as f32 * (stat_w + col_gap);
        c.text(title, ROUNDUP_FACE_LABEL, Weight::Semi, label_alpha, x, stats_top, stat_w, Align::Left);
        let size = c.fit(value, ROUNDUP_FACE_STAT, Weight::Heavy, stat_w);
        c.text(value, size, Weight::Heavy, 1.0, x, stats_top + label_h + 6.0, stat_w, Align::Left);
    }

    let foot_h = ROUNDUP_FACE_MARK.max(ROUNDUP_FACE_FOOT * 1.2);
    let mid = h - (edge - 8.0) - foot_h / 2.0;
    let mark_w = c.lockup(edge, mid, ROUNDUP_FACE_MARK, ink, 1.0);
    c.text(&labels.title, ROUNDUP_FACE_FOOT, Weight::Semi, 0.9, w - edge, mid - ROUNDUP_FACE_FOOT * 0.6, hw - mark_w - 24.0, Align::Right);
    Some(c.px)
}

fn disc(c: &mut Canvas, picture: Option<&Pixmap>, cx: f32, cy: f32, s: f32, ground: Srgb, shadow: (u32, f32, f32)) {
    let (x, y, r) = (cx - s / 2.0, cy - s / 2.0, s / 2.0);
    c.shadow(x, y, s, s, r, shadow);
    c.art(picture, x, y, s, s, r, 1.0);
    for i in 1..=16 {
        c.stroke_circle(cx, cy, s * (0.3 + 0.68 * i as f32 / 16.0) / 2.0, 1.0, WHITE, 0.07);
    }
    const SHEEN: [(f32, f32); 5] = [(0.0, 0.0), (0.25, 0.16), (0.5, 0.0), (0.75, 0.12), (1.0, 0.0)];
    let (pw, ph) = (c.px.width(), c.px.height());
    if let Some(mut layer) = Pixmap::new(pw, ph) {
        let k = c.k;
        let (x0, x1) = (((cx - r) * k).floor().max(0.0) as u32, ((cx + r) * k).ceil().min(pw as f32) as u32);
        let (y0, y1) = (((cy - r) * k).floor().max(0.0) as u32, ((cy + r) * k).ceil().min(ph as f32) as u32);
        let data = layer.pixels_mut();
        for py in y0..y1 {
            for px in x0..x1 {
                let (dx, dy) = ((px as f32 + 0.5) / k - cx, (py as f32 + 0.5) / k - cy);
                let d = dx.hypot(dy);
                if d > r {
                    continue;
                }
                let turn = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0);
                let a = SHEEN.windows(2).find(|s| turn <= s[1].0).map_or(0.0, |s| s[0].1 + (s[1].1 - s[0].1) * (turn - s[0].0) / (s[1].0 - s[0].0));
                let edge = (r - d).clamp(0.0, 1.0 / k) * k;
                let v = (a * edge * 255.0).round() as u8;
                data[(py * pw + px) as usize] = tiny_skia::PremultipliedColorU8::from_rgba(v, v, v, v).unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
            }
        }
        c.layer(&layer, None, BlendMode::Screen);
    }
    c.rect(cx - s * 0.035, cy - s * 0.035, s * 0.07, s * 0.07, s * 0.035, crate::roundup_export::color(ground, 1.0));
    c.stroke_circle(cx, cy, s * 0.08, 2.0, WHITE, 0.35);
}

fn poster_lines(c: &Canvas, text: &str, width: f32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        let next = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if c.width(&next, ROUNDUP_POSTER_TITLE, Weight::CondBold) <= width || line.is_empty() || out.len() == 1 {
            line = next;
        } else {
            out.push(std::mem::replace(&mut line, word.to_string()));
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn poster(c: &mut Canvas, page: &RoundupPage, labels: &Labels, lines: &SummaryLines, picture: Option<&Pixmap>, field: &[Srgb; 5], minutes: &str) {
    let (w, h) = ROUNDUP_EXPORT_POINTS;
    let style = labels.summary.style;
    let by_picture = labels.summary.poster_head == PosterHead::Picture;
    let paper = match style {
        Style::Dark => Srgb::hex(ROUNDUP_POSTER_NIGHT),
        Style::Color => WHITE.mix(field[0], 0.7),
        Style::Light => Srgb::hex(ROUNDUP_POSTER_PAPER),
    };
    let ink = if style == Style::Dark { WHITE } else { Srgb::hex(ROUNDUP_FACE_INK) };
    c.px.fill(crate::roundup_export::color(paper, 1.0));
    c.ink = ink;
    let edge = ROUNDUP_POSTER_EDGE;
    let side = w - edge * 2.0;
    c.art(picture, edge, edge, side, side, 0.0, 1.0);

    let heading = if by_picture { &lines.caption } else { &labels.title }.to_uppercase();
    let set = poster_lines(c, &heading, side - if by_picture { 70.0 } else { 0.0 });
    let mut y = edge + side + 30.0;
    for (i, line) in set.iter().enumerate() {
        let size = c.fit(line, ROUNDUP_POSTER_TITLE, Weight::CondBold, side);
        c.text(line, size, Weight::CondBold, 1.0, edge, y, side, Align::Left);
        if by_picture && i == set.len() - 1 {
            let end = edge + c.width(line, size, Weight::CondBold).min(side);
            let base = Canvas::baseline(size, Weight::CondBold, y);
            c.text_on(&page.year.to_string(), ROUNDUP_POSTER_SMALL, Weight::Medium, 0.75, end + 14.0, base, w - end, Align::Left);
        }
        // set line by line: the condensed face's own line gap is too loose for a poster head.
        y += size * 1.2 - ROUNDUP_POSTER_TITLE * 0.2;
    }
    y += ROUNDUP_POSTER_TITLE * 0.2;

    let gap = 36.0;
    let col_w = (side - gap) / 2.0;
    let small_h = ROUNDUP_POSTER_SMALL * 1.2;
    let row_h = ROUNDUP_POSTER_ROW * 1.2;
    let lists_top = y + 26.0;
    let mut tallest = 0usize;
    for (i, (title, names)) in [&lines.first, &lines.second].into_iter().enumerate() {
        if names.is_empty() && i > 0 {
            continue;
        }
        let x = edge + i as f32 * (col_w + gap);
        c.text(&title.to_uppercase(), ROUNDUP_POSTER_SMALL, Weight::CondSemi, 0.55, x, lists_top, col_w, Align::Left);
        for (r, name) in names.iter().enumerate() {
            c.text(&name.to_uppercase(), ROUNDUP_POSTER_ROW, Weight::CondSemi, 1.0, x, lists_top + small_h + 4.0 + 2.0 + r as f32 * (row_h + 2.0), col_w, Align::Left);
        }
        tallest = tallest.max(names.len());
    }
    let stats_top = lists_top + small_h + 4.0 + tallest as f32 * (row_h + 2.0) + 22.0;
    let mut stats = vec![(labels.words.minutes.as_str(), minutes)];
    if !lines.genre.is_empty() {
        stats.push((labels.words.genre.as_str(), lines.genre.as_str()));
    }
    for (i, (title, value)) in stats.into_iter().enumerate() {
        let x = edge + i as f32 * (col_w + gap);
        let base = Canvas::baseline(ROUNDUP_POSTER_ROW, Weight::CondBold, stats_top);
        let title = title.to_uppercase();
        let title_w = c.width(&title, ROUNDUP_POSTER_SMALL, Weight::CondSemi);
        c.text_on(&title, ROUNDUP_POSTER_SMALL, Weight::CondSemi, 0.55, x, base, title_w + 1.0, Align::Left);
        c.text_on(&value.to_uppercase(), ROUNDUP_POSTER_ROW, Weight::CondBold, 1.0, x + title_w + 10.0, base, col_w - title_w - 10.0, Align::Left);
    }

    let foot_h = ROUNDUP_POSTER_MARK.max(small_h);
    let mid = h - edge - foot_h / 2.0;
    let mark_w = c.lockup(edge, mid, ROUNDUP_POSTER_MARK, ink, 1.0);
    if by_picture {
        c.text(&labels.title.to_uppercase(), ROUNDUP_POSTER_SMALL, Weight::CondSemi, 0.8, w - edge, mid - small_h / 2.0, side - mark_w - 20.0, Align::Right);
    }
}
