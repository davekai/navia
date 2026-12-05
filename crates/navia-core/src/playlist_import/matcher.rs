//! finding another service's songs in the local library, strictly: a missing song is better than
//! the wrong one.
//!
//! 1. ISRC: the library songs carrying the track's ISRC, when the lengths agree.
//! 2. album context: once songs of one source album matched confidently, its other songs are
//!    looked for on that library album first, where a looser title is enough.
//! 3. strict fuzzy: the same title once decorations are off, the same tags ([`Version`]), one
//!    artist in common, and a length within a tight window, wider only for a radio edit or a
//!    clean/explicit label.
//!
//! among several library copies of one song: the same edition, then the original album over a
//! compilation, then the closest length, then the best quality.

use std::collections::{HashMap, HashSet};

use super::SourceTrack;
use super::version::{Cut, Version};
use crate::client::Song;
use crate::lanyard::matching::{album_key, bare_title, key, names};
use crate::library::Library;

/// seconds: the window every match must fit, a percentage of long songs.
const TIGHT_S: f64 = 5.0;
const TIGHT_SHARE: f64 = 0.03;
/// a radio edit or single version against the album cut.
const EDIT_S: f64 = 75.0;
const EDIT_SHARE: f64 = 0.30;
/// clean against explicit.
const RATING_S: f64 = 10.0;
/// a radio edit against another cut is offered as unsure up to this share of the length apart.
const EDIT_LOOSE_SHARE: f64 = 0.5;
/// past the window but within this, a song is only offered as unsure.
const LOOSE_S: f64 = 15.0;
const LOOSE_SHARE: f64 = 0.08;
/// an ISRC is shared by edits and remasters, but not by an extended cut minutes longer.
const ISRC_S: f64 = 15.0;
const ISRC_SHARE: f64 = 0.10;
/// the same album and title within this many seconds counts as exact.
const SAME_ALBUM_S: f64 = 2.0;
/// candidates read per title search.
const SEARCH_LIMIT: u32 = 60;
/// candidates offered for an unsure match.
pub const CANDIDATES: usize = 3;
const VARIOUS_ARTISTS: &str = "various artists";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Confidence {
    Unsure,
    Likely,
    Exact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    /// the same ISRC.
    Isrc,
    /// the same ISRC, but the lengths differ.
    IsrcLengthDiffers,
    /// the same title, artist and album, and the same length.
    SameAlbum,
    /// the same title and artist, and a length within the window.
    TitleArtistLength,
    /// on the library album where this playlist's other songs from that album are.
    AlbumContext,
    /// the title only agrees without its bracketed part.
    LooseTitle,
    /// only another credited artist is in common.
    OtherArtist,
    /// the lengths differ more than the window allows.
    LengthDiffers,
    /// the source credits a guest the library's song doesn't name: maybe another version.
    GuestDiffers,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub rowid: u32,
    pub song: Song,
    pub confidence: Confidence,
    pub reason: Reason,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackMatch {
    /// the library's song, an unsure one is a suggestion the listener confirms.
    pub found: Option<Candidate>,
    /// the best few, for an unsure match.
    pub candidates: Vec<Candidate>,
}

impl TrackMatch {
    pub fn confidence(&self) -> Option<Confidence> {
        self.found.as_ref().map(|c| c.confidence)
    }
}

/// a source track taken apart once.
struct Wanted {
    version: Version,
    artists: Vec<String>,
    album: String,
    album_full: String,
    duration_s: Option<f64>,
}

impl Wanted {
    fn new(track: &SourceTrack) -> Self {
        let mut artists: Vec<String> = Vec::new();
        for credit in &track.artists {
            for name in names(credit) {
                if !artists.contains(&name) {
                    artists.push(name);
                }
            }
        }
        Self {
            version: Version::parse(&track.title).with_album(&track.album),
            artists,
            album: album_key(&track.album),
            album_full: key(&track.album),
            duration_s: track.duration_s.filter(|d| *d > 0).map(f64::from),
        }
    }
}

/// a library song's artists, first credited first.
fn song_artists(song: &Song) -> Vec<String> {
    let mut out: Vec<String> = song.artists.iter().map(|a| key(&a.name)).filter(|a| !a.is_empty()).collect();
    for credit in [song.display_artist.as_deref(), song.artist.as_deref()].into_iter().flatten() {
        for n in names(credit) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

fn window(d: f64, seconds: f64, share: f64) -> f64 {
    seconds.max(d * share)
}

/// the length window for these two cuts.
fn length_window(d: f64, ours: Cut, theirs: Cut) -> f64 {
    let tight = window(d, TIGHT_S, TIGHT_SHARE);
    if ours == Cut::Edit || theirs == Cut::Edit {
        window(d, EDIT_S, EDIT_SHARE)
    } else if ours == Cut::Rating || theirs == Cut::Rating {
        tight.max(RATING_S)
    } else {
        tight
    }
}

/// how a library song fits, under the strict rules or, on the source album's library album, the looser title rule.
fn judge(w: &Wanted, song: &Song, on_album: bool) -> Option<(Confidence, Reason)> {
    let album = song.album.as_deref().unwrap_or_default();
    let v = Version::parse(&song.title).with_album(album);
    if !w.version.same_recording(&v) {
        return None;
    }
    let strict_title = v.core == w.version.core;
    let loose_title = v.bare == w.version.bare || v.core == w.version.bare || v.bare == w.version.core;
    if !strict_title && !loose_title {
        return None;
    }
    let ours = song_artists(song);
    let (Some(their_first), Some(our_first)) = (w.artists.first(), ours.first()) else { return None };
    let strong_artist = ours.contains(their_first) || w.artists.contains(our_first);
    if !strong_artist && !ours.iter().any(|a| w.artists.contains(a)) {
        return None;
    }
    let (within, diff) = match (w.duration_s, song.duration.filter(|s| *s > 0)) {
        (Some(d), Some(s)) => {
            let diff = (d - s as f64).abs();
            let allowed = length_window(d, v.cut, w.version.cut);
            // a radio edit against another cut is offered, unsure, up to half the length apart.
            let edit = v.cut == Cut::Edit || w.version.cut == Cut::Edit;
            let loose = if edit { d * EDIT_LOOSE_SHARE } else { window(d, LOOSE_S, LOOSE_SHARE) };
            if diff > allowed.max(loose) {
                return None;
            }
            (diff <= allowed, Some(diff))
        }
        _ => (true, None),
    };
    let title_ok = strict_title || on_album;
    let credited = key(&format!("{} {} {} {}", song.title, song.artist.as_deref().unwrap_or_default(), song.display_artist.as_deref().unwrap_or_default(), song.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(" ")));
    let guests_named = w.version.guests.iter().all(|g| credited.contains(g.as_str()));
    if title_ok && strong_artist && within && guests_named {
        let same_album = !w.album.is_empty() && album_key(album) == w.album;
        if same_album && strict_title && diff.is_some_and(|d| d <= SAME_ALBUM_S) {
            return Some((Confidence::Exact, Reason::SameAlbum));
        }
        return Some((Confidence::Likely, if on_album { Reason::AlbumContext } else { Reason::TitleArtistLength }));
    }
    let reason = if !title_ok {
        Reason::LooseTitle
    } else if !strong_artist {
        Reason::OtherArtist
    } else if !within {
        Reason::LengthDiffers
    } else {
        Reason::GuestDiffers
    };
    Some((Confidence::Unsure, reason))
}

/// facts about library albums asked for during one import.
#[derive(Default)]
struct Albums {
    compilation: HashMap<String, bool>,
}

impl Albums {
    fn is_compilation(&mut self, db: &Library, song: &Song) -> bool {
        let Some(id) = song.album_id.as_deref() else { return false };
        if let Some(known) = self.compilation.get(id) {
            return *known;
        }
        let found = db.album(id).ok().flatten().is_some_and(|a| {
            a.is_compilation == Some(true) || a.release_types.iter().any(|t| t.eq_ignore_ascii_case("compilation")) || a.artist.as_deref().is_some_and(|ar| key(ar) == VARIOUS_ARTISTS)
        });
        self.compilation.insert(id.to_string(), found);
        found
    }
}

/// best first: confidence, the same edition, the same album, the same cut, not a compilation,
/// the closest length, then quality and plays.
fn rank(db: &Library, albums: &mut Albums, w: &Wanted, c: &Candidate) -> impl Ord + use<> {
    let album = c.song.album.as_deref().unwrap_or_default();
    let same_edition = !w.album_full.is_empty() && key(album) == w.album_full;
    let same_album = !w.album.is_empty() && album_key(album) == w.album;
    let same_cut = Version::parse(&c.song.title).cut == w.version.cut;
    let original = !albums.is_compilation(db, &c.song);
    // two seconds apart counts as the same length.
    let closeness = match (w.duration_s, c.song.duration) {
        (Some(d), Some(s)) => -(((d - s as f64).abs() / 2.0).round() as i64),
        _ => 0,
    };
    let s = &c.song;
    let lossless = s.suffix.as_deref().is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "flac" | "alac" | "wav" | "aiff" | "aif" | "ape" | "wv" | "dsf")) || s.bit_depth.is_some_and(|b| b > 0);
    let quality = (lossless, s.bit_depth.unwrap_or(0), s.sampling_rate.unwrap_or(0), s.bit_rate.unwrap_or(0));
    (c.confidence, same_edition, same_album, same_cut, original, closeness, quality, s.play_count.unwrap_or(0), std::cmp::Reverse(c.rowid))
}

fn best(db: &Library, albums: &mut Albums, w: &Wanted, mut found: Vec<Candidate>) -> TrackMatch {
    let mut seen = HashSet::new();
    found.retain(|c| seen.insert(c.rowid));
    let mut ranked: Vec<_> = found.into_iter().map(|c| (rank(db, albums, w, &c), c)).collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0));
    let mut list: Vec<Candidate> = ranked.into_iter().map(|(_, c)| c).collect();
    let Some(top) = list.first().cloned() else { return TrackMatch::default() };
    let candidates = if top.confidence == Confidence::Unsure {
        list.truncate(CANDIDATES);
        list
    } else {
        Vec::new()
    };
    TrackMatch { found: Some(top), candidates }
}

