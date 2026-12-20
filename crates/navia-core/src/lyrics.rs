//! Lyrics cached on disk as small JSON files, so they show at once on replay and offline.
//! Songs without lyrics are remembered for a shorter time, so they aren't asked about on every play.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::capabilities::ServerFeatures;
use crate::client::{Client, CueLine, StructuredLyrics};
use crate::downloads::{DownloadEvent, DownloadManager};
use crate::error::Error;
use crate::library::Library;

/// Plenty for tens of thousands of songs' lyrics.
pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024;
const REFRESH_GAP: Duration = Duration::from_secs(60);
const KEEP_AT_ONCE: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    /// When the line starts, for synced lyrics.
    pub start_ms: Option<u32>,
    pub text: String,
    /// The exact end, when the server's source has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u32>,
    /// Real word or syllable timing from `songLyrics` v2, in order and covering parts of `text`.
    /// Empty when the line has none, and the apps then estimate the fill.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<LyricWord>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub voice: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Option<String>>,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricParts {
    pub main: LyricLine,
    pub backing: LyricLine,
    pub backing_first: bool,
}

/// One timed word or syllable of a line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricWord {
    /// Byte range in the line's `text`, end exclusive, always on character boundaries.
    pub start: u32,
    pub end: u32,
    pub start_ms: u32,
    /// When the word ends. `None` when the source only has starts, and the next start or line end serves.
    pub end_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub voice: u32,
}

pub const EVERY_VOICE: u32 = u32::MAX;

impl LyricLine {
    pub fn plain(start_ms: Option<u32>, text: impl Into<String>) -> Self {
        Self { start_ms, text: text.into(), end_ms: None, words: Vec::new(), voice: 0, layers: Vec::new() }
    }

    /// How much of the line is sung at `ms`, as a fraction of its characters from 0 to 1.
    /// `None` without word timing. Inside a word the fill moves evenly, and between words it waits.
    pub fn sung_fraction(&self, ms: u32) -> Option<f32> {
        let first = self.words.first()?;
        let total = self.text.chars().count().max(1) as f32;
        let chars_to = |byte: u32| self.text.get(..byte as usize).map_or(0, |s| s.chars().count()) as f32;
        if ms < first.start_ms {
            return Some(chars_to(first.start) / total);
        }
        for (i, w) in self.words.iter().enumerate() {
            if ms < w.start_ms {
                return Some(chars_to(w.start) / total);
            }
            let end_ms = w.end_ms.or_else(|| self.words.get(i + 1).map(|n| n.start_ms)).or(self.end_ms).unwrap_or(w.start_ms);
            if ms < end_ms {
                let t = (ms - w.start_ms) as f32 / (end_ms - w.start_ms).max(1) as f32;
                let (a, b) = (chars_to(w.start), chars_to(w.end));
                return Some((a + t * (b - a)) / total);
            }
        }
        // Anything after the last word, such as punctuation, counts as sung.
        Some(1.0)
    }

    pub fn parts(&self) -> Option<LyricParts> {
        #[derive(Clone, Copy, PartialEq)]
        enum Side {
            Main,
            Backing,
        }
        let mut place: Vec<Option<(Side, u32)>> = vec![None; self.text.len() + 1];
        let (mut main, mut backing) = (String::new(), String::new());
        let (mut main_gap, mut backing_gap) = (false, false);
        let mut depth = 0u32;
        for (at, c) in self.text.char_indices() {
            match c {
                '(' => {
                    depth += 1;
                    if depth == 1 {
                        backing_gap = true;
                        continue;
                    }
                }
                ')' => {
                    if depth == 0 {
                        return None;
                    }
                    depth -= 1;
                    if depth == 0 {
                        continue;
                    }
                }
                _ => {}
            }
            let (side, out, gap) = if depth > 0 { (Side::Backing, &mut backing, &mut backing_gap) } else { (Side::Main, &mut main, &mut main_gap) };
            if c.is_whitespace() {
                *gap = true;
                continue;
            }
            if std::mem::take(gap) && !out.is_empty() {
                out.push(' ');
            }
            place[at] = Some((side, out.len() as u32));
            out.push(c);
        }
        if depth > 0 || backing.is_empty() {
            return None;
        }
        let [main, backing] = [Side::Main, Side::Backing].map(|side| {
            let text = if side == Side::Main { main.clone() } else { backing.clone() };
            let mut words: Vec<LyricWord> = Vec::new();
            for w in &self.words {
                let landed = self.text.char_indices().filter(|(at, _)| (w.start as usize..w.end as usize).contains(at)).filter_map(|(at, c)| place[at].filter(|p| p.0 == side).map(|p| (p.1, p.1 + c.len_utf8() as u32)));
                let Some((start, end)) = landed.fold(None, |acc: Option<(u32, u32)>, (a, b)| Some(acc.map_or((a, b), |(s, e)| (s.min(a), e.max(b))))) else { continue };
                if words.last().is_none_or(|l| l.end <= start) {
                    words.push(LyricWord { start, end, ..w.clone() });
                }
            }
            let main = side == Side::Main;
            LyricLine {
                start_ms: self.start_ms,
                text,
                end_ms: self.end_ms,
                words,
                voice: self.voice,
                layers: if main { self.layers.clone() } else { Vec::new() },
            }
        });
        Some(LyricParts { main, backing, backing_first: self.text.trim_start().starts_with('(') })
    }

    /// the line with its timing cut to end by `ms`, so the fill is complete then. a held last
    /// word's own timing can run past the time its line stops being current.
    pub fn filled_by(&self, ms: u32) -> Self {
        let mut line = self.clone();
        for (i, w) in line.words.iter_mut().enumerate() {
            let end = w.end_ms.or_else(|| self.words.get(i + 1).map(|n| n.start_ms)).or(self.end_ms).unwrap_or(w.start_ms);
            w.start_ms = w.start_ms.min(ms);
            w.end_ms = Some(end.min(ms));
        }
        line.end_ms = self.end_ms.map(|e| e.min(ms));
        line
    }
}

/// the app's lyric timing tokens the line rules read, in seconds and characters a second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LyricPace {
    /// how fast a line without word timing fills, in characters a second.
    pub fill_chars_per_s: f32,
    /// the longest such a fill takes.
    pub line_max_s: f32,
    /// the next line takes over this long before it starts.
    pub move_lead_s: f32,
    /// a last word sung this far into the next line keeps its line in focus.
    pub overlap_min_s: f32,
    /// a silence this long gets a gap row.
    pub gap_min_s: f32,
}

fn ms_of(seconds: f32) -> u32 {
    (seconds * 1000.0).round().max(0.0) as u32
}

/// one lyric line as the timing rules see it, whatever an app's line looks like.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineTiming {
    pub start_ms: u32,
    pub end_ms: Option<u32>,
    /// every timed word's start and end, backing vocals included.
    pub words: Vec<(u32, Option<u32>)>,
    /// no words to show, a pause.
    pub blank: bool,
    /// characters a paced fill counts: the main words, else the backing ones.
    pub chars: usize,
}

impl LineTiming {
    pub fn of(line: &LyricLine) -> Self {
        let chars = line.parts().map_or_else(|| line.text.chars().count(), |p| if p.main.text.is_empty() { p.backing.text.chars().count() } else { p.main.text.chars().count() });
        Self { start_ms: line.start_ms.unwrap_or(0), end_ms: line.end_ms, words: line.words.iter().map(|w| (w.start_ms, w.end_ms)).collect(), blank: line.text.trim().is_empty(), chars }
    }

    /// a pause row at `start_ms`.
    pub fn gap(start_ms: u32) -> Self {
        Self { start_ms, blank: true, ..Default::default() }
    }

    /// when the last of its words is sung out: the latest word end, or start without one.
    pub fn last_word_end_ms(&self) -> Option<u32> {
        self.words.iter().map(|&(start, end)| end.unwrap_or(start).max(start)).max()
    }

    /// when the line's singing ends: its own end or its last word's, whichever is later. none when its last word only
    /// starts at or after its end, so the end can't be trusted.
    pub fn singing_end_ms(&self) -> Option<u32> {
        let last = self.words.iter().max_by_key(|w| w.0);
        match (self.end_ms, last.and_then(|w| w.1)) {
            (None, word) => word,
            (Some(end), Some(word)) => Some(end.max(word)),
            (Some(end), None) if last.is_some_and(|w| w.0 >= end) => None,
            (Some(end), None) => Some(end),
        }
    }

