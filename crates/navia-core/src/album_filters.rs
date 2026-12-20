//! filters for the Albums page, on the same row and state as [`crate::song_filters`].

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::client::Album;
use crate::client::models::{NamedRef, is_explicit};
use crate::library::discography::{ReleaseSection, release_kind};
use crate::queue_sync::parse_iso8601_ms;
use crate::song_filters::{
    ADDED, EXPLICIT, FilterId, FilterKind, FilterOption, FilterSource, FilterSpec, FilterState, FilterValue, LAST_PLAYED, MatchContext, Name, PLAYS, QUALITY, QuickRange, added_fits, counted, decades, fixed, list, n_,
    played_fits, range_fits, tier_of, tiers_fit,
};

/// in chip order: the main set, then More Filters.
pub const ALBUM_FILTERS: [FilterSpec; 12] = [
    list(FilterId::Genre, n_("Genre"), true, false, Some(n_("Find Genres"))),
    list(FilterId::ReleaseType, n_("Type"), true, false, None),
    FilterSpec { id: FilterId::Year, label: n_("Year"), main: true, kind: FilterKind::Range { digits: 4 } },
    FilterSpec { id: FilterId::Favorite, label: n_("Favorites"), main: true, kind: FilterKind::Toggle },
    list(FilterId::Plays, n_("Plays"), true, true, None),
    FilterSpec { id: FilterId::Downloaded, label: n_("Downloaded"), main: true, kind: FilterKind::Toggle },
    list(FilterId::Added, n_("Date Added"), false, true, None),
    list(FilterId::LastPlayed, n_("Last Played"), false, true, None),
    list(FilterId::Quality, n_("Quality"), false, false, None),
    list(FilterId::AlbumArtist, n_("Album Artist"), false, false, Some(n_("Find Album Artists"))),
    list(FilterId::RecordLabel, n_("Record Label"), false, false, Some(n_("Find Record Labels"))),
    list(FilterId::Explicit, n_("Explicit"), false, true, None),
];

const RELEASE_TYPES: [(&str, &str); 3] = [("album", n_("Albums")), ("single", n_("Singles & EPs")), ("compilation", n_("Compilations"))];

fn type_key(kind: ReleaseSection) -> &'static str {
    match kind {
        ReleaseSection::SinglesAndEps => "single",
        ReleaseSection::Compilations => "compilation",
        ReleaseSection::Albums | ReleaseSection::AppearsOn => "album",
    }
}

fn names_of(refs: &[NamedRef]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in refs.iter().map(|r| r.name.trim()) {
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    }
    out
}

pub(crate) fn album_genres(a: &Album) -> Vec<String> {
    let mut out = names_of(&a.genres);
    if out.is_empty()
        && let Some(g) = a.genre.as_deref().map(str::trim).filter(|g| !g.is_empty())
    {
        out.push(g.to_owned());
    }
    out
}

fn album_artists(a: &Album) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let one = a.artist.as_deref().filter(|_| a.artists.is_empty());
    for name in a.artists.iter().map(|r| r.name.as_str()).chain(one).map(str::trim) {
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    }
    out
}

#[derive(Clone, Debug)]
struct Facts {
    rowid: u32,
    genres: Box<[Name]>,
    artists: Box<[Name]>,
    labels: Box<[Name]>,
    kind: ReleaseSection,
    year: Option<i32>,
    starred: bool,
    plays: i64,
    added_ms: Option<u64>,
    played_ms: Option<u64>,
    explicit: bool,
}

/// the song fields an album's quality comes from.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct AlbumSong {
    pub album_id: Option<String>,
    pub suffix: Option<String>,
    pub bit_rate: Option<i32>,
    pub bit_depth: Option<i32>,
    pub sampling_rate: Option<i32>,
}

impl AlbumSong {
    pub(crate) fn tier(&self) -> u8 {
        tier_of(self.suffix.as_deref(), self.bit_rate, self.bit_depth, self.sampling_rate)
    }
}