/// ISRC hits and title searches for one track.
fn candidates(db: &Library, track: &SourceTrack, w: &Wanted) -> Vec<Candidate> {
    let mut out = Vec::new();
    if let Some(isrc) = track.isrc.as_deref().map(str::trim).filter(|i| !i.is_empty()) {
        for (rowid, song, _) in db.songs_with_isrc(&[isrc.to_string()]).unwrap_or_default() {
            let off = match (w.duration_s, song.duration.filter(|s| *s > 0)) {
                (Some(d), Some(s)) => (d - s as f64).abs() > window(d, ISRC_S, ISRC_SHARE),
                _ => false,
            };
            let (confidence, reason) = if off { (Confidence::Unsure, Reason::IsrcLengthDiffers) } else { (Confidence::Exact, Reason::Isrc) };
            out.push(Candidate { rowid, song, confidence, reason });
        }
    }
    let artist = w.artists.first().cloned().unwrap_or_default();
    // the title as written too: the index splits "Don't" where the key joins it.
    let mut titles = vec![w.version.core.clone(), bare_title(&track.title).to_string()];
    if w.version.bare != w.version.core {
        titles.push(w.version.bare.clone());
    }
    let mut songs: Vec<(u32, Song)> = Vec::new();
    for t in &titles {
        songs.extend(db.songs_titled_by(t, &artist, SEARCH_LIMIT).unwrap_or_default());
    }
    if songs.is_empty() {
        // the artist spelled another way ("P!nk"): the title alone, still judged by artist.
        for t in &titles {
            songs.extend(db.songs_titled(t, SEARCH_LIMIT).unwrap_or_default());
        }
    }
    for (rowid, song) in songs {
        if let Some((confidence, reason)) = judge(w, &song, false) {
            out.push(Candidate { rowid, song, confidence, reason });
        }
    }
    out
}

