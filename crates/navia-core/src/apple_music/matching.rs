//! finds a library artist or album in Apple Music's catalog: by the ISRCs and barcodes in the library's tags first,
//! then by the ones Deezer gives (only with the Deezer switch on), then by name. a name alone needs the library's own
//! albums to agree, since many artists share a name. no match is better than another artist's art.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use tokio::time::Instant;

use super::{AppleError, AppleMusic, CatalogSong, ISRC_BATCH};
use crate::client::Client;
use crate::deezer::{Deezer, gate};
use crate::lanyard::matching::{album_key, credit_names, first_credited, key, same_album};
use crate::library::Library;
use crate::playlist_import::version::edition_distance;

/// how a library item was found in the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchedBy {
    Isrc,
    Upc,
    Deezer,
    Name,
}

/// Deezer's top tracks whose ISRCs are asked for.
const DEEZER_TRACKS: usize = 3;
/// catalog artists of the same name whose albums are compared.
const NAMESAKES: usize = 3;
/// the album credit of compilations, which matches any performer.
const VARIOUS_ARTISTS: &str = "various artists";

/// the artist's own songs' ISRCs, most played first.
fn artist_isrcs(db: &Library, artist_id: &str) -> Vec<String> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT i.isrc FROM song s JOIN song_isrc i ON i.song = s.rowid WHERE s.artist_id = ?1 GROUP BY i.isrc ORDER BY max(s.play_count) DESC, i.isrc LIMIT ?2")?;
        let rows = st.query_map(rusqlite::params![artist_id, ISRC_BATCH as i64], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
    })
    .unwrap_or_default()
}

/// the album's songs' ISRCs, in album order.
fn album_isrcs(db: &Library, album_id: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    db.album_songs(album_id)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| s.isrc.first())
        .map(|i| i.trim().to_ascii_uppercase())
        .filter(|i| !i.is_empty() && seen.insert(i.clone()))
        .take(ISRC_BATCH)
        .collect()
}

fn artist_album_names(db: &Library, artist_id: &str) -> Vec<String> {
    db.read(|c| {
        let mut st = c.prepare_cached("SELECT name FROM album WHERE artist_id = ?1")?;
        let rows = st.query_map([artist_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
    })
    .unwrap_or_default()
}

/// whether a credit names the artist: the whole credit, or one of its names.
fn credits(credit: &str, wanted: &str) -> bool {
    !wanted.is_empty() && (key(credit) == wanted || credit_names(credit).iter().any(|n| key(n) == wanted))
}

/// the catalog artist the songs most often credit by this name. the songs' artist ids follow their credit's order.
fn vote_artist(songs: &[CatalogSong], name: &str) -> Option<String> {
    let wanted = key(name);
    let first = key(first_credited(name));
    let mut votes: HashMap<&str, usize> = HashMap::new();
    for song in songs {
        if key(&song.artist_name) == wanted && song.artist_ids.len() == 1 {
            *votes.entry(&song.artist_ids[0]).or_default() += 1;
            continue;
        }
        let names = credit_names(&song.artist_name);
        for (at, n) in names.iter().enumerate() {
            let k = key(n);
            if k.is_empty() || (k != wanted && k != first) {
                continue;
            }
            let id = if song.artist_ids.len() == names.len() { song.artist_ids.get(at) } else if at == 0 { song.artist_ids.first() } else { None };
            if let Some(id) = id {
                *votes.entry(id).or_default() += 1;
                break;
            }
        }
    }
    votes.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0))).map(|(id, _)| id.to_string())
}

/// the catalog album the songs sit on under this title: the same recording first, then the title exactly as written (an
/// album before its single), then the closest edition, then the most songs.
fn vote_album(songs: &[CatalogSong], title: &str, artist: &str) -> Option<String> {
    let wanted = album_key(title);
    let performer = key(first_credited(artist));
    let any_artist = performer.is_empty() || performer == VARIOUS_ARTISTS;
    let exact = key(title);
    let mut votes: HashMap<&str, (bool, bool, Reverse<usize>, usize)> = HashMap::new();
    for song in songs {
        if wanted.is_empty() || album_key(&song.album_name) != wanted || !(any_artist || credits(&song.artist_name, &performer)) {
            continue;
        }
        if let Some(id) = song.album_ids.first() {
            let vote = votes.entry(id).or_insert((false, false, Reverse(usize::MAX), 0));
            vote.0 |= same_album(&song.album_name, title);
            vote.1 |= key(&song.album_name) == exact;
            vote.2 = vote.2.max(Reverse(edition_distance(&song.album_name, title)));
            vote.3 += 1;
        }
    }
    votes.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0))).map(|(id, _)| id.to_string())
}

