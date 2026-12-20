//! text, order and display rules both apps share, so the Mac uses the core's copy.

use navia_core::library::{SongColumn, SongOrder};

use crate::{NaviaCore, SongOrderBy};

/// the folded form a page's search box matches against: case, accents and letter variants folded.
#[uniffi::export]
pub fn normalize_text(text: String) -> String {
    navia_core::library::text::normalize(&text)
}

/// [`normalize_text`] for a whole list at once.
#[uniffi::export]
pub fn normalize_texts(texts: Vec<String>) -> Vec<String> {
    texts.iter().map(|t| navia_core::library::text::normalize(t)).collect()
}

/// Navidrome compares usernames without regard to case.
#[uniffi::export]
pub fn same_user(a: String, b: String) -> bool {
    navia_core::client::same_user(&a, &b)
}

/// whether the core lists this order largest or newest first.
#[uniffi::export]
pub fn song_order_descending(order: SongOrderBy) -> bool {
    SongOrder::from(order).descending()
}

#[derive(uniffi::Enum)]
pub enum SongColumnBy {
    Title,
    Artist,
    Album,
    Genre,
    Year,
    Duration,
    Added,
    Plays,
}

impl From<SongColumnBy> for SongColumn {
    fn from(c: SongColumnBy) -> Self {
        match c {
            SongColumnBy::Title => SongColumn::Title,
            SongColumnBy::Artist => SongColumn::Artist,
            SongColumnBy::Album => SongColumn::Album,
            SongColumnBy::Genre => SongColumn::Genre,
            SongColumnBy::Year => SongColumn::Year,
            SongColumnBy::Duration => SongColumn::Duration,
            SongColumnBy::Added => SongColumn::Added,
            SongColumnBy::Plays => SongColumn::Plays,
        }
    }
}

#[uniffi::export]
impl NaviaCore {
    /// the places of `ids` sorted by a table column. ties keep the order given, songs the library
    /// doesn't have stay at the end.
    pub fn sort_song_ids(&self, ids: Vec<String>, column: SongColumnBy, ascending: bool) -> Vec<u32> {
        self.db.sort_song_ids(&ids, column.into(), ascending).unwrap_or_else(|_| (0..ids.len()).collect()).into_iter().map(|p| p as u32).collect()
    }
}

/// whether lyric lines read right to left: each by its first letter, a line without one like its neighbors.
#[uniffi::export]
pub fn lyric_line_directions(texts: Vec<String>) -> Vec<bool> {
    navia_core::lyrics::line_directions(texts.iter().map(String::as_str))
}

/// a cover's tint as hex, from a square of premultiplied pixels (`navia_core::artwork::dominant_tint`).
#[uniffi::export]
pub fn cover_tint_hex(premultiplied_rgba: Vec<u8>, side: u32) -> String {
    let [r, g, b] = navia_core::artwork::from_premultiplied(&premultiplied_rgba, side).map_or([0, 0, 0], |image| navia_core::artwork::dominant_tint(&image));
    format!("{r:02x}{g:02x}{b:02x}")
}

/// a cover's distinct strong colors left to right, each as red, green and blue from 0 to 1
/// (`navia_core::artwork::cover_palette`).
#[uniffi::export]
pub fn cover_palette_colors(premultiplied_rgba: Vec<u8>, side: u32) -> Vec<Vec<f64>> {
    let Some(image) = navia_core::artwork::from_premultiplied(&premultiplied_rgba, side) else { return Vec::new() };
    navia_core::artwork::cover_palette(&image).into_iter().map(|c| c.iter().map(|v| f64::from(*v) / 255.0).collect()).collect()
}

/// how popular a song is on Deezer as a whole (`navia_core::album_heat::HeatLevel`).
#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeatLevelRow {
    LittleKnown,
    LessPopular,
    FairlyPopular,
    Popular,
    VeryPopular,
}

/// one song in an album table's Heat column: bars lit, its place (1 the hottest) among `count`, and its level.
#[derive(uniffi::Record)]
pub struct HeatPlace {
    pub lit: u32,
    pub place: u32,
    pub count: u32,
    pub level: HeatLevelRow,
}

#[uniffi::export]
pub fn heat_bars() -> u32 {
    navia_core::album_heat::BARS as u32
}