#[derive(Debug, Default)]
pub struct AlbumFilterIndex {
    albums: Vec<Facts>,
    names: Vec<String>,
    /// the qualities of each album's songs by row id. it takes reading every song, so it comes after the rest
    /// (`Library::read_album_qualities`).
    pub(crate) qualities: OnceLock<HashMap<u32, u8>>,
    pub favorites_off: bool,
}

impl AlbumFilterIndex {
    pub fn add(&mut self, rowid: u32, a: &Album, ids: &mut HashMap<String, Name>) {
        let mut named = |list: Vec<String>| -> Box<[Name]> {
            list.into_iter()
                .map(|n| {
                    *ids.entry(n).or_insert_with_key(|n| {
                        self.names.push(n.clone());
                        (self.names.len() - 1) as Name
                    })
                })
                .collect()
        };
        let (genres, artists, labels) = (named(album_genres(a)), named(album_artists(a)), named(names_of(&a.record_labels)));
        self.albums.push(Facts {
            rowid,
            genres,
            artists,
            labels,
            kind: release_kind(a),
            year: a.year.filter(|&y| y > 0),
            starred: a.starred.as_deref().is_some_and(|v| !v.is_empty()),
            plays: a.play_count.unwrap_or(0),
            added_ms: a.created.as_deref().and_then(parse_iso8601_ms),
            played_ms: a.played.as_deref().and_then(parse_iso8601_ms),
            explicit: is_explicit(a.explicit_status.as_deref()),
        });
    }

    pub fn has_data(&self, id: FilterId) -> bool {
        let any = |f: &dyn Fn(&Facts) -> bool| self.albums.iter().any(f);
        match id {
            FilterId::Genre => any(&|a| !a.genres.is_empty()),
            // without types from the server every release counts as an album.
            FilterId::ReleaseType => any(&|a| a.kind != ReleaseSection::Albums),
            FilterId::Year => any(&|a| a.year.is_some()),
            FilterId::Favorite => !self.favorites_off && !self.albums.is_empty(),
            FilterId::Added => any(&|a| a.added_ms.is_some()),
            FilterId::LastPlayed => any(&|a| a.played_ms.is_some()),
            FilterId::AlbumArtist => any(&|a| !a.artists.is_empty()),
            FilterId::RecordLabel => any(&|a| !a.labels.is_empty()),
            FilterId::Explicit => any(&|a| a.explicit),
            FilterId::Plays | FilterId::Downloaded | FilterId::Quality => !self.albums.is_empty(),
            _ => false,
        }
    }

    pub fn available(&self) -> Vec<FilterId> {
        ALBUM_FILTERS.iter().map(|f| f.id).filter(|&id| self.has_data(id)).collect()
    }

    /// a list filter's choices with their album counts. Quality has none until its songs are read.
    pub fn options(&self, id: FilterId, now_ms: u64) -> Vec<FilterOption> {
        let fixed = |list| fixed(list, |value| self.albums.iter().filter(|a| self.fits(a, id, value, now_ms)).count());
        match id {
            FilterId::Genre => counted(&self.names, self.albums.iter().flat_map(|a| a.genres.iter().copied())),
            FilterId::AlbumArtist => counted(&self.names, self.albums.iter().flat_map(|a| a.artists.iter().copied())),
            FilterId::RecordLabel => counted(&self.names, self.albums.iter().flat_map(|a| a.labels.iter().copied())),
            FilterId::ReleaseType => fixed(&RELEASE_TYPES),
            FilterId::Plays => fixed(&PLAYS),
            FilterId::Added => fixed(&ADDED),
            FilterId::LastPlayed => fixed(&LAST_PLAYED),
            FilterId::Quality => fixed(&QUALITY),
            FilterId::Explicit => fixed(&EXPLICIT),
            _ => Vec::new(),
        }
    }

    pub fn quick_ranges(&self, id: FilterId) -> Vec<QuickRange> {
        if id == FilterId::Year { decades(self.albums.iter().filter_map(|a| a.year)) } else { Vec::new() }
    }