    /// how long the line's fill takes from its start: to its last word, or at a pace when it has no word timing.
    pub fn fill_ms(&self, next_ms: u32, paced: bool, pace: &LyricPace) -> u32 {
        let room = next_ms.saturating_sub(self.start_ms);
        match self.words.iter().map(|w| w.0).max() {
            Some(last) => last.saturating_sub(self.start_ms).min(room),
            None if paced => {
                let at_pace = ms_of(self.chars as f32 / pace.fill_chars_per_s);
                at_pace.min(room).min(ms_of(pace.line_max_s)).min(self.end_ms.map_or(u32::MAX, |e| e.saturating_sub(self.start_ms)))
            }
            None => 0,
        }
    }
}

/// the line playing at `ms`: the last one started.
pub fn active_line(lines: &[impl AsRef<LineTiming>], ms: u32) -> usize {
    lines.iter().rposition(|l| l.as_ref().start_ms <= ms).unwrap_or(0)
}

/// when the list moves on from line `i` to the next: [`LyricPace::move_lead_s`] before the next starts, but never before
/// line `i` has filled. none for the last line.
pub fn leave_ms(lines: &[impl AsRef<LineTiming>], i: usize, paced: bool, pace: &LyricPace) -> Option<u32> {
    let next = lines.get(i + 1)?.as_ref().start_ms;
    let line = lines.get(i)?.as_ref();
    let lead = next.saturating_sub(ms_of(pace.move_lead_s));
    Some(if line.blank { lead } else { lead.max(line.start_ms + line.fill_ms(next, paced, pace)) })
}

/// the line the list shows as current at `ms`.
pub fn shown_line(lines: &[impl AsRef<LineTiming>], ms: u32, paced: bool, pace: &LyricPace) -> usize {
    let now = active_line(lines, ms);
    match leave_ms(lines, now, paced, pace) {
        Some(leave) if ms >= leave => now + 1,
        _ => now,
    }
}

/// while line `i`'s last word is held well into the next line, until when it keeps the focus.
pub fn held_until_ms(lines: &[impl AsRef<LineTiming>], i: usize, pace: &LyricPace) -> Option<u32> {
    let end = lines.get(i)?.as_ref().last_word_end_ms()?;
    let next = lines.get(i + 1)?.as_ref().start_ms;
    (end >= next + ms_of(pace.overlap_min_s)).then_some(end)
}

/// the line in focus: an earlier one still holding its last word, else the shown one.
pub fn focus_line(lines: &[impl AsRef<LineTiming>], shown: usize, ms: u32, pace: &LyricPace) -> usize {
    (0..shown).find(|&k| held_until_ms(lines, k, pace).is_some_and(|end| end > ms)).unwrap_or(shown)
}

/// lines after the focus that light with it, up to the shown one: those still being sung.
pub fn co_lit_lines(lines: &[impl AsRef<LineTiming>], focus: usize, shown: usize, ms: u32) -> Vec<usize> {
    (focus + 1..=shown).filter(|&i| lines.get(i).and_then(|l| l.as_ref().last_word_end_ms()).map_or(i == shown, |end| ms < end)).collect()
}

/// where pause rows go between `lines`: one at the start when the first line comes late, and after each line whose
/// singing (or paced fill) ends a long silence before the next.
pub fn pauses(lines: &[impl AsRef<LineTiming>], paced: bool, pace: &LyricPace) -> (bool, Vec<Option<u32>>) {
    let gap = ms_of(pace.gap_min_s);
    let leading = lines.first().is_some_and(|l| l.as_ref().start_ms >= gap);
    let after = (0..lines.len())
        .map(|i| {
            let line = lines[i].as_ref();
            let next = lines.get(i + 1)?.as_ref().start_ms;
            if line.blank {
                return None;
            }
            let end = if paced && line.words.is_empty() { Some(line.start_ms + line.fill_ms(next, true, pace)) } else { line.singing_end_ms() }?;
            (end > line.start_ms && next.saturating_sub(end) >= gap).then_some(end)
        })
        .collect();
    (leading, after)
}

/// a pause row long enough to show as one: from its start until the list moves on to the next line.
pub fn pause_span(lines: &[impl AsRef<LineTiming>], i: usize, pace: &LyricPace) -> Option<(u32, u32)> {
    let line = lines.get(i)?.as_ref();
    let next = lines.get(i + 1)?.as_ref().start_ms;
    (line.blank && next.saturating_sub(line.start_ms) >= ms_of(pace.gap_min_s)).then(|| (line.start_ms, next.saturating_sub(ms_of(pace.move_lead_s)).max(line.start_ms + 1)))
}

impl AsRef<LineTiming> for LineTiming {
    fn as_ref(&self) -> &LineTiming {
        self
    }
}

/// scripts whose letters join, stack or reorder when shaped (Arabic, Syriac, N'Ko, Indic, Southeast Asian, Tibetan,
/// Mongolian and the joiners), so their letters can't be moved one by one.
pub const JOINED_SCRIPTS: [(u32, u32); 13] = [
    (0x0600, 0x08FF),
    (0x0900, 0x0DFF),
    (0x0E00, 0x0FFF),
    (0x1000, 0x109F),
    (0x1780, 0x18AF),
    (0x1A00, 0x1AAF),
    (0x1B00, 0x1BFF),
    (0x200C, 0x200D),
    (0xA840, 0xA87F),
    (0xA980, 0xA9DF),
    (0xFB50, 0xFDFF),
    (0xFE70, 0xFEFF),
    (0x10D00, 0x11FFF),
];

/// the byte range of the text's last word, trailing spaces left out.
pub fn last_word(text: &str) -> (usize, usize) {
    let end = text.trim_end().len();
    let start = text[..end].char_indices().filter(|(_, c)| c.is_whitespace()).last().map_or(0, |(k, c)| k + c.len_utf8());
    (start, end)
}

/// each letter (grapheme cluster) of `text[start..end]` as a byte range, when every one can move by itself: a single
/// character outside the joined scripts. combining sequences and joined scripts keep the word whole.
pub fn loose_letters(text: &str, start: usize, end: usize) -> Option<Vec<(usize, usize)>> {
    use unicode_segmentation::UnicodeSegmentation;
    let word = text.get(start..end).filter(|w| !w.is_empty())?;
    let joined = |c: char| JOINED_SCRIPTS.iter().any(|&(a, b)| (a..=b).contains(&(c as u32)));
    word.grapheme_indices(true)
        .map(|(at, g)| {
            let mut chars = g.chars();
            let c = chars.next()?;
            (chars.next().is_none() && !joined(c)).then_some((start + at, start + at + g.len()))
        })
        .collect()
}

pub const RTL_SCRIPTS: [(u32, u32); 5] = [(0x0590, 0x08FF), (0xFB1D, 0xFDFF), (0xFE70, 0xFEFF), (0x10800, 0x10FFF), (0x1E800, 0x1EFFF)];

pub fn text_rtl(text: &str) -> Option<bool> {
    let letter = text.chars().find(|c| c.is_alphabetic())?;
    Some(RTL_SCRIPTS.iter().any(|&(a, b)| (a..=b).contains(&(letter as u32))))
}

