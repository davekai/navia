//! where songs are that the server left out of a playlist or the favorites. Navidrome hides a song whose file is missing,
//! after a scan without its drive for one, and shows it again once the file is back. only a song the server still has was
//! taken off a list by somebody. its album says which it is: `getAlbum` leaves missing files out, while `getSong` answers
//! for them as if they were there.

use std::collections::{HashMap, HashSet};

use futures_util::StreamExt;

use super::Library;
use crate::client::account_id::renewed;
use crate::client::{Client, Song};
use crate::error::{Error, Result, codes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// its album lists it now.
    Here { starred: bool },
    /// the server knows it, but its file is missing.
    Away,
    /// the server doesn't know the id.
    Unknown,
}

/// songs found away or unknown, as of the server's scan named. only another scan changes that.
pub(crate) type Absent = (Option<String>, HashMap<String, Presence>);

const AT_ONCE: usize = 4;

/// `None` when the server doesn't have it.
fn known<T>(answer: Result<T>) -> Result<Option<T>> {
    match answer {
        Ok(found) => Ok(Some(found)),
        Err(Error::Subsonic { code: codes::NOT_FOUND, .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// the songs an album lists, or why that isn't known.
async fn listed(client: &Client, albums: HashSet<String>) -> HashMap<String, Result<Vec<Song>>> {
    futures_util::stream::iter(albums)
        .map(|id| async move {
            let songs = known(client.album(&id).await).map(|album| album.map(|a| a.song).unwrap_or_default());
            (id, songs)
        })
        .buffer_unordered(AT_ONCE)
        .collect()
        .await
}

/// where each of these songs is on the server. one missing from the answer can't be told now: the server didn't answer, or
/// it's scanning or scanned meanwhile.
pub async fn whereabouts(client: &Client, db: &Library, songs: impl IntoIterator<Item = String>) -> HashMap<String, Presence> {
    let songs: HashSet<String> = songs.into_iter().collect();
    if songs.is_empty() || client.is_offline() {
        return HashMap::new();
    }
    match look(client, db, songs).await {
        Ok(found) => found,
        Err(e) => {
            tracing::info!("whether songs are missing on the server can't be told: {e}");
            HashMap::new()
        }
    }
}

async fn look(client: &Client, db: &Library, songs: HashSet<String>) -> Result<HashMap<String, Presence>> {
    let scan = client.scan_status().await?;
    if scan.scanning {
        return Ok(HashMap::new());
    }
    let mut out = db.absent(scan.last_scan.as_deref());
    out.retain(|id, _| songs.contains(id));
    let asked: Vec<String> = songs.into_iter().filter(|id| !out.contains_key(id)).collect();
    if asked.is_empty() {
        return Ok(out);
    }
    let mut album_of: HashMap<String, String> = HashMap::new();
    for id in &asked {
        if let Some(album) = db.song(id)?.and_then(|s| s.album_id) {
            album_of.insert(id.clone(), album);
        }
    }
    let mut albums = listed(client, album_of.values().cloned().collect()).await;
    let find = |albums: &HashMap<String, Result<Vec<Song>>>, album: &str, id: &str| match albums.get(album) {
        Some(Ok(songs)) => Ok(songs.iter().find(|s| s.id == id).map(|s| Presence::Here { starred: s.starred.is_some() })),
        _ => Err(()),
    };
    let mut lost = Vec::new();
    for id in asked {
        match album_of.get(&id).map(|album| find(&albums, album, &id)) {
            Some(Ok(Some(place))) => {
                out.insert(id, place);
            }
            Some(Err(())) => {}
            // not in the album it was in here: gone, or moved to another one.
            Some(Ok(None)) | None => lost.push(id),
        }
    }
    let answers: Vec<(String, Result<Option<Song>>)> = futures_util::stream::iter(lost)
        .map(|id| async move {
            let song = known(client.song(&id).await);
            (id, song)
        })
        .buffer_unordered(AT_ONCE)
        .collect()
        .await;
    let moved: HashSet<String> = answers.iter().filter_map(|(_, song)| song.as_ref().ok()?.as_ref()?.album_id.clone()).filter(|album| !albums.contains_key(album)).collect();
    albums.extend(listed(client, moved).await);
    for (id, song) in answers {
        let place = match song {
            Ok(None) => Presence::Unknown,
            Ok(Some(song)) => match find(&albums, song.album_id.as_deref().unwrap_or_default(), &id) {
                Ok(place) => place.unwrap_or(Presence::Away),
                Err(()) => continue,
            },
            Err(_) => continue,
        };
        out.insert(id, place);
    }
    let after = client.scan_status().await?;
    if after.scanning || after.last_scan != scan.last_scan {
        return Ok(HashMap::new());
    }
    db.keep_absent(scan.last_scan, &out);
    Ok(out)
}

/// the ids these songs have again on a server that went back to its state from before Navidrome 0.64, among `has`.
pub(crate) fn older_ids<'a>(songs: &HashSet<String>, has: impl IntoIterator<Item = &'a String>) -> HashMap<String, String> {
    if songs.is_empty() {
        return HashMap::new();
    }
    has.into_iter().filter_map(|old| renewed(old).filter(|new| songs.contains(new)).map(|new| (new, old.clone()))).collect()
}

impl Library {
    fn absent(&self, scan: Option<&str>) -> HashMap<String, Presence> {
        let kept = self.inner.absent.lock().expect("absent songs");
        if scan.is_some() && kept.0.as_deref() == scan { kept.1.clone() } else { HashMap::new() }
    }

    fn keep_absent(&self, scan: Option<String>, found: &HashMap<String, Presence>) {
        let mut kept = self.inner.absent.lock().expect("absent songs");
        if kept.0 != scan {
            *kept = (scan, HashMap::new());
        }
        kept.1.extend(found.iter().filter(|(_, place)| !matches!(place, Presence::Here { .. })).map(|(id, place)| (id.clone(), *place)));
    }
}