/// the source album a track belongs to, for album context.
fn album_group(track: &SourceTrack) -> Option<String> {
    let album = album_key(&track.album);
    if album.is_empty() {
        return None;
    }
    Some(match &track.album_id {
        Some(id) if !id.is_empty() => format!("id:{id}"),
        _ => format!("{album}\u{1}{}", track.artists.first().map(|a| key(a)).unwrap_or_default()),
    })
}

/// matches every track. `on_track` hears each track as it's matched, and again for the few that
/// album context changes afterwards, the last call for an index is its match.
pub fn match_tracks(db: &Library, tracks: &[SourceTrack], mut on_track: impl FnMut(usize, &TrackMatch)) -> Vec<TrackMatch> {
    let mut albums = Albums::default();
    let wanted: Vec<Wanted> = tracks.iter().map(Wanted::new).collect();
    let mut out: Vec<TrackMatch> = Vec::with_capacity(tracks.len());
    for (i, (track, w)) in tracks.iter().zip(&wanted).enumerate() {
        let found = best(db, &mut albums, w, candidates(db, track, w));
        on_track(i, &found);
        out.push(found);
    }
    // album context: library albums holding confident matches, per source album.
    let mut anchors: HashMap<String, Vec<String>> = HashMap::new();
    let mut members: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, track) in tracks.iter().enumerate() {
        let Some(group) = album_group(track) else { continue };
        members.entry(group.clone()).or_default().push(i);
        if let Some(c) = out[i].found.as_ref().filter(|c| c.confidence >= Confidence::Likely)
            && let Some(album) = c.song.album_id.clone()
        {
            let list = anchors.entry(group).or_default();
            if !list.contains(&album) {
                list.push(album);
            }
        }
    }
    for (group, indexes) in members {
        let Some(on) = anchors.get(&group).filter(|_| indexes.len() > 1) else { continue };
        let library: Vec<(u32, Song)> = on.iter().flat_map(|album| db.album_rows(album).unwrap_or_default()).collect();
        for i in indexes {
            let current = &out[i];
            let settled = current.found.as_ref().is_some_and(|c| c.confidence == Confidence::Exact || (c.confidence == Confidence::Likely && c.song.album_id.as_ref().is_some_and(|a| on.contains(a))));
            if settled {
                continue;
            }
            let w = &wanted[i];
            let mut found: Vec<Candidate> = library.iter().filter_map(|(rowid, song)| judge(w, song, true).map(|(confidence, reason)| Candidate { rowid: *rowid, song: song.clone(), confidence, reason })).collect();
            if found.iter().all(|c| current.found.as_ref().is_some_and(|f| c.confidence < f.confidence)) {
                continue;
            }
            found.extend(current.found.iter().cloned());
            found.extend(current.candidates.iter().cloned());
            let better = best(db, &mut albums, w, found);
            if better != out[i] {
                on_track(i, &better);
                out[i] = better;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(title: &str, artist: &str, album: &str, secs: u32) -> Wanted {
        Wanted::new(&SourceTrack { title: title.into(), artists: vec![artist.into()], album: album.into(), duration_s: Some(secs), ..Default::default() })
    }

    fn song(title: &str, artist: &str, album: &str, secs: i64) -> Song {
        Song { id: title.into(), title: title.into(), artist: Some(artist.into()), album: Some(album.into()), duration: Some(secs), ..Default::default() }
    }

    #[test]
    fn strict_rules() {
        let want = w("Song - 2011 Remaster", "Main", "The Album (Deluxe)", 200);
        assert_eq!(judge(&want, &song("Song", "Main", "The Album", 201), false), Some((Confidence::Exact, Reason::SameAlbum)));
        assert_eq!(judge(&want, &song("Song (Remastered)", "Main feat. Guest", "Best Of", 204), false), Some((Confidence::Likely, Reason::TitleArtistLength)));
        let with_guest = w("Song (feat. Guest)", "Main", "The Album", 200);
        assert_eq!(judge(&with_guest, &song("Song", "Main feat. Guest", "The Album", 200), false), Some((Confidence::Exact, Reason::SameAlbum)), "the guest in the artist credit");
        assert_eq!(judge(&want, &song("Song", "Main", "Best Of", 212), false), Some((Confidence::Unsure, Reason::LengthDiffers)), "past 5 s, within 15 s");
        assert_eq!(judge(&want, &song("Song", "Main", "Best Of", 230), false), None, "another cut");
        assert_eq!(judge(&want, &song("Song (Live)", "Main", "The Album", 200), false), None);
        assert_eq!(judge(&want, &song("Song", "Main", "Live at the Hall", 200), false), None);
        assert_eq!(judge(&want, &song("Song", "Someone", "The Album", 200), false), None);
        assert_eq!(judge(&want, &song("Song (Acoustic)", "Main", "The Album", 200), false), None);
        assert_eq!(judge(&want, &song("Song - Sped Up", "Main", "The Album", 200), false), None);
        let duet = w("Song", "Main, Guest", "The Album", 200);
        assert_eq!(judge(&duet, &song("Song", "Guest", "The Album", 200), false).map(|j| j.0), Some(Confidence::Exact), "the guest first on our side");
        assert_eq!(judge(&duet, &song("Song", "Other & Guest", "The Album", 200), false), Some((Confidence::Unsure, Reason::OtherArtist)), "only a second credit in common");
    }

    #[test]
    fn soft_labels_widen_the_window() {
        let edit = w("Song (Radio Edit)", "Main", "Single", 215);
        assert_eq!(judge(&edit, &song("Song", "Main", "Album", 262), false).map(|j| j.0), Some(Confidence::Likely), "47 s shorter as a radio edit");
        let plain = w("Song", "Main", "Single", 215);
        assert_eq!(judge(&plain, &song("Song", "Main", "Album", 262), false), None, "without the label it's another cut");
        let clean = w("Song (Clean)", "Main", "A", 200);
        assert_eq!(judge(&clean, &song("Song [Explicit]", "Main", "A", 208), false).map(|j| j.0), Some(Confidence::Likely));
    }

    #[test]
    fn extended_cuts_only_by_length() {
        let plain = w("Careless Whisper", "George Michael", "The Final", 300);
        assert_eq!(judge(&plain, &song("Careless Whisper", "George Michael", "Make It Big", 392), false), None, "the long album cut");
        assert_eq!(judge(&plain, &song("Careless Whisper - Extended Mix", "George Michael", "EP", 390), false), None);
        assert!(judge(&plain, &song("Careless Whisper - Remastered", "George Michael", "EP", 303), false).is_some());
        let extended = w("Careless Whisper (Extended Mix)", "George Michael", "EP", 390);
        assert!(judge(&extended, &song("Careless Whisper", "George Michael", "Make It Big", 392), false).is_some(), "the same recording without the label");
        assert_eq!(judge(&extended, &song("Careless Whisper - Remastered", "George Michael", "EP", 303), false), None);
    }

    #[test]
    fn a_guest_the_library_doesnt_credit_leaves_it_unsure() {
        let want = w("expectations (feat. Chappell Roan)", "Olivia Rodrigo", "", 224);
        assert_eq!(judge(&want, &song("expectations", "Olivia Rodrigo", "you seem pretty sad", 221), false), Some((Confidence::Unsure, Reason::GuestDiffers)));
        assert_eq!(judge(&want, &song("expectations (feat. Chappell Roan)", "Olivia Rodrigo", "x", 224), false).map(|j| j.0), Some(Confidence::Likely));
        assert_eq!(judge(&want, &song("expectations", "Olivia Rodrigo • Chappell Roan", "x", 224), false).map(|j| j.0), Some(Confidence::Likely), "credited as an artist");
        let edit = w("Pump Up The Jam", "Technotronic", "Pump Up The Jam", 320);
        assert_eq!(judge(&edit, &song("Pump Up The Jam - Edit", "Technotronic", "Hits", 215), false), Some((Confidence::Unsure, Reason::LengthDiffers)), "an edit, offered");
    }

    #[test]
    fn on_the_album_a_loose_title_is_enough() {
        let want = w("Sweet Dreams", "Eurythmics", "Sweet Dreams (Are Made Of This)", 216);
        let lib = song("Sweet Dreams (Are Made of This)", "Eurythmics", "Sweet Dreams (Are Made Of This)", 216);
        assert_eq!(judge(&want, &lib, false), Some((Confidence::Unsure, Reason::LooseTitle)));
        assert_eq!(judge(&want, &lib, true), Some((Confidence::Likely, Reason::AlbumContext)));
    }
}