pub fn line_directions<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<bool> {
    let own: Vec<Option<bool>> = texts.into_iter().map(text_rtl).collect();
    (0..own.len()).map(|i| own[i..].iter().flatten().next().or_else(|| own[..i].iter().rev().flatten().next()).copied().unwrap_or(false)).collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lyrics {
    pub synced: bool,
    pub lines: Vec<LyricLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<LyricLayer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayerKind {
    Translation,
    Pronunciation,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LyricLayer {
    pub kind: LayerKind,
    pub lang: String,
}

impl LyricLayer {
    pub fn language(&self) -> Option<String> {
        language_code(&self.lang)
    }

    pub fn native_name(&self) -> Option<&'static str> {
        native_language_name(&self.lang)
    }
}

const LANGUAGES: &[(&str, &[&str], &str)] = &[
    ("ar", &["ara"], "العربية"), ("bg", &["bul"], "Български"), ("bn", &["ben"], "বাংলা"), ("ca", &["cat"], "Català"),
    ("cs", &["ces", "cze"], "Čeština"), ("da", &["dan"], "Dansk"), ("de", &["deu", "ger"], "Deutsch"), ("el", &["ell", "gre"], "Ελληνικά"),
    ("en", &["eng"], "English"), ("es", &["spa"], "Español"), ("et", &["est"], "Eesti"), ("fa", &["fas", "per"], "فارسی"),
    ("fi", &["fin"], "Suomi"), ("fil", &["tl", "tgl"], "Filipino"), ("fr", &["fra", "fre"], "Français"), ("he", &["heb", "iw"], "עברית"),
    ("hi", &["hin"], "हिन्दी"), ("hr", &["hrv"], "Hrvatski"), ("hu", &["hun"], "Magyar"), ("id", &["ind", "in"], "Bahasa Indonesia"),
    ("it", &["ita"], "Italiano"), ("ja", &["jpn"], "日本語"), ("ko", &["kor"], "한국어"), ("lt", &["lit"], "Lietuvių"),
    ("lv", &["lav"], "Latviešu"), ("ms", &["msa", "may"], "Bahasa Melayu"), ("nb", &["nob", "no", "nor"], "Norsk"), ("nl", &["nld", "dut"], "Nederlands"),
    ("pl", &["pol"], "Polski"), ("pt", &["por"], "Português"), ("ro", &["ron", "rum"], "Română"), ("ru", &["rus"], "Русский"),
    ("sk", &["slk", "slo"], "Slovenčina"), ("sl", &["slv"], "Slovenščina"), ("sr", &["srp"], "Српски"), ("sv", &["swe"], "Svenska"),
    ("sw", &["swa"], "Kiswahili"), ("ta", &["tam"], "தமிழ்"), ("th", &["tha"], "ไทย"), ("tr", &["tur"], "Türkçe"),
    ("uk", &["ukr"], "Українська"), ("ur", &["urd"], "اردو"), ("vi", &["vie"], "Tiếng Việt"), ("zh", &["zho", "chi"], "中文"),
];

pub fn language_code(tag: &str) -> Option<String> {
    let base = tag.split(['-', '_']).next().unwrap_or("").trim().to_ascii_lowercase();
    if base.is_empty() || base == "xxx" || base == "und" {
        return None;
    }
    Some(LANGUAGES.iter().find(|(two, three, _)| *two == base || three.contains(&base.as_str())).map_or(base, |(two, _, _)| two.to_string()))
}

pub fn native_language_name(tag: &str) -> Option<&'static str> {
    let code = language_code(tag)?;
    LANGUAGES.iter().find(|(two, _, _)| *two == code).map(|(_, _, name)| *name)
}

#[derive(Serialize, Deserialize)]
struct Stored {
    /// Unix seconds.
    fetched: u64,
    lyrics: Option<Lyrics>,
    /// [`STORED_VERSION`] when written, 0 for files from before word timing.
    #[serde(default)]
    version: u32,
}

const STORED_VERSION: u32 = 10;

#[derive(Clone)]
pub struct LyricsCache(Arc<CacheInner>);

struct CacheInner {
    dir: PathBuf,
    max_bytes: u64,
    /// Bytes written since the last trim, so the folder isn't listed on every write.
    since_trim: AtomicU64,
    pinned: Mutex<HashSet<String>>,
    asked: Mutex<HashMap<String, Instant>>,
}

fn now_secs() -> u64 {
    crate::dates::now_ms().max(0) as u64 / 1000
}

impl LyricsCache {
    pub fn new(dir: PathBuf, max_bytes: u64) -> Self {
        let _ = fs::create_dir_all(&dir);
        Self(Arc::new(CacheInner { dir, max_bytes, since_trim: AtomicU64::new(u64::MAX / 2), pinned: Mutex::default(), asked: Mutex::default() }))
    }

    fn file_name(song_id: &str) -> String {
        format!("{:x}.json", md5::compute(song_id.as_bytes()))
    }

    fn path(&self, song_id: &str) -> PathBuf {
        self.0.dir.join(Self::file_name(song_id))
    }

    /// What's stored for a song, `None` lyrics when it has none, and whether it's still fresh.
    pub fn get(&self, song_id: &str) -> Option<(Option<Lyrics>, bool)> {
        let path = self.path(song_id);
        let stored: Stored = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
        if let Ok(file) = fs::File::options().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        let outdated = stored.version < STORED_VERSION && stored.lyrics.as_ref().is_some_and(|l| l.synced);
        // Tidied on the way out too, so entries stored before tags were dropped read the same.
        Some((stored.lyrics.and_then(tidy), !outdated))
    }

    pub fn put(&self, song_id: &str, lyrics: Option<&Lyrics>) {
        let Ok(text) = serde_json::to_vec(&Stored { fetched: now_secs(), lyrics: lyrics.cloned(), version: STORED_VERSION }) else { return };
        let path = self.path(song_id);
        let tmp = path.with_extension("tmp");
        if fs::write(&tmp, &text).is_ok() && fs::rename(&tmp, &path).is_err() {
            let _ = fs::remove_file(&tmp);
        }
        // Trim when about a tenth of the limit has been written since the last look.
        if self.0.since_trim.fetch_add(text.len() as u64, Ordering::AcqRel) + text.len() as u64 > self.0.max_bytes / 10 {
            self.0.since_trim.store(0, Ordering::Release);
            trim(&self.0.dir, self.0.max_bytes, &self.0.pinned.lock().expect("pins"));
        }
    }

    pub fn pin<'a>(&self, song_ids: impl IntoIterator<Item = &'a str>) {
        self.0.pinned.lock().expect("pins").extend(song_ids.into_iter().map(Self::file_name));
    }

    pub fn unpin(&self, song_id: &str) {
        self.0.pinned.lock().expect("pins").remove(&Self::file_name(song_id));
    }

    pub fn is_pinned(&self, song_id: &str) -> bool {
        self.0.pinned.lock().expect("pins").contains(&Self::file_name(song_id))
    }

    fn ask_now(&self, song_id: &str) -> bool {
        let mut asked = self.0.asked.lock().expect("asked");
        let now = Instant::now();
        if asked.get(song_id).is_some_and(|at| now.duration_since(*at) < REFRESH_GAP) {
            return false;
        }
        asked.retain(|_, at| now.duration_since(*at) < REFRESH_GAP);
        asked.insert(song_id.to_string(), now);
        true
    }

    /// Bytes on disk.
    pub fn usage(&self) -> u64 {
        files(&self.0.dir).iter().map(|(_, size, _)| size).sum()
    }

    pub fn clear(&self) {
        let pinned = self.0.pinned.lock().expect("pins");
        for (path, _, _) in files(&self.0.dir) {
            if !is_pinned_file(&path, &pinned) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn is_pinned_file(path: &Path, pinned: &HashSet<String>) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| pinned.contains(n))
}

fn files(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| (e.path(), meta.len(), meta.modified().unwrap_or(UNIX_EPOCH)))
        })
        .collect()
}