async fn deezer_artist_isrcs(db: &Library, deezer: &Deezer, name: &str, deadline: Instant) -> Vec<String> {
    let Ok(Some(artist)) = deezer.artist_id(db, name, deadline).await else { return Vec::new() };
    let tracks = deezer.top_tracks(artist, DEEZER_TRACKS as u32, deadline).await.unwrap_or_default();
    let mut isrcs = Vec::new();
    for track in tracks.iter().take(DEEZER_TRACKS) {
        if let Some(isrc) = deezer.isrc(track.id, deadline).await {
            isrcs.push(isrc);
        }
    }
    isrcs
}

async fn deezer_album_upc(deezer: &Deezer, title: &str, artist: &str, deadline: Instant) -> Option<String> {
    let wanted = album_key(title);
    let performer = key(first_credited(artist));
    let found = deezer.search_album(first_credited(artist), title, deadline).await.ok()?;
    let album = found.into_iter().filter(|a| album_key(&a.title) == wanted && credits(&a.artist.name, &performer)).min_by_key(|a| edition_distance(&a.title, title))?;
    let body = deezer.get(&format!("/album/{}", album.id), &[], deadline).await.ok()?;
    body.get("upc").and_then(serde_json::Value::as_str).map(str::trim).filter(|u| !u.is_empty()).map(str::to_string)
}

/// a barcode as written, and with a leading zero added or taken off, since UPC-A and EAN-13 spell the same code.
fn barcode_spellings(barcode: &str) -> Vec<String> {
    let digits: String = barcode.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return Vec::new();
    }
    let mut out = vec![digits.clone()];
    if digits.len() < 14 {
        out.push(format!("0{digits}"));
    }
    if let Some(short) = digits.strip_prefix('0').filter(|s| !s.is_empty()) {
        out.push(short.to_string());
    }
    out
}

pub(crate) struct Services<'a> {
    pub apple: &'a AppleMusic,
    pub deezer: &'a Deezer,
    pub db: &'a Library,
    /// for album barcodes from the server's tags, which only Navidrome's own API gives (and asking logs in).
    pub barcodes: Option<&'a Client>,
}

pub(crate) async fn artist(s: &Services<'_>, artist_id: &str, name: &str, deadline: Instant) -> Result<Option<(String, MatchedBy)>, AppleError> {
    if key(name).is_empty() {
        return Ok(None);
    }
    let isrcs = artist_isrcs(s.db, artist_id);
    if !isrcs.is_empty()
        && let Some(id) = vote_artist(&s.apple.songs_by_isrc(s.db, &isrcs, deadline).await?, name)
    {
        return Ok(Some((id, MatchedBy::Isrc)));
    }
    if gate(s.db).is_open() {
        let isrcs = deezer_artist_isrcs(s.db, s.deezer, name, deadline).await;
        if !isrcs.is_empty()
            && let Some(id) = vote_artist(&s.apple.songs_by_isrc(s.db, &isrcs, deadline).await?, name)
        {
            return Ok(Some((id, MatchedBy::Deezer)));
        }
    }
    let ours: HashSet<String> = artist_album_names(s.db, artist_id).iter().map(|a| album_key(a)).filter(|a| !a.is_empty()).collect();
    if ours.is_empty() {
        return Ok(None);
    }
    let wanted = key(name);
    let namesakes: Vec<_> = s.apple.search(s.db, "artists", name, deadline).await?.into_iter().filter(|a| key(&a.name) == wanted).take(NAMESAKES).collect();
    let mut best: Option<(usize, String)> = None;
    for namesake in namesakes {
        let shared = s.apple.artist_album_names(s.db, &namesake.id, deadline).await?.iter().map(|a| album_key(a)).filter(|a| ours.contains(a)).collect::<HashSet<_>>().len();
        if shared > 0 && best.as_ref().is_none_or(|(n, _)| shared > *n) {
            best = Some((shared, namesake.id));
        }
    }
    Ok(best.map(|(_, id)| (id, MatchedBy::Name)))
}

