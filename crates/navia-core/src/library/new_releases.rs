
use crate::client::Album;
use crate::error::Result;

use super::Library;
use super::extras::civil_from_days;

pub const NEW_RELEASES_DAYS: i64 = 183;
pub const NEW_RELEASES_LIMIT: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub struct NewReleases<T> {
    pub albums: Vec<T>,
    pub year: Option<i32>,
}

impl<T> Default for NewReleases<T> {
    fn default() -> Self {
        NewReleases { albums: Vec::new(), year: None }
    }
}

pub struct Facts {
    pub release_day: Option<i64>,
    pub year: Option<i32>,
    pub added: i64,
}

pub fn year_of_day(day: i64) -> i32 {
    civil_from_days(day).0 as i32
}

pub fn pick<T>(albums: impl IntoIterator<Item = T>, facts: impl Fn(&T) -> Facts, today: i64) -> NewReleases<T> {
    let this_year = year_of_day(today);
    let recent: Vec<(Facts, T)> = albums
        .into_iter()
        .map(|a| (facts(&a), a))
        .filter(|(f, _)| f.year.is_none_or(|y| y <= 0 || y >= this_year - 1))
        .collect();
    if recent.iter().any(|(f, _)| f.release_day.is_some()) {
        let mut dated: Vec<(i64, i64, T)> = recent
            .into_iter()
            .filter_map(|(f, a)| f.release_day.filter(|day| (0..=NEW_RELEASES_DAYS).contains(&(today - day))).map(|day| (day, f.added, a)))
            .collect();
        dated.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        return NewReleases { albums: dated.into_iter().take(NEW_RELEASES_LIMIT).map(|(_, _, a)| a).collect(), year: None };
    }
    let mut this: Vec<(i64, T)> = recent.into_iter().filter(|(f, _)| f.year == Some(this_year)).map(|(f, a)| (f.added, a)).collect();
    if this.is_empty() {
        return NewReleases::default();
    }
    this.sort_by(|a, b| b.0.cmp(&a.0));
    NewReleases { albums: this.into_iter().take(NEW_RELEASES_LIMIT).map(|(_, a)| a).collect(), year: Some(this_year) }
}

pub fn facts(album: &Album) -> Facts {
    let added = album.created.as_deref().and_then(crate::queue_sync::parse_iso8601_ms).map_or(0, |ms| ms as i64);
    Facts { release_day: crate::upcoming::release_day(album), year: album.year, added }
}

impl Library {
    pub fn new_releases(&self, today: i64, libraries: Option<&[String]>) -> Result<NewReleases<Album>> {
        let from = year_of_day(today) - 1;
        let albums = self.albums_since_year(from, libraries)?;
        Ok(pick(albums, facts, today))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ItemDate;
    use crate::smart_editor::preview::days_from_iso;

    fn day(iso: &str) -> i64 {
        days_from_iso(iso).unwrap()
    }

    fn album(id: &str, year: Option<i32>, original: Option<&str>, release: Option<&str>, added: &str) -> Album {
        let date = |iso: Option<&str>| {
            iso.map(|s| {
                let p: Vec<i32> = s.split('-').map(|n| n.parse().unwrap()).collect();
                ItemDate { year: Some(p[0]), month: Some(p[1]), day: Some(p[2]) }
            })
        };
        Album { id: id.into(), year, original_release_date: date(original), release_date: date(release), created: Some(format!("{added}T12:00:00Z")), ..Default::default() }
    }

    fn ids(found: &NewReleases<Album>) -> Vec<&str> {
        found.albums.iter().map(|a| a.id.as_str()).collect()
    }

    #[test]
    fn a_reissue_counts_from_its_first_release() {
        let today = day("2026-12-04");
        let reissue = album("reissue", Some(2026), Some("1994-03-01"), Some("2026-11-20"), "2026-11-21");
        let fresh = album("fresh", Some(2026), None, Some("2026-11-13"), "2026-11-14");
        let found = pick(vec![reissue, fresh], facts, today);
        assert_eq!(ids(&found), ["fresh"]);
        assert_eq!(found.year, None);
    }

    #[test]
    fn the_window_ends_after_its_last_day_and_future_dates_wait() {
        let today = day("2026-12-04");
        let edge = |n: i64, id: &str| {
            let (y, m, d) = civil_from_days(today - n);
            album(id, Some(y as i32), None, Some(&format!("{y:04}-{m:02}-{d:02}")), "2026-12-01")
        };
        let soon = album("soon", Some(2026), None, Some("2026-12-11"), "2026-12-01");
        let found = pick(vec![edge(NEW_RELEASES_DAYS, "last"), edge(NEW_RELEASES_DAYS + 1, "gone"), edge(0, "today"), soon], facts, today);
        assert_eq!(ids(&found), ["today", "last"]);
    }

    #[test]
    fn years_alone_give_this_years_albums_newest_added_first() {
        let today = day("2026-12-04");
        let albums = vec![
            album("old", Some(2025), None, None, "2026-12-03"),
            album("first", Some(2026), None, None, "2026-02-01"),
            album("second", Some(2026), None, None, "2026-11-01"),
            album("classic", Some(1994), Some("1994-03-01"), None, "2026-12-02"),
        ];
        let found = pick(albums, facts, today);
        assert_eq!(ids(&found), ["second", "first"]);
        assert_eq!(found.year, Some(2026));
    }

    #[test]
    fn nothing_without_dates_or_this_years_albums() {
        let today = day("2026-12-04");
        let found = pick(vec![album("undated", None, None, None, "2026-12-03"), album("old", Some(2025), None, None, "2026-12-03")], facts, today);
        assert!(found.albums.is_empty() && found.year.is_none());
    }
}
