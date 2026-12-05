
use navia_core::library::top::TopRange;

use crate::core_api::NaviaCore;
use crate::{AlbumRow, ArtistRow, SongRow, album_row, artist_row};

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TopRangeKind {
    Month,
    Year,
    AllTime,
}

impl From<TopRange> for TopRangeKind {
    fn from(r: TopRange) -> Self {
        match r {
            TopRange::Month => Self::Month,
            TopRange::Year => Self::Year,
            TopRange::AllTime => Self::AllTime,
        }
    }
}

#[derive(uniffi::Record)]
pub struct TopListRow {
    pub range: TopRangeKind,
    pub songs: Vec<SongRow>,
    pub albums: Vec<AlbumRow>,
    pub artists: Vec<ArtistRow>,
}

#[uniffi::export]
impl NaviaCore {
    pub fn your_top(&self) -> Vec<TopListRow> {
        self.db
            .your_top()
            .unwrap_or_default()
            .into_iter()
            .map(|(range, list)| TopListRow {
                range: range.into(),
                songs: self.songs_by_rowid(list.songs),
                albums: self.db.albums_by_rowid(&list.albums).unwrap_or_default().into_iter().map(|(r, a)| album_row(Some(r), a)).collect(),
                artists: self.db.artists_by_rowid(&list.artists).unwrap_or_default().into_iter().map(|(r, a)| artist_row(Some(r), a)).collect(),
            })
            .collect()
    }
}