pub(crate) async fn album(s: &Services<'_>, album_id: &str, deadline: Instant) -> Result<Option<(String, MatchedBy)>, AppleError> {
    let Some(album) = s.db.album(album_id).ok().flatten() else { return Ok(None) };
    let title = crate::display::album_name(&album.name, album.version.as_deref()).into_owned();
    let artist = album.display_artist.clone().or(album.artist.clone()).unwrap_or_default();
    if album_key(&title).is_empty() {
        return Ok(None);
    }
    if let Some(client) = s.barcodes
        && let Ok(Some(barcode)) = client.album_barcode(album_id).await
        && let Some(found) = s.apple.albums_by_upc(s.db, &barcode_spellings(&barcode), deadline).await?.into_iter().next()
    {
        return Ok(Some((found.id, MatchedBy::Upc)));
    }
    let isrcs = album_isrcs(s.db, album_id);
    if !isrcs.is_empty()
        && let Some(id) = vote_album(&s.apple.songs_by_isrc(s.db, &isrcs, deadline).await?, &title, &artist)
    {
        return Ok(Some((id, MatchedBy::Isrc)));
    }
    if gate(s.db).is_open()
        && let Some(upc) = deezer_album_upc(s.deezer, &title, &artist, deadline).await
        && let Some(found) = s.apple.albums_by_upc(s.db, &barcode_spellings(&upc), deadline).await?.into_iter().next()
    {
        return Ok(Some((found.id, MatchedBy::Deezer)));
    }
    let performer = key(first_credited(&artist));
    let wanted = album_key(&title);
    let term = format!("{} {}", first_credited(&artist), title);
    let found = s.apple.search(s.db, "albums", term.trim(), deadline).await?;
    let mut fits: Vec<_> = found.into_iter().filter(|a| album_key(&a.name) == wanted && (performer.is_empty() || credits(&a.artist_name, &performer))).collect();
    fits.sort_by_key(|a| (!same_album(&a.name, &title), edition_distance(&a.name, &title)));
    Ok(fits.into_iter().next().map(|a| (a.id, MatchedBy::Name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(artist: &str, album: &str, artists: &[&str], albums: &[&str]) -> CatalogSong {
        CatalogSong { artist_name: artist.into(), album_name: album.into(), artist_ids: artists.iter().map(|s| s.to_string()).collect(), album_ids: albums.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn the_credited_artist_wins_over_a_featured_one() {
        let songs = [
            song("Seed Band feat. Guest", "First Light", &["10", "20"], &["a1"]),
            song("Guest & Seed Band", "Other", &["20", "10"], &["a2"]),
            song("Seed Band", "First Light", &["10"], &["a1"]),
        ];
        assert_eq!(vote_artist(&songs, "Seed Band").as_deref(), Some("10"));
        assert_eq!(vote_artist(&songs, "Guest").as_deref(), Some("20"));
        assert_eq!(vote_artist(&songs, "Nobody"), None);
        assert_eq!(vote_artist(&[song("Tyler, The Creator", "X", &["7"], &["x"])], "Tyler, The Creator").as_deref(), Some("7"), "a name with a separator in it");
    }

    #[test]
    fn an_album_is_the_one_its_songs_sit_on_under_its_title() {
        let songs = [
            song("Seed Band", "World Hits 2026", &["10"], &["comp"]),
            song("Seed Band", "First Light (Deluxe)", &["10"], &["deluxe"]),
            song("Seed Band", "First Light", &["10"], &["std"]),
            song("Seed Band", "First Light - Single", &["10"], &["single"]),
        ];
        assert_eq!(vote_album(&songs, "First Light", "Seed Band").as_deref(), Some("std"));
        assert_eq!(vote_album(&songs, "First Light", "Someone Else"), None, "another artist's album of that name");
        let editions = [
            song("Seed Band", "First Light", &["10"], &["std"]),
            song("Seed Band", "First Light", &["10"], &["std"]),
            song("Seed Band", "First Light (Deluxe Edition)", &["10"], &["deluxe"]),
            song("Seed Band", "First Light (Super Deluxe Edition)", &["10"], &["super"]),
        ];
        assert_eq!(vote_album(&editions, "First Light (Super Deluxe)", "Seed Band").as_deref(), Some("super"), "the closest edition wins over more songs");
        assert_eq!(vote_album(&songs[..1], "World Hits 2026", "Various Artists").as_deref(), Some("comp"));
    }

    #[test]
    fn barcodes_are_tried_with_and_without_a_leading_zero() {
        assert_eq!(barcode_spellings("196922946356"), ["196922946356", "0196922946356"]);
        assert_eq!(barcode_spellings(" 0602445 "), ["0602445", "00602445", "602445"]);
        assert!(barcode_spellings("n/a").is_empty());
    }
}