    fn fits(&self, a: &Facts, id: FilterId, value: &str, now_ms: u64) -> bool {
        let named = |list: &[Name]| list.iter().any(|&n| self.names[n as usize] == value);
        match id {
            FilterId::Genre => named(&a.genres),
            FilterId::AlbumArtist => named(&a.artists),
            FilterId::RecordLabel => named(&a.labels),
            FilterId::ReleaseType => type_key(a.kind) == value,
            FilterId::Plays => (value == "never") == (a.plays <= 0),
            FilterId::Added => added_fits(a.added_ms, value, now_ms),
            FilterId::LastPlayed => played_fits(a.played_ms, value, now_ms),
            FilterId::Quality => self.qualities.get().and_then(|q| q.get(&a.rowid)).is_some_and(|&q| tiers_fit(q, value)),
            FilterId::Explicit => (value == "only") == a.explicit,
            _ => false,
        }
    }

    /// row ids of the albums every set filter fits. `ctx.downloaded` holds the albums with a downloaded song.
    pub fn matching(&self, state: &FilterState, ctx: &MatchContext) -> HashSet<u32> {
        let fits = |a: &Facts| {
            state.iter().all(|(id, value)| match (id, value) {
                (FilterId::Favorite, _) => a.starred,
                (FilterId::Downloaded, _) => ctx.downloaded.contains(&a.rowid),
                (_, FilterValue::List(v)) => v.iter().any(|choice| self.fits(a, id, choice, ctx.now_ms)),
                (_, FilterValue::Range { from, to }) => range_fits(id, from, to, a.year.as_slice()),
                (_, FilterValue::On) => true,
            })
        };
        self.albums.iter().filter(|a| fits(a)).map(|a| a.rowid).collect()
    }
}