/// each song's Heat from the table's Deezer ranks (`navia_core::album_heat::HeatScale`).
#[uniffi::export]
pub fn heat_places(ranks: std::collections::HashMap<String, u64>) -> std::collections::HashMap<String, HeatPlace> {
    use navia_core::album_heat::{HeatLevel, HeatScale};
    let songs: Vec<String> = ranks.keys().cloned().collect();
    let scale = HeatScale::new(ranks);
    songs
        .into_iter()
        .filter_map(|id| {
            let lit = scale.lit(&id)?;
            let (place, count, level) = scale.place(&id)?;
            let level = match level {
                HeatLevel::LittleKnown => HeatLevelRow::LittleKnown,
                HeatLevel::LessPopular => HeatLevelRow::LessPopular,
                HeatLevel::FairlyPopular => HeatLevelRow::FairlyPopular,
                HeatLevel::Popular => HeatLevelRow::Popular,
                HeatLevel::VeryPopular => HeatLevelRow::VeryPopular,
            };
            Some((id, HeatPlace { lit: lit as u32, place: place as u32, count: count as u32, level }))
        })
        .collect()
}

/// the app's lyric timing tokens (`navia_core::lyrics::LyricPace`).
#[derive(uniffi::Record, Clone, Copy)]
pub struct LyricPaceRow {
    pub fill_chars_per_s: f32,
    pub line_max_s: f32,
    pub move_lead_s: f32,
    pub overlap_min_s: f32,
    pub gap_min_s: f32,
}

/// where pause rows go: one first when the first line comes late, and after each line the ms its pause starts.
#[derive(uniffi::Record)]
pub struct LyricPausesRow {
    pub leading: bool,
    pub after: Vec<Option<u32>>,
}

#[derive(uniffi::Record)]
pub struct LyricSpan {
    pub from_ms: u32,
    pub to_ms: u32,
}

/// a song's lyric lines as the core's timing rules see them, made once per set of lines.
#[derive(uniffi::Object)]
pub struct LyricTimeline {
    lines: Vec<navia_core::lyrics::LineTiming>,
    pace: navia_core::lyrics::LyricPace,
}

pub(crate) fn core_line(l: crate::LyricLineRow) -> navia_core::lyrics::LyricLine {
    let words = l.words.iter().map(|w| navia_core::lyrics::LyricWord { start: w.start, end: w.end, start_ms: w.start_ms, end_ms: w.end_ms, voice: w.voice }).collect();
    navia_core::lyrics::LyricLine { start_ms: l.start_ms, text: l.text, end_ms: l.end_ms, words, voice: l.voice, layers: l.layers }
}

#[uniffi::export]
impl LyricTimeline {
    #[uniffi::constructor]
    pub fn new(lines: Vec<crate::LyricLineRow>, pace: LyricPaceRow) -> std::sync::Arc<Self> {
        let pace = navia_core::lyrics::LyricPace { fill_chars_per_s: pace.fill_chars_per_s, line_max_s: pace.line_max_s, move_lead_s: pace.move_lead_s, overlap_min_s: pace.overlap_min_s, gap_min_s: pace.gap_min_s };
        std::sync::Arc::new(Self { lines: lines.into_iter().map(|l| navia_core::lyrics::LineTiming::of(&core_line(l))).collect(), pace })
    }

    pub fn shown_line(&self, ms: u32, paced: bool) -> u32 {
        navia_core::lyrics::shown_line(&self.lines, ms, paced, &self.pace) as u32
    }

    pub fn focus_line(&self, shown: u32, ms: u32) -> u32 {
        navia_core::lyrics::focus_line(&self.lines, shown as usize, ms, &self.pace) as u32
    }

    pub fn co_lit_lines(&self, focus: u32, shown: u32, ms: u32) -> Vec<u32> {
        navia_core::lyrics::co_lit_lines(&self.lines, focus as usize, shown as usize, ms).into_iter().map(|i| i as u32).collect()
    }

    pub fn leave_ms(&self, index: u32, paced: bool) -> Option<u32> {
        navia_core::lyrics::leave_ms(&self.lines, index as usize, paced, &self.pace)
    }

    pub fn held_until_ms(&self, index: u32) -> Option<u32> {
        navia_core::lyrics::held_until_ms(&self.lines, index as usize, &self.pace)
    }

    pub fn fill_ms(&self, index: u32, next_ms: u32, paced: bool) -> u32 {
        self.lines.get(index as usize).map_or(0, |l| l.fill_ms(next_ms, paced, &self.pace))
    }

    pub fn pauses(&self, paced: bool) -> LyricPausesRow {
        let (leading, after) = navia_core::lyrics::pauses(&self.lines, paced, &self.pace);
        LyricPausesRow { leading, after }
    }