fn trim(dir: &Path, max_bytes: u64, pinned: &HashSet<String>) {
    let mut all = files(dir);
    let mut total: u64 = all.iter().map(|(_, size, _)| size).sum();
    if total <= max_bytes {
        return;
    }
    all.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in all {
        if total <= max_bytes {
            break;
        }
        if !is_pinned_file(&path, pinned) && fs::remove_file(path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

/// A song's lyrics from the cache while fresh, else the server, else whatever the cache has.
/// Only real server answers are stored, never failures. `features` picks the endpoint.
pub async fn lyrics_for(client: &Client, cache: Option<&LyricsCache>, song_id: &str, artist_title: Option<(&str, &str)>, features: Option<ServerFeatures>) -> Option<Lyrics> {
    let stored = cache.and_then(|c| c.get(song_id));
    if let Some((lyrics, true)) = &stored {
        return lyrics.clone();
    }
    if let Some(cache) = cache {
        cache.ask_now(song_id);
    }
    match fetch(client, song_id, artist_title, features).await {
        Ok(found) => {
            if let Some(cache) = cache {
                cache.put(song_id, found.as_ref());
            }
            found
        }
        Err(e) => {
            tracing::debug!("lyrics unavailable from the server: {e}");
            stored.and_then(|(lyrics, _)| lyrics)
        }
    }
}

pub async fn refresh_lyrics(client: &Client, cache: &LyricsCache, song_id: &str, artist_title: Option<(&str, &str)>, features: Option<ServerFeatures>) -> Option<Option<Lyrics>> {
    if client.is_offline() || !cache.ask_now(song_id) {
        return None;
    }
    let found = match fetch(client, song_id, artist_title, features).await {
        Ok(found) => found,
        Err(e) => {
            tracing::debug!("lyrics not refreshed: {e}");
            return None;
        }
    };
    let stored = cache.get(song_id);
    let same = stored.as_ref().is_some_and(|(lyrics, _)| *lyrics == found);
    if same && stored.is_some_and(|(_, current)| current) {
        return None;
    }
    cache.put(song_id, found.as_ref());
    (!same).then_some(found)
}

pub struct LyricsKeeper {
    cache: LyricsCache,
    client: Client,
    library: Library,
    runtime: tokio::runtime::Handle,
    features: Mutex<Option<ServerFeatures>>,
}

impl LyricsKeeper {
    pub fn new(cache: LyricsCache, client: Client, library: Library, downloads: &DownloadManager, runtime: tokio::runtime::Handle) -> Arc<Self> {
        let ids = downloads.downloaded_ids().unwrap_or_default();
        cache.pin(ids.iter().map(String::as_str));
        let keeper = Arc::new(Self { cache, client, library, runtime, features: Mutex::new(None) });
        let weak = Arc::downgrade(&keeper);
        downloads.add_listener(move |event| {
            let Some(keeper) = weak.upgrade() else { return };
            match event {
                DownloadEvent::Finished { id, .. } => {
                    keeper.cache.pin([id.as_str()]);
                    let (keeper, id) = (keeper.clone(), id.clone());
                    keeper.runtime.clone().spawn(async move { keeper.keep(&id).await });
                }
                DownloadEvent::Removed { id } => keeper.cache.unpin(id),
                _ => {}
            }
        });
        keeper
    }

    pub fn catch_up(self: &Arc<Self>, features: Option<ServerFeatures>, downloaded: Vec<String>) {
        *self.features.lock().expect("features") = features;
        let keeper = self.clone();
        self.runtime.spawn(async move {
            let missing: Vec<String> = downloaded.into_iter().filter(|id| keeper.cache.get(id).is_none()).collect();
            futures_util::stream::iter(missing).for_each_concurrent(KEEP_AT_ONCE, |id| {
                let keeper = keeper.clone();
                async move { keeper.keep(&id).await }
            }).await;
        });
    }

    async fn keep(&self, song_id: &str) {
        if self.client.is_offline() || self.cache.get(song_id).is_some() {
            return;
        }
        let song = self.library.song(song_id).ok().flatten();
        let artist_title = song.as_ref().and_then(|s| Some((s.artist.as_deref()?, s.title.as_str())));
        let features = *self.features.lock().expect("features");
        if let Ok(found) = fetch(&self.client, song_id, artist_title, features).await {
            self.cache.put(song_id, found.as_ref());
        }
    }
}

async fn fetch(client: &Client, song_id: &str, artist_title: Option<(&str, &str)>, features: Option<ServerFeatures>) -> Result<Option<Lyrics>, Error> {
    let structured = features.is_none_or(|f| f.synced_lyrics);
    // asked while the features are still unknown too: a song shown at launch is fetched before they are, and servers
    // without word timing ignore the parameter.
    let enhanced = features.is_none_or(|f| f.word_lyrics);
    let mut failure = None;
    if structured {
        match client.lyrics_by_song_id(song_id, enhanced).await {
            Ok(lists) => {
                if let Some(found) = from_structured(lists) {
                    return Ok(Some(found));
                }
            }
            Err(e) => failure = Some(e),
        }
    }
    if let Some((artist, title)) = artist_title {
        let plain = client.lyrics(artist, title).await?;
        let found = plain.value.filter(|t| !t.trim().is_empty()).and_then(|text| tidy(Lyrics { synced: false, lines: text.lines().map(|l| LyricLine::plain(None, l)).collect(), layers: Vec::new() }));
        return match (found, failure) {
            (None, Some(e)) => Err(e),
            (found, _) => Ok(found),
        };
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(None),
    }
}

const LAYER_MATCH_MS: i64 = 750;

pub fn from_structured(lists: Vec<StructuredLyrics>) -> Option<Lyrics> {
    let kind_is = |l: &StructuredLyrics, kind: &str| l.kind.as_deref().unwrap_or("main").eq_ignore_ascii_case(kind) && !l.line.is_empty();
    let main = |l: &StructuredLyrics| kind_is(l, "main");
    // Lines without real timing can't follow the song, whatever the flag says.
    let synced = |l: &StructuredLyrics| l.synced.unwrap_or(true) && l.line.iter().any(|x| x.start.unwrap_or(0) > 0);
    let pick = lists.iter().position(|l| main(l) && synced(l)).or_else(|| lists.iter().position(main))?;
    let is_synced = synced(&lists[pick]);
    let mut layers: Vec<(LyricLayer, Vec<Option<String>>)> = Vec::new();
    for (kind, name) in [(LayerKind::Translation, "translation"), (LayerKind::Pronunciation, "pronunciation")] {
        let mut langs: Vec<String> = Vec::new();
        for l in lists.iter().filter(|l| kind_is(l, name)) {
            let lang = l.lang.as_deref().map(str::trim).filter(|x| !x.is_empty()).unwrap_or("xxx").to_lowercase();
            if !langs.contains(&lang) {
                langs.push(lang);
            }
        }
        for lang in langs {
            let of_lang = |l: &&StructuredLyrics| kind_is(l, name) && l.lang.as_deref().map(str::trim).filter(|x| !x.is_empty()).unwrap_or("xxx").eq_ignore_ascii_case(&lang);
            let Some(chosen) = lists.iter().filter(of_lang).find(|l| synced(l) == is_synced).or_else(|| lists.iter().find(of_lang)) else { continue };
            let texts = layer_lines(&lists[pick], chosen, is_synced && synced(chosen));
            if texts.iter().any(Option::is_some) {
                layers.push((LyricLayer { kind, lang }, texts));
            }
        }
    }
    let list = lists.into_iter().nth(pick)?;
    let is_synced = synced(&list);
    let offset = list.offset.unwrap_or(0);
    let at = |ms: i64| (ms + offset).max(0) as u32;
    let is_backing = |c: &CueLine| list.agents.iter().any(|a| a.role.as_deref() == Some("bg") && c.agent_id.as_deref() == Some(a.id.as_str()));
    let groups: Vec<&str> = list.agents.iter().filter(|a| a.role.as_deref() == Some("group")).map(|a| a.id.as_str()).collect();
    let mut singers: Vec<&str> = list.agents.iter().filter(|a| a.role.as_deref() == Some("main")).chain(list.agents.iter().filter(|a| !matches!(a.role.as_deref(), Some("main" | "bg" | "group")))).map(|a| a.id.as_str()).collect();
    let numbered = |id: &str| id.strip_prefix('v').and_then(|n| n.parse::<u32>().ok());
    if singers.iter().all(|s| numbered(s).is_some()) {
        singers.sort_by_key(|s| numbered(s));
    }
    let voice_of = |agent: &str| {
        // backing vocals sing with the singer they belong to (`__nd_bg__|<agent>`).
        let agent = agent.rsplit('|').next().unwrap_or(agent);
        if groups.contains(&agent) {
            return EVERY_VOICE;
        }
        singers.iter().position(|s| *s == agent).unwrap_or(0) as u32
    };
    let mut lines: Vec<LyricLine> = list
        .line
        .iter()
        .map(|l| LyricLine {
            start_ms: is_synced.then(|| at(l.start.unwrap_or(0))),
            text: l.value.clone(),
            end_ms: if is_synced { l.end.map(at) } else { None },
            words: Vec::new(),
            voice: 0,
            layers: Vec::new(),
        })
        .collect();
    for (i, line) in lines.iter_mut().enumerate() {
        line.layers = layers.iter().map(|(_, texts)| texts[i].clone()).collect();
    }
    if is_synced {
        for (i, line) in lines.iter_mut().enumerate() {
            let cues: Vec<&CueLine> = list.cue_line.iter().filter(|c| c.index == Some(i as i64)).collect();
            let (sung, backing): (Vec<&CueLine>, Vec<&CueLine>) = cues.iter().copied().partition(|c| !is_backing(c));
            let who = if sung.is_empty() { &backing } else { &sung };
            let mut agents: Vec<&str> = who.iter().filter_map(|c| c.agent_id.as_deref()).map(|a| a.rsplit('|').next().unwrap_or(a)).collect();
            agents.sort_unstable();
            agents.dedup();
            line.voice = match agents.as_slice() {
                [one] if voice_of(one) != EVERY_VOICE => voice_of(one),
                _ => 0,
            };
            let mut words: Vec<LyricWord> = Vec::new();
            for cue_line in sung.into_iter().chain(backing) {
                words_for(&line.text, cue_line, cue_line.agent_id.as_deref().map_or(0, voice_of), &at, &mut words);
            }
            words.sort_by_key(|w| w.start);
            line.words = words;
        }
    }
    tidy(Lyrics { synced: is_synced, lines, layers: layers.into_iter().map(|(layer, _)| layer).collect() })
}

fn layer_lines(main: &StructuredLyrics, layer: &StructuredLyrics, timed: bool) -> Vec<Option<String>> {
    let mut out: Vec<Option<String>> = vec![None; main.line.len()];
    let text = |v: &str| Some(v.trim()).filter(|t| t.chars().any(char::is_alphanumeric) && !is_id_tag(t)).map(str::to_string);
    let has_text = |l: &&crate::client::LyricLine| l.value.chars().any(char::is_alphanumeric);
    if timed {
        let (main_offset, layer_offset) = (main.offset.unwrap_or(0), layer.offset.unwrap_or(0));
        for l in &layer.line {
            let (Some(at), Some(t)) = (l.start, text(&l.value)) else { continue };
            let at = at + layer_offset;
            let near = main.line.iter().enumerate().filter(|(_, m)| has_text(m)).filter_map(|(i, m)| Some((i, (m.start? + main_offset - at).abs()))).min_by_key(|(_, d)| *d);
            if let Some((i, _)) = near.filter(|(_, d)| *d <= LAYER_MATCH_MS) {
                out[i] = Some(match out[i].take() {
                    Some(before) => format!("{before} {t}"),
                    None => t,
                });
            }
        }
    } else {
        let mains: Vec<usize> = main.line.iter().enumerate().filter(|(_, m)| has_text(m)).map(|(i, _)| i).collect();
        let layers: Vec<&crate::client::LyricLine> = layer.line.iter().filter(has_text).collect();
        if mains.len() == layers.len() {
            for (i, l) in mains.into_iter().zip(layers) {
                out[i] = text(&l.value);
            }
        }
    }
    out
}

/// Whether a whole line is an LRC ID tag such as `[ar:...]` or `[offset:...]`.
/// Navidrome keeps these as lines in unsynced text, so they're dropped here for every source.
fn is_id_tag(line: &str) -> bool {
    let Some(inner) = line.trim().strip_prefix('[').and_then(|l| l.strip_suffix(']')) else { return false };
    let Some((name, _)) = inner.split_once(':') else { return false };
    name.starts_with(|c: char| c.is_alphabetic() || c == '#') && !inner.contains(['[', ']'])
}

/// Whether a line only says the song has no vocals, like "instrumental" in any case or brackets.
fn is_instrumental_mark(line: &str) -> bool {
    line.trim_matches(|c: char| c.is_whitespace() || "[]()*{}<>-_.:".contains(c)).eq_ignore_ascii_case("instrumental")
}

/// Drops LRC ID tags, and returns `None` when no real line is left.
/// The apps then show their no-lyrics state rather than a tag or a lone "[Instrumental]".
pub fn tidy(mut lyrics: Lyrics) -> Option<Lyrics> {
    lyrics.lines.retain(|l| !is_id_tag(&l.text));
    let real = |l: &LyricLine| l.text.chars().any(char::is_alphanumeric) && !is_instrumental_mark(&l.text);
    if !lyrics.lines.iter().any(real) {
        return None;
    }
    // Blank lines at the very start would push the first line down for nothing.
    let first = lyrics.lines.iter().position(|l| !l.text.trim().is_empty()).unwrap_or(0);
    if !lyrics.synced {
        lyrics.lines.drain(..first);
    }
    Some(lyrics)
}

fn words_for(text: &str, cue_line: &CueLine, voice: u32, at: &impl Fn(i64) -> u32, words: &mut Vec<LyricWord>) {
    let value = cue_line.value.as_deref().unwrap_or(text);
    if value.is_empty() {
        return;
    }
    let free = |part: &[LyricWord]| part.iter().all(|w| words.iter().all(|t| w.end <= t.start || t.end <= w.start));
    let bases: Vec<usize> = if value == text { vec![0] } else { text.match_indices(value).map(|(i, _)| i).collect() };
    if let Some(part) = bases.into_iter().map(|base| placed(value, base, cue_line, voice, at)).find(|part| !part.is_empty() && free(part)) {
        words.extend(part);
    }
}

fn placed(value: &str, base: usize, cue_line: &CueLine, voice: u32, at: &impl Fn(i64) -> u32) -> Vec<LyricWord> {
    let mut words = Vec::new();
    let mut last_end = 0u32;
    for cue in &cue_line.cue {
        let (Some(start), Some(bs), Some(be)) = (cue.start, cue.byte_start, cue.byte_end) else { continue };
        if bs < 0 || be < bs || be as usize >= value.len() {
            continue;
        }
        // The cue's end is inclusive, so widen it to the end of that character.
        let s = bs as usize;
        let mut e = be as usize + 1;
        while e < value.len() && !value.is_char_boundary(e) {
            e += 1;
        }
        if !value.is_char_boundary(s) {
            continue;
        }
        let (s, e) = ((base + s) as u32, (base + e) as u32);
        if s < last_end {
            continue;
        }
        last_end = e;
        words.push(LyricWord { start: s, end: e, start_ms: at(start), end_ms: cue.end.map(at), voice });
    }
    words
}

const CHORUS_LEAD_MS: u32 = 1500;
const CHORUS_MIN_WORDS: usize = 3;

pub fn chorus_start_ms(lines: &[LyricLine]) -> Option<u32> {
    let key = |text: &str| {
        let words: Vec<String> = text.split_whitespace().map(|w| w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>()).filter(|w| !w.is_empty()).collect();
        (words.len() >= CHORUS_MIN_WORDS).then(|| words.join(" "))
    };
    let timed: Vec<(u32, String)> = lines.iter().filter_map(|l| Some((l.start_ms?, key(&l.text)?))).collect();
    let count = |k: &String| timed.iter().filter(|(_, other)| other == k).count();
    let first = |times: usize| timed.iter().find(|(_, k)| count(k) >= times).map(|(at, _)| at.saturating_sub(CHORUS_LEAD_MS));
    first(3).or_else(|| first(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chorus_is_the_first_line_sung_again() {
        let line = |ms: u32, text: &str| LyricLine::plain(Some(ms), text);
        let lines = [line(1000, "Oh"), line(5000, "Walking down the street"), line(9000, "Thunder only happens when it's raining!"),
                     line(13000, "Players only love you"), line(20000, "thunder only happens when it's raining"), line(24000, "Oh"),
                     line(30000, "Players only love you"), line(40000, "Players only love you")];
        assert_eq!(chorus_start_ms(&lines), Some(11500), "sung three times wins over twice");
        assert_eq!(chorus_start_ms(&lines[..5]), Some(7500), "twice, punctuation and case aside");
        assert_eq!(chorus_start_ms(&[line(1000, "Oh"), line(2000, "oh!")]), None, "too short to count");
        assert_eq!(chorus_start_ms(&[LyricLine::plain(None, "Same line here"), LyricLine::plain(None, "Same line here")]), None, "no timing");
    }

    #[test]
    fn direction_comes_from_the_first_letter() {
        assert_eq!(text_rtl("Hold the line"), Some(false));
        assert_eq!(text_rtl("بنی آدم اعضای یکدیگرند"), Some(true), "persian");
        assert_eq!(text_rtl("אם ננעלו"), Some(true), "hebrew");
        assert_eq!(text_rtl("يالله Heroes نغني"), Some(true), "arabic first, english inside");
        assert_eq!(text_rtl("Step into يالله"), Some(false), "english first");
        assert_eq!(text_rtl("2024 ... «يالله»"), Some(true), "digits and punctuation don't count");
        assert_eq!(text_rtl("ﻻ"), Some(true), "presentation forms");
        assert_eq!(text_rtl("... 123"), None);
        assert_eq!(text_rtl(""), None);
    }

    #[test]
    fn a_line_without_letters_follows_its_neighbors() {
        assert_eq!(line_directions(["Aaah", "", "يالله كلنا", "...", "", "Step into the unknown", "..."]), vec![false, true, true, false, false, false, false]);
        assert_eq!(line_directions(["", "שלום", "♪"]), vec![true, true, true]);
        assert_eq!(line_directions(["", "♪"]), vec![false, false]);
    }

    #[test]
    fn stores_reads_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path().to_path_buf(), DEFAULT_MAX_BYTES);
        let lyrics = Lyrics { synced: true, lines: vec![LyricLine::plain(Some(1200), "hello")], layers: Vec::new() };
        cache.put("a", Some(&lyrics));
        cache.put("b", None);
        assert_eq!(cache.get("a"), Some((Some(lyrics), true)));
        assert_eq!(cache.get("b"), Some((None, true)));
        assert!(cache.get("c").is_none());
        assert!(cache.usage() > 0);
        cache.clear();
        assert_eq!(cache.usage(), 0);
    }

    #[test]
    fn entries_from_before_word_timing_read_but_are_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path().to_path_buf(), DEFAULT_MAX_BYTES);
        let old = |synced: bool| format!(r#"{{"fetched":{},"lyrics":{{"synced":{synced},"lines":[{{"start_ms":10,"text":"hi"}}]}}}}"#, now_secs());
        fs::write(cache.path("synced"), old(true)).unwrap();
        fs::write(cache.path("plain"), old(false)).unwrap();
        let (lyrics, fresh) = cache.get("synced").unwrap();
        assert_eq!((lyrics.unwrap().lines[0].text.as_str(), fresh), ("hi", false));
        assert!(cache.get("plain").unwrap().1, "unsynced lyrics have no words to gain");
        cache.put("synced", Some(&Lyrics { synced: true, lines: vec![LyricLine::plain(Some(10), "hi")], layers: Vec::new() }));
        assert!(cache.get("synced").unwrap().1);
    }

    #[test]
    fn a_held_word_cut_to_the_hold_is_filled_by_then() {
        // "EVEN BETTER": the last word's timing runs to 59670, the line stops being current at 59073
        let word = |start: u32, end: u32, start_ms: u32, end_ms: Option<u32>| LyricWord { start, end, start_ms, end_ms, voice: 0 };
        let line = LyricLine { start_ms: Some(57000), text: "EVEN BETTER".into(), end_ms: None, words: vec![word(0, 4, 57000, None), word(5, 11, 58459, Some(59670))], voice: 0, layers: Vec::new() };
        assert!(line.sung_fraction(58773).unwrap() < 0.8, "uncut, the glow would start fading over unlit letters");
        let cut = line.filled_by(58773);
        assert_eq!(cut.sung_fraction(58773), Some(1.0));
        assert_eq!(cut.sung_fraction(57000), Some(0.0));
        assert_eq!(cut.words[0].end_ms, Some(58459), "an earlier word keeps its own timing");
        assert_eq!(cut.sung_fraction(58500).unwrap() > line.sung_fraction(58500).unwrap(), true, "the held word fills faster, never backwards");
    }

    fn plain(lines: &[&str]) -> Lyrics {
        Lyrics { synced: false, lines: lines.iter().map(|l| LyricLine::plain(None, *l)).collect(), layers: Vec::new() }
    }

    fn texts(l: &Lyrics) -> Vec<&str> {
        l.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn tidy_drops_id_tags_and_keeps_lyrics() {
        let l = tidy(plain(&["[ar: Someone]", "[ti:Song]", "[al: Album]", "[by: x]", "[offset:+120]", "[length: 03:12]", "[re:tool]", "[ve:1.0]", "[#: a comment]", "", "First line", "[Chorus]", "Second [ad lib] line", "[01:02.30]"])).unwrap();
        assert_eq!(texts(&l), ["First line", "[Chorus]", "Second [ad lib] line", "[01:02.30]"]);
        let synced = Lyrics { synced: true, lines: vec![LyricLine::plain(Some(0), "[au: someone]"), LyricLine::plain(Some(500), "Hello"), LyricLine::plain(Some(900), "(Instrumental)")], layers: Vec::new() };
        assert_eq!(texts(&tidy(synced).unwrap()), ["Hello", "(Instrumental)"]);
    }

    #[test]
    fn tidy_leaves_nothing_for_instrumental_marks() {
        for only in [&["[au: instrumental]"][..], &["[Instrumental]"], &["(instrumental)"], &["Instrumental"], &["*instrumental*", ""], &["-"], &["[ar: x]", "   "]] {
            assert_eq!(tidy(plain(only)), None, "{only:?}");
        }
        assert!(tidy(plain(&["Instrumental break", "la la"])).is_some());
    }

    #[test]
    fn structured_tags_and_instrumental_from_the_server() {
        let list = |synced: bool, lines: &[(Option<i64>, &str)]| StructuredLyrics {
            synced: Some(synced),
            line: lines.iter().map(|(s, v)| crate::client::LyricLine { start: *s, end: None, value: v.to_string() }).collect(),
            ..Default::default()
        };
        // Navidrome's answer for an unsynced file holding just an ID tag.
        assert_eq!(from_structured(vec![list(false, &[(None, "[au: instrumental]")])]), None);
        let l = from_structured(vec![list(false, &[(None, "[ar: A]"), (None, "Line one"), (None, "Line two")])]).unwrap();
        assert_eq!(texts(&l), ["Line one", "Line two"]);
    }

    #[test]
    fn a_single_synced_main_layer_reads_whole() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct List {
            structured_lyrics: Vec<StructuredLyrics>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            lyrics_list: List,
        }
        let answer: Answer = serde_json::from_str(include_str!("../tests/fixtures/lyrics_one_synced_main_layer.json")).unwrap();
        let l = from_structured(answer.lyrics_list.structured_lyrics).expect("lyrics");
        assert!(l.synced && l.layers.is_empty());
        assert_eq!(l.lines.len(), 64);
        assert_eq!((l.lines[0].start_ms, l.lines[0].text.as_str()), (Some(18920), "Hey"));
        assert_eq!(l.lines[63].text, "");
        assert!(l.lines.iter().all(|line| line.words.is_empty() && line.voice == 0));
    }

    fn cue_line(index: i64, agent: &str, value: &str, words: &[(&str, i64, Option<i64>)]) -> CueLine {
        let mut from = 0;
        let cue = words
            .iter()
            .map(|(w, start, end)| {
                let at = from + value[from..].find(w).unwrap();
                from = at + w.len();
                crate::client::Cue { start: Some(*start), end: *end, value: w.to_string(), byte_start: Some(at as i64), byte_end: Some((at + w.len() - 1) as i64) }
            })
            .collect();
        CueLine { index: Some(index), value: Some(value.into()), agent_id: Some(agent.into()), cue, ..Default::default() }
    }

    fn duet(lines: &[(i64, Option<i64>, &str)], cue_lines: Vec<CueLine>) -> Lyrics {
        let agent = |id: &str, role: &str| crate::client::LyricAgent { id: id.into(), role: Some(role.into()) };
        from_structured(vec![StructuredLyrics {
            synced: Some(true),
            line: lines.iter().map(|(start, end, v)| crate::client::LyricLine { start: Some(*start), end: *end, value: v.to_string() }).collect(),
            agents: vec![agent("v1", "main"), agent("v2", "voice"), agent("__nd_bg__|v1", "bg"), agent("__nd_bg__|v2", "bg")],
            cue_line: cue_lines,
            ..Default::default()
        }])
        .unwrap()
    }

    fn word_texts(line: &LyricLine) -> Vec<&str> {
        line.words.iter().map(|w| &line.text[w.start as usize..w.end as usize]).collect()
    }

    #[test]
    fn a_line_split_between_singers_has_every_singers_words() {
        let text = "Io ti ricordo così col tuo sorriso di sempre";
        let first = cue_line(0, "v1", "Io ti ricordo così", &[("Io", 1000, Some(1200)), ("ti", 1200, Some(1400)), ("ricordo", 1400, Some(1900)), ("così", 1900, Some(2400))]);
        let second = cue_line(0, "v2", "col tuo sorriso di sempre", &[("col", 2600, Some(2800)), ("tuo", 2800, Some(3000)), ("sorriso", 3000, Some(3600)), ("di", 3600, Some(3800)), ("sempre", 3800, Some(7000))]);
        let l = duet(&[(1000, None, text), (9000, None, "next")], vec![second, first]);
        let line = &l.lines[0];
        assert_eq!(word_texts(line), ["Io", "ti", "ricordo", "così", "col", "tuo", "sorriso", "di", "sempre"]);
        assert_eq!(line.words.last().unwrap().end_ms, Some(7000), "the line is sung until the second singer's last word ends");
        let after_first = line.sung_fraction(2500).unwrap();
        assert!(after_first < 0.5, "only the first singer's part is lit after it: {after_first}");
        assert!(line.sung_fraction(3300).unwrap() > after_first);
        assert!(line.sung_fraction(6000).unwrap() < 1.0, "the last word is still being sung");
        assert_eq!(line.sung_fraction(7000), Some(1.0));
        assert_eq!(line.words.iter().map(|w| w.voice).collect::<Vec<_>>(), [0, 0, 0, 0, 1, 1, 1, 1, 1], "each word says who sings it");
    }

    #[test]
    fn backing_vocals_keep_their_own_words_after_the_singers() {
        let l = duet(
            &[(1000, None, "TELL ME IT'S A BIT(OH, OH)"), (5000, None, "(OH, OH)"), (9000, None, "next")],
            vec![
                cue_line(0, "v1", "TELL ME IT'S A BIT", &[("TELL", 1000, Some(1100)), ("ME", 1100, Some(1300)), ("IT'S", 1300, Some(1700)), ("A", 1700, Some(1900)), ("BIT", 1900, Some(2800))]),
                cue_line(0, "__nd_bg__|v1", "(OH, OH)", &[("(OH,", 3100, Some(3200)), ("OH)", 3200, Some(3800))]),
                cue_line(1, "__nd_bg__|v1", "(OH, OH)", &[("(OH,", 5000, Some(5200)), ("OH)", 5200, Some(5800))]),
            ],
        );
        assert_eq!(word_texts(&l.lines[0]), ["TELL", "ME", "IT'S", "A", "BIT", "(OH,", "OH)"]);
        assert!(l.lines[0].sung_fraction(3000).unwrap() < 1.0, "the backing part waits for its own timing");
        assert_eq!(word_texts(&l.lines[1]), ["(OH,", "OH)"]);
    }

    #[test]
    fn a_split_line_re_maps_each_word_into_its_part() {
        let l = duet(
            &[(11781, None, "Half of my heart(Ayy, ayy)"), (16399, None, "next")],
            vec![
                cue_line(0, "v1", "Half of my heart", &[("Half", 11781, None), ("of", 12109, None), ("my", 12414, None), ("heart", 12682, Some(15221))]),
                cue_line(0, "__nd_bg__|v1", "(Ayy, ayy)", &[("(Ayy,", 15811, None), ("ayy)", 16398, Some(16900))]),
            ],
        );
        let parts = l.lines[0].parts().unwrap();
        assert_eq!((parts.main.text.as_str(), parts.backing.text.as_str(), parts.backing_first), ("Half of my heart", "Ayy, ayy", false));
        assert_eq!(word_texts(&parts.main), ["Half", "of", "my", "heart"]);
        assert_eq!(word_texts(&parts.backing), ["Ayy,", "ayy"]);
        assert_eq!(parts.backing.words.iter().map(|w| w.start_ms).collect::<Vec<_>>(), [15811, 16398]);
        assert_eq!(parts.main.sung_fraction(15500), Some(1.0), "the main line is done before the backing starts");
        assert_eq!(parts.backing.sung_fraction(15500), Some(0.0));
        assert!(parts.backing.sung_fraction(16000).unwrap() > 0.0 && parts.backing.sung_fraction(16000).unwrap() < 1.0);
    }

    #[test]
    fn brackets_split_with_tidy_text_and_timing_in_both_parts() {
        let word = |start: u32, end: u32, start_ms: u32| LyricWord { start, end, start_ms, end_ms: None, voice: 0 };
        let text = "(Ooh) here  it (comes now)";
        let line = LyricLine { start_ms: Some(0), text: text.into(), end_ms: None, words: vec![word(0, 5, 0), word(6, 10, 500), word(12, 21, 900), word(22, 25, 1300)], voice: 1, layers: Vec::new() };
        let parts = line.parts().unwrap();
        assert_eq!((parts.main.text.as_str(), parts.backing.text.as_str(), parts.backing_first), ("here it", "Ooh comes now", true));
        assert_eq!(word_texts(&parts.main), ["here", "it"]);
        assert_eq!(word_texts(&parts.backing), ["Ooh", "comes", "now"]);
        assert_eq!(parts.backing.words.iter().map(|w| w.start_ms).collect::<Vec<_>>(), [0, 900, 1300], "the shared word keeps its timing in both");
        assert_eq!((parts.main.voice, parts.backing.voice), (1, 1));
        for unsplit in ["no brackets", "unclosed (bracket", "stray ) bracket", "empty ( ) part"] {
            assert_eq!(LyricLine::plain(None, unsplit).parts(), None, "{unsplit}");
        }
        let alone = LyricLine::plain(None, "(Yeah-yeah, yo)").parts().unwrap();
        assert_eq!((alone.main.text.as_str(), alone.backing.text.as_str()), ("", "Yeah-yeah, yo"));
        let nested = LyricLine::plain(None, "Line (one (two) three)").parts().unwrap();
        assert_eq!(nested.backing.text, "one (two) three");
    }

    #[test]
    fn the_files_first_singer_leads_even_when_another_sings_first() {
        let agent = |id: &str, role: &str| crate::client::LyricAgent { id: id.into(), role: Some(role.into()) };
        let lyrics = |agents: Vec<crate::client::LyricAgent>, first: &str, second: &str| {
            from_structured(vec![StructuredLyrics {
                synced: Some(true),
                line: vec![crate::client::LyricLine { start: Some(1000), end: None, value: "Hey".into() }, crate::client::LyricLine { start: Some(2000), end: None, value: "Havana".into() }],
                agents,
                cue_line: vec![cue_line(0, first, "Hey", &[("Hey", 1000, None)]), cue_line(1, second, "Havana", &[("Havana", 2000, None)])],
                ..Default::default()
            }])
            .unwrap()
        };
        let l = lyrics(vec![agent("v2", "main"), agent("v1", "voice"), agent("__nd_bg__|v1", "bg")], "v2", "v1");
        assert_eq!(l.lines.iter().map(|l| l.voice).collect::<Vec<_>>(), [1, 0], "v1 leads");
        let l = lyrics(vec![agent("bob", "main"), agent("ann", "voice")], "bob", "ann");
        assert_eq!(l.lines.iter().map(|l| l.voice).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn each_line_says_who_sings_it() {
        let words = |agent: &str, i: i64, value: &str| cue_line(i, agent, value, &[(value.split(' ').next().unwrap(), 1000 * i + 100, None)]);
        let l = duet(
            &[(0, None, "lead line"), (1000, None, "second line"), (2000, None, "both of us here"), (3000, None, "(echo)"), (4000, None, "no cues")],
            vec![words("v1", 0, "lead line"), words("v2", 1, "second line"), words("v1", 2, "both of us"), words("v2", 2, "here"), words("__nd_bg__|v2", 3, "(echo)")],
        );
        assert_eq!(l.lines.iter().map(|l| l.voice).collect::<Vec<_>>(), [0, 1, 0, 1, 0], "shared and untimed lines stay with the lead");
    }

    #[test]
    fn a_group_part_is_every_singer_not_another_one() {
        let agent = |id: &str, role: &str| crate::client::LyricAgent { id: id.into(), role: Some(role.into()) };
        let words = |agent: &str, i: i64, value: &str| cue_line(i, agent, value, &[(value.split(' ').next().unwrap(), 1000 * i + 100, None)]);
        let l = from_structured(vec![StructuredLyrics {
            synced: Some(true),
            line: ["lead line", "second line", "all of us", "(echo)"].iter().enumerate().map(|(i, v)| crate::client::LyricLine { start: Some(1000 * i as i64), end: None, value: v.to_string() }).collect(),
            agents: vec![agent("v1", "main"), agent("v2", "voice"), agent("v1000", "group"), agent("__nd_bg__|v1", "bg")],
            cue_line: vec![words("v1", 0, "lead line"), words("v2", 1, "second line"), words("v1000", 2, "all of us"), words("__nd_bg__|v1", 3, "(echo)")],
            ..Default::default()
        }])
        .unwrap();
        assert_eq!(l.lines.iter().map(|l| l.voice).collect::<Vec<_>>(), [0, 1, 0, 0], "a group line stays with the lead");
        assert_eq!(l.lines.iter().map(|l| l.words[0].voice).collect::<Vec<_>>(), [0, 1, EVERY_VOICE, 0], "two singers, the group's words sung by all");
    }

    #[test]
    fn a_phrase_repeated_by_the_second_singer_lands_on_its_own_words() {
        let l = duet(
            &[(1000, None, "la la la"), (9000, None, "next")],
            vec![cue_line(0, "v1", "la la", &[("la", 1000, Some(1300)), ("la", 1300, Some(1600))]), cue_line(0, "v2", "la", &[("la", 1800, Some(2400))])],
        );
        let line = &l.lines[0];
        assert_eq!(line.words.iter().map(|w| (w.start, w.start_ms)).collect::<Vec<_>>(), [(0, 1000), (3, 1300), (6, 1800)]);
    }

    #[test]
    fn a_line_end_before_its_last_word_ends_keeps_the_word_timing() {
        let l = duet(
            &[(1000, Some(2000), "hold me now"), (9000, None, "next")],
            vec![cue_line(0, "v1", "hold me now", &[("hold", 1000, Some(1400)), ("me", 1400, Some(1800)), ("now", 2500, Some(4000))])],
        );
        let line = &l.lines[0];
        assert_eq!(line.end_ms, Some(2000));
        assert_eq!(word_texts(line).len(), 3);
        assert!(line.sung_fraction(2200).unwrap() < 1.0, "past the line's end the last word is still to come");
        let mid = line.sung_fraction(3200).unwrap();
        assert!(mid > line.sung_fraction(2600).unwrap() && mid < 1.0, "the last word fills by its own timing: {mid}");
        assert_eq!(line.sung_fraction(4000), Some(1.0));
        let starts = duet(
            &[(1000, Some(2000), "hold me now"), (9000, None, "next")],
            vec![cue_line(0, "v1", "hold me now", &[("hold", 1000, None), ("me", 1400, None), ("now", 2500, None)])],
        );
        let line = &starts.lines[0];
        assert!(line.sung_fraction(2400).unwrap() < 1.0);
        assert_eq!(line.sung_fraction(2500), Some(1.0));
    }

    fn layer(kind: &str, synced: bool, lines: &[(Option<i64>, &str)]) -> StructuredLyrics {
        StructuredLyrics {
            kind: Some(kind.into()),
            synced: Some(synced),
            line: lines.iter().map(|(s, v)| crate::client::LyricLine { start: *s, end: None, value: v.to_string() }).collect(),
            ..Default::default()
        }
    }

    fn in_layer(l: &Lyrics, at: usize) -> Vec<Option<&str>> {
        l.lines.iter().map(|x| x.layers.get(at).and_then(|t| t.as_deref())).collect()
    }

    fn named(kind: &str, lang: &str, synced: bool, lines: &[(Option<i64>, &str)]) -> StructuredLyrics {
        StructuredLyrics { lang: Some(lang.into()), ..layer(kind, synced, lines) }
    }

    #[test]
    fn each_line_carries_its_translation_and_pronunciation_by_time() {
        let main = layer("main", true, &[(Some(1000), "오빤 강남 스타일"), (Some(3000), ""), (Some(5000), "강남 스타일"), (Some(9000), "낮에는")]);
        let translation = layer("translation", true, &[(Some(1000), "Oppa is Gangnam style"), (Some(5100), "Gangnam style"), (Some(20000), "far from any line")]);
        let roman = layer("pronunciation", true, &[(Some(900), "oppan gangnam"), (Some(1400), "seutail"), (Some(5000), " "), (Some(9000), "naj-eneun")]);
        let l = from_structured(vec![roman, main, translation]).unwrap();
        assert_eq!(texts(&l), ["오빤 강남 스타일", "", "강남 스타일", "낮에는"]);
        assert_eq!(l.layers, [LyricLayer { kind: LayerKind::Translation, lang: "xxx".into() }, LyricLayer { kind: LayerKind::Pronunciation, lang: "xxx".into() }], "translations first");
        assert_eq!(in_layer(&l, 0), [Some("Oppa is Gangnam style"), None, Some("Gangnam style"), None]);
        assert_eq!(in_layer(&l, 1), [Some("oppan gangnam seutail"), None, None, Some("naj-eneun")]);
    }

    #[test]
    fn every_language_is_kept_once() {
        let main = layer("main", true, &[(Some(1000), "Hola"), (Some(4000), "Adiós")]);
        let l = from_structured(vec![
            main,
            named("translation", "EN", true, &[(Some(1000), "Hello"), (Some(4000), "Goodbye")]),
            named("pronunciation", "ja-Latn", true, &[(Some(1000), "o-la")]),
            named("translation", "fr", true, &[(Some(1000), "Salut"), (Some(4000), "Adieu")]),
            named("translation", "en", false, &[(None, "Hi"), (None, "Bye")]),
            named("translation", "de", true, &[(Some(60000), "Hallo")]),
        ])
        .unwrap();
        let langs: Vec<(LayerKind, &str)> = l.layers.iter().map(|x| (x.kind, x.lang.as_str())).collect();
        assert_eq!(langs, [(LayerKind::Translation, "en"), (LayerKind::Translation, "fr"), (LayerKind::Pronunciation, "ja-latn")]);
        assert_eq!(in_layer(&l, 0), [Some("Hello"), Some("Goodbye")]);
        assert_eq!(in_layer(&l, 1), [Some("Salut"), Some("Adieu")]);
        assert_eq!(in_layer(&l, 2), [Some("o-la"), None]);
    }

    #[test]
    fn languages_are_named_in_themselves() {
        assert_eq!(language_code("spa").as_deref(), Some("es"));
        assert_eq!(language_code("es-MX").as_deref(), Some("es"));
        assert_eq!(language_code("ja-latn").as_deref(), Some("ja"));
        assert_eq!(language_code("xxx"), None);
        assert_eq!(language_code("tlh").as_deref(), Some("tlh"), "unknown codes pass through");
        assert_eq!(native_language_name("fre"), Some("Français"));
        assert_eq!(native_language_name("en"), Some("English"));
        assert_eq!(native_language_name("xxx"), None);
        assert_eq!(native_language_name("tlh"), None);
    }

    #[test]
    fn untimed_layers_pair_by_order_only_when_they_match() {
        let main = layer("main", false, &[(None, "Uno"), (None, ""), (None, "Dos")]);
        let l = from_structured(vec![main.clone(), layer("translation", false, &[(None, "One"), (None, "Two")])]).unwrap();
        assert_eq!(in_layer(&l, 0), [Some("One"), None, Some("Two")]);
        let l = from_structured(vec![main, layer("translation", false, &[(None, "One")])]).unwrap();
        assert!(l.layers.is_empty() && l.lines.iter().all(|x| x.layers.is_empty()));
    }

    #[test]
    fn the_second_line_stays_with_the_main_part() {
        let mut line = LyricLine::plain(Some(0), "Hold me (hold me)");
        line.layers = vec![Some("Tiens-moi".into())];
        let parts = line.parts().unwrap();
        assert_eq!(parts.main.layers, [Some("Tiens-moi".to_string())]);
        assert!(parts.backing.layers.is_empty());
    }

    #[test]
    fn stored_entries_read_tidied() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path().to_path_buf(), DEFAULT_MAX_BYTES);
        cache.put("tag", Some(&plain(&["[au: instrumental]"])));
        assert_eq!(cache.get("tag").map(|(l, _)| l), Some(None));
    }

    #[test]
    fn trims_to_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path().to_path_buf(), 2_000);
        let lyrics = Lyrics { synced: false, lines: vec![LyricLine::plain(None, "x".repeat(400))], layers: Vec::new() };
        for i in 0..20 {
            cache.put(&i.to_string(), Some(&lyrics));
        }
        assert!(cache.usage() <= 2_000, "{}", cache.usage());
    }

    fn pace() -> LyricPace {
        LyricPace { fill_chars_per_s: 10.0, line_max_s: 6.0, move_lead_s: 0.3, overlap_min_s: 0.5, gap_min_s: 5.0 }
    }

    fn timed(start: u32, words: &[(u32, Option<u32>)]) -> LineTiming {
        LineTiming { start_ms: start, end_ms: None, words: words.to_vec(), blank: false, chars: 10 }
    }

    #[test]
    fn a_held_last_word_keeps_its_line_in_focus_and_lights_the_next_with_it() {
        let p = pace();
        let lines = [timed(0, &[(0, Some(900)), (1_000, Some(4_000))]), timed(3_000, &[(3_000, Some(3_500))]), timed(8_000, &[])];
        assert_eq!(held_until_ms(&lines, 0, &p), Some(4_000));
        let shown = shown_line(&lines, 3_200, false, &p);
        assert_eq!(shown, 1);
        assert_eq!(focus_line(&lines, shown, 3_200, &p), 0);
        assert_eq!(co_lit_lines(&lines, 0, shown, 3_200), [1]);
        assert_eq!(focus_line(&lines, shown, 4_100, &p), 1, "the hold is over");
    }

    #[test]
    fn the_list_moves_on_once_a_line_has_filled_and_pauses_get_rows() {
        let p = pace();
        let mut slow = timed(0, &[]);
        slow.chars = 40;
        let lines = [slow, timed(2_000, &[(2_000, Some(2_400))]), timed(9_000, &[])];
        assert_eq!(lines[0].fill_ms(2_000, true, &p), 2_000, "the pace can't outrun the next line");
        assert_eq!(leave_ms(&lines, 0, false, &p), Some(1_700));
        assert_eq!(leave_ms(&lines, 0, true, &p), Some(2_000));
        assert_eq!(pauses(&lines, false, &p), (false, vec![None, Some(2_400), None]));
        assert_eq!(pauses(&[LineTiming::gap(0), timed(6_000, &[])], false, &p).0, false);
        assert!(pauses(&[timed(6_000, &[])], false, &p).0, "a late first line");
    }

    #[test]
    fn letters_roll_one_by_one_only_outside_joined_scripts() {
        let (a, b) = last_word("we go  ");
        assert_eq!(loose_letters("we go  ", a, b), Some(vec![(3, 4), (4, 5)]));
        let arabic = "سلام";
        assert_eq!(loose_letters(arabic, 0, arabic.len()), None);
    }
}