impl FilterSource for AlbumFilterIndex {
    fn available(&self) -> Vec<FilterId> {
        AlbumFilterIndex::available(self)
    }
    fn options(&self, id: FilterId, now_ms: u64) -> Vec<FilterOption> {
        AlbumFilterIndex::options(self, id, now_ms)
    }
    fn quick_ranges(&self, id: FilterId) -> Vec<QuickRange> {
        AlbumFilterIndex::quick_ranges(self, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn index(albums: &[Value]) -> AlbumFilterIndex {
        let (mut index, mut ids) = (AlbumFilterIndex::default(), HashMap::new());
        for (i, a) in albums.iter().enumerate() {
            index.add(i as u32, &serde_json::from_value(a.clone()).unwrap(), &mut ids);
        }
        index
    }

    fn counts(index: &AlbumFilterIndex, id: FilterId, now_ms: u64) -> Vec<(String, u32)> {
        index.options(id, now_ms).into_iter().map(|o| (o.value, o.count)).collect()
    }

    fn fitting(index: &AlbumFilterIndex, id: FilterId, value: FilterValue, now_ms: u64) -> Vec<u32> {
        let mut state = FilterState::default();
        state.set(id, Some(value));
        let mut found: Vec<u32> = index.matching(&state, &MatchContext { downloaded: &[1].into(), now_ms }).into_iter().collect();
        found.sort_unstable();
        found
    }

    fn pick(values: &[&str]) -> FilterValue {
        FilterValue::List(values.iter().map(|v| v.to_string()).collect())
    }

    #[test]
    fn genres_count_albums() {
        let index = index(&[json!({"id": "a", "genres": [{"name": "Rock"}, {"name": "Pop"}]}), json!({"id": "b", "genre": "Rock"}), json!({"id": "c"})]);
        assert_eq!(counts(&index, FilterId::Genre, 0), [("Rock".into(), 2), ("Pop".into(), 1)]);
    }

    #[test]
    fn only_what_the_library_knows_is_offered() {
        assert!(AlbumFilterIndex::default().available().is_empty());
        let bare = index(&[json!({"id": "a", "name": "a"})]);
        assert_eq!(bare.available(), [FilterId::Favorite, FilterId::Plays, FilterId::Downloaded, FilterId::Quality]);
        let full = index(&[json!({"id": "a", "artist": "Ann", "genre": "Rock", "year": 1999, "created": "2026-01-01T00:00:00Z", "played": "2026-01-02T00:00:00Z", "releaseTypes": ["EP"], "recordLabels": [{"name": "Small Label"}], "explicitStatus": "explicit"})]);
        assert_eq!(full.available(), ALBUM_FILTERS.map(|f| f.id));
    }

    #[test]
    fn types_years_and_labels() {
        let index = index(&[
            json!({"id": "a", "year": 1977, "releaseTypes": ["Album"], "recordLabels": [{"name": "Big"}, {"name": "Big"}], "artists": [{"id": "x", "name": "Ann"}, {"id": "y", "name": "Bob"}]}),
            json!({"id": "b", "year": 1983, "releaseTypes": ["single"], "artist": "Ann"}),
            json!({"id": "c", "releaseTypes": ["album", "compilation"], "recordLabels": [{"name": "Small"}]}),
            json!({"id": "d", "year": 1989}),
        ]);
        assert_eq!(counts(&index, FilterId::ReleaseType, 0), [("album".into(), 2), ("single".into(), 1), ("compilation".into(), 1)]);
        assert_eq!(fitting(&index, FilterId::ReleaseType, pick(&["single", "compilation"]), 0), [1, 2]);
        assert_eq!(index.quick_ranges(FilterId::Year).iter().map(|q| q.label.as_str()).collect::<Vec<_>>(), ["1980s", "1970s"]);
        let years = |from: &str, to: &str| fitting(&index, FilterId::Year, FilterValue::Range { from: from.into(), to: to.into() }, 0);
        assert_eq!(years("1980", "1989"), [1, 3]);
        assert_eq!(years("", "1979"), [0], "an album without a year is in no range");
        assert_eq!(years("19", ""), [0, 1, 2, 3], "a year still being typed narrows nothing");
        assert_eq!(counts(&index, FilterId::RecordLabel, 0), [("Big".into(), 1), ("Small".into(), 1)]);
        assert_eq!(fitting(&index, FilterId::AlbumArtist, pick(&["Ann"]), 0), [0, 1]);
        assert_eq!(fitting(&index, FilterId::Downloaded, FilterValue::On, 0), [1]);
    }

    #[test]
    fn plays_dates_and_explicit() {
        let index = index(&[
            json!({"id": "a", "playCount": 4, "created": "2026-01-01T00:00:00Z", "played": "2026-01-09T00:00:00Z", "explicitStatus": "explicit"}),
            json!({"id": "b", "playCount": 1, "created": "2020-01-01T00:00:00Z", "played": "2021-01-01T00:00:00Z", "explicitStatus": "clean"}),
            json!({"id": "c"}),
        ]);
        let now = parse_iso8601_ms("2026-01-10T00:00:00Z").unwrap();
        assert_eq!(counts(&index, FilterId::Plays, now), [("never".into(), 1), ("played".into(), 2)]);
        assert_eq!(fitting(&index, FilterId::Added, pick(&["30"]), now), [0]);
        assert_eq!(fitting(&index, FilterId::LastPlayed, pick(&["30"]), now), [0]);
        assert_eq!(fitting(&index, FilterId::LastPlayed, pick(&["-365"]), now), [1], "one never played isn't in it");
        assert_eq!(fitting(&index, FilterId::Explicit, pick(&["hide"]), now), [1, 2]);
    }

    #[test]
    fn an_album_has_every_quality_of_its_songs() {
        let index = index(&[json!({"id": "a"}), json!({"id": "b"}), json!({"id": "c"})]);
        assert!(index.options(FilterId::Quality, 0).is_empty(), "nothing is known before the songs are read");
        let song = |suffix: &str, depth: i32| AlbumSong { suffix: Some(suffix.into()), bit_depth: Some(depth), ..Default::default() }.tier();
        index.qualities.set([(0, song("flac", 24) | song("mp3", 0)), (1, song("flac", 16))].into()).unwrap();
        assert_eq!(counts(&index, FilterId::Quality, 0), [("hires".into(), 1), ("lossless".into(), 1), ("lossy".into(), 1)]);
        assert_eq!(fitting(&index, FilterId::Quality, pick(&["lossy"]), 0), [0]);
        assert_eq!(AlbumSong::default().tier(), 0);
    }
}