    /// a pause long enough to get its own row: from its start until the list moves on, in song ms.
    pub fn pause_span(&self, index: u32) -> Option<LyricSpan> {
        navia_core::lyrics::pause_span(&self.lines, index as usize, &self.pace).map(|(from_ms, to_ms)| LyricSpan { from_ms, to_ms })
    }
}

/// a line split into its main words and its bracketed backing vocals, each with its own word timing. none when it has
/// no backing part.
#[derive(uniffi::Record)]
pub struct LyricPartsRow {
    pub main: crate::LyricLineRow,
    pub backing: crate::LyricLineRow,
    pub backing_first: bool,
}

#[uniffi::export]
pub fn lyric_parts(line: crate::LyricLineRow) -> Option<LyricPartsRow> {
    core_line(line).parts().map(|p| LyricPartsRow { main: p.main.into(), backing: p.backing.into(), backing_first: p.backing_first })
}

/// how many letters of the text's last word may roll one by one: 0 when any is joined or combined.
#[uniffi::export]
pub fn lyric_loose_letters(text: String) -> u32 {
    let (start, end) = navia_core::lyrics::last_word(&text);
    navia_core::lyrics::loose_letters(&text, start, end).map_or(0, |l| l.len() as u32)
}

/// the line with its word timing cut to end by `ms`, so its fill is complete then.
#[uniffi::export]
pub fn lyric_filled_by(line: crate::LyricLineRow, ms: u32) -> crate::LyricLineRow {
    core_line(line).filled_by(ms).into()
}

/// one main color of a picture in OKLab, with its share of the pixels.
#[derive(uniffi::Record, Clone)]
pub struct PictureCluster {
    pub l: f64,
    pub a: f64,
    pub b: f64,
    pub share: f64,
}

/// a picture's `k` main colors from its pixels in OKLab, given as l, a, b one after another, largest first
/// (`navia_core::artwork::picture_clusters`).
#[uniffi::export]
pub fn picture_clusters(oklab: Vec<f64>, k: u32) -> Vec<PictureCluster> {
    let px: Vec<[f32; 3]> = oklab.chunks_exact(3).map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect();
    navia_core::artwork::picture_clusters(&px, k as usize).into_iter().map(|(p, share)| PictureCluster { l: f64::from(p[0]), a: f64::from(p[1]), b: f64::from(p[2]), share: f64::from(share) }).collect()
}

/// which of a picture's main colors its vivid color comes from.
#[uniffi::export]
pub fn vivid_cluster(clusters: Vec<PictureCluster>) -> Option<u32> {
    let list: Vec<([f32; 3], f32)> = clusters.iter().map(|c| ([c.l as f32, c.a as f32, c.b as f32], c.share as f32)).collect();
    navia_core::artwork::vivid_cluster(&list).map(|i| i as u32)
}

/// an RFC 3339 timestamp as Unix milliseconds, its offset and fraction read (`navia_core::dates::parse_iso8601_ms`).
#[uniffi::export]
pub fn timestamp_ms(text: String) -> Option<u64> {
    navia_core::dates::parse_iso8601_ms(&text)
}

/// how many items the shared shelves and result lists show (`navia_core::library::home`).
#[derive(uniffi::Record)]
pub struct ShelfCounts {
    pub home_albums: u32,
    pub discover_recent_albums: u32,
    pub search_albums: u32,
}

#[uniffi::export]
pub fn shelf_counts() -> ShelfCounts {
    use navia_core::library::home as h;
    ShelfCounts { home_albums: h::HOME_SHELF_ALBUMS as u32, discover_recent_albums: h::DISCOVER_RECENT_ALBUMS as u32, search_albums: h::SEARCH_ALBUMS_SHOWN as u32 }
}

/// places in `matches` of the songs a search lists (`navia_core::library::home::search_songs_shown`).
#[uniffi::export]
pub fn search_songs_shown(matches: Vec<String>, in_card: Vec<String>, all_results: bool) -> Vec<u32> {
    navia_core::library::home::search_songs_shown(&matches, &in_card, all_results).into_iter().map(|i| i as u32).collect()
}

/// the places of `texts` in name order (`navia_core::library::text::sort_key`): folded, numbers by value, ties in the
/// order given.
#[uniffi::export]
pub fn natural_order(texts: Vec<String>) -> Vec<u32> {
    let keys: Vec<String> = texts.iter().map(|t| navia_core::library::text::sort_key(t)).collect();
    let mut order: Vec<u32> = (0..texts.len() as u32).collect();
    order.sort_by(|a, b| keys[*a as usize].cmp(&keys[*b as usize]));
    order
}
