
use std::collections::{HashMap, HashSet};

use crate::client::Album;
use crate::client::models::NamedRef;
use crate::song_filters::{FilterId, FilterKind, FilterOption, FilterSource, FilterSpec, FilterState, FilterValue, OptionLabel, list, n_};

pub const ALBUM_FILTERS: [FilterSpec; 2] = [
    list(FilterId::Genre, n_("Genre"), true, false, Some(n_("Find Genres"))),
    FilterSpec { id: FilterId::Favorite, label: n_("Favorites"), main: true, kind: FilterKind::Toggle },
];

pub(crate) fn album_genres(a: &Album) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in a.genres.iter().map(|g: &NamedRef| g.name.trim()) {
        if !g.is_empty() && !out.iter().any(|n| n == g) {
            out.push(g.to_owned());
        }
    }
    if out.is_empty()
        && let Some(g) = a.genre.as_deref().map(str::trim).filter(|g| !g.is_empty())
    {
        out.push(g.to_owned());
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct AlbumFilterIndex {
    albums: Vec<(String, Vec<u32>)>,
    names: Vec<String>,
    pub favorites_off: bool,
}

impl AlbumFilterIndex {
    pub fn add(&mut self, a: &Album, names: &mut HashMap<String, u32>) {
        let genres = album_genres(a)
            .into_iter()
            .map(|g| {
                *names.entry(g).or_insert_with_key(|g| {
                    self.names.push(g.clone());
                    (self.names.len() - 1) as u32
                })
            })
            .collect();
        self.albums.push((a.id.clone(), genres));
    }

    pub fn available(&self) -> Vec<FilterId> {
        ALBUM_FILTERS
            .iter()
            .map(|f| f.id)
            .filter(|&id| match id {
                FilterId::Genre => self.albums.iter().any(|(_, g)| !g.is_empty()),
                FilterId::Favorite => !self.favorites_off && !self.albums.is_empty(),
                _ => false,
            })
            .collect()
    }

    pub fn options(&self, id: FilterId) -> Vec<FilterOption> {
        if id != FilterId::Genre {
            return Vec::new();
        }
        let mut n: HashMap<u32, u32> = HashMap::new();
        for (_, genres) in &self.albums {
            for &g in genres {
                *n.entry(g).or_default() += 1;
            }
        }
        let mut all: Vec<(u32, u32)> = n.into_iter().collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| self.names[a.0 as usize].to_lowercase().cmp(&self.names[b.0 as usize].to_lowercase())));
        all.into_iter().map(|(g, count)| FilterOption { value: self.names[g as usize].clone(), label: OptionLabel::Text(self.names[g as usize].clone()), count }).collect()
    }

    pub fn genre_matches(&self, state: &FilterState) -> Option<HashSet<String>> {
        let Some(FilterValue::List(picked)) = state.get(FilterId::Genre) else { return None };
        Some(self.albums.iter().filter(|(_, genres)| genres.iter().any(|&g| picked.iter().any(|p| *p == self.names[g as usize]))).map(|(id, _)| id.clone()).collect())
    }
}

impl FilterSource for AlbumFilterIndex {
    fn available(&self) -> Vec<FilterId> {
        AlbumFilterIndex::available(self)
    }
    fn options(&self, id: FilterId, _now_ms: u64) -> Vec<FilterOption> {
        AlbumFilterIndex::options(self, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn album(id: &str, genres: &[&str], genre: Option<&str>) -> Album {
        serde_json::from_value(json!({"id": id, "name": id, "genre": genre, "genres": genres.iter().map(|g| json!({"name": g})).collect::<Vec<_>>()})).unwrap()
    }

    #[test]
    fn genres_count_albums_and_match_any_picked() {
        let mut index = AlbumFilterIndex::default();
        let mut names = HashMap::new();
        index.add(&album("a", &["Rock", "Pop"], None), &mut names);
        index.add(&album("b", &[], Some("Rock")), &mut names);
        index.add(&album("c", &[], None), &mut names);
        assert_eq!(index.available(), [FilterId::Genre, FilterId::Favorite]);
        assert_eq!(index.options(FilterId::Genre).iter().map(|o| (o.value.as_str(), o.count)).collect::<Vec<_>>(), [("Rock", 2), ("Pop", 1)]);
        let mut s = FilterState::default();
        assert_eq!(index.genre_matches(&s), None);
        s.toggle_choice(FilterId::Genre, "Pop");
        assert_eq!(index.genre_matches(&s), Some(HashSet::from(["a".to_string()])));
        s.toggle_choice(FilterId::Genre, "Rock");
        assert_eq!(index.genre_matches(&s).map(|m| m.len()), Some(2));
    }

    #[test]
    fn no_genres_hides_the_genre_filter() {
        let mut index = AlbumFilterIndex::default();
        index.add(&album("c", &[], None), &mut HashMap::new());
        assert_eq!(index.available(), [FilterId::Favorite]);
        assert!(AlbumFilterIndex::default().available().is_empty());
    }
}
