
use std::collections::HashSet;

use super::Library;
use super::taste::Taste;
use crate::autoplay::main_artist;
use crate::client::Song;
use crate::error::Result;

pub const INSPIRED_MAX: usize = 27;
pub const INSPIRED_MIN: usize = 3;
pub const INSPIRED_LONGEST: i64 = 15 * 60;
const CHUNK: usize = 100;

pub fn played_lately(taste: &Taste) -> Vec<u32> {
    let mut lately: Vec<_> = taste.songs.iter().filter(|s| s.now > 0.0).collect();
    lately.sort_by(|a, b| b.now.total_cmp(&a.now));
    lately.into_iter().map(|s| s.rowid).collect()
}

pub fn pick(lately: impl Iterator<Item = (u32, Song)>, starred: impl Iterator<Item = (u32, Song)>, want: usize, skip: impl Fn(&Song) -> bool) -> Vec<(u32, Song)> {
    let (mut a, mut b) = (lately.fuse(), starred.fuse());
    let mut out = Vec::new();
    let (mut ids, mut artists) = (HashSet::new(), HashSet::new());
    for turn in 0.. {
        if out.len() >= want {
            break;
        }
        let next = if turn % 2 == 0 { a.next().or_else(|| b.next()) } else { b.next().or_else(|| a.next()) };
        let Some((row, song)) = next else { break };
        if song.duration.unwrap_or(0) > INSPIRED_LONGEST || skip(&song) || !ids.insert(song.id.clone()) || !artists.insert(main_artist(&song).to_lowercase()) {
            continue;
        }
        out.push((row, song));
    }
    out
}

impl Library {
    pub fn mixes_inspired(&self) -> Result<Vec<u32>> {
        let taste = self.home_taste()?;
        let lately = played_lately(&taste);
        let starred = self.starred_song_rowids()?;
        let no = self.not_recommended_filter();
        let found = pick(self.songs_in_chunks(lately), self.songs_in_chunks(starred), INSPIRED_MAX, |s| no.blocks(s));
        Ok(if found.len() < INSPIRED_MIN { Vec::new() } else { found.into_iter().map(|(row, _)| row).collect() })
    }

    fn songs_in_chunks(&self, rows: Vec<u32>) -> impl Iterator<Item = (u32, Song)> + '_ {
        let mut at = 0;
        std::iter::from_fn(move || {
            if at >= rows.len() {
                return None;
            }
            let chunk = &rows[at..(at + CHUNK).min(rows.len())];
            at += chunk.len();
            Some(self.songs_by_rowid(chunk).unwrap_or_default())
        })
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ArtistRef;

    fn song(id: &str, artist: &str, secs: i64) -> (u32, Song) {
        let row = id.bytes().map(u32::from).sum();
        (row, Song { id: id.into(), title: id.into(), artists: vec![ArtistRef { id: format!("ar-{artist}"), name: artist.into() }], duration: Some(secs), ..Default::default() })
    }

    fn ids(found: &[(u32, Song)]) -> Vec<&str> {
        found.iter().map(|(_, s)| s.id.as_str()).collect()
    }

    #[test]
    fn seeds_take_turns_one_per_artist_without_sets() {
        let lately = vec![song("l1", "A", 200), song("l2", "A", 200), song("l3", "B", 200), song("l4", "C", 3600), song("l5", "D", 200)];
        let starred = vec![song("s1", "E", 200), song("l3", "B", 200), song("s2", "F", 200)];
        let found = pick(lately.into_iter(), starred.into_iter(), 10, |_| false);
        assert_eq!(ids(&found), ["l1", "s1", "l3", "s2", "l5"]);
    }

    #[test]
    fn one_side_fills_in_when_the_other_runs_out_and_the_count_holds() {
        let lately = vec![song("l1", "A", 200)];
        let starred: Vec<_> = (1..=5).map(|i| song(&format!("s{i}"), &format!("S{i}"), 200)).collect();
        assert_eq!(ids(&pick(lately.into_iter(), starred.into_iter(), 4, |_| false)), ["l1", "s1", "s2", "s3"]);
    }
}
