
use navia_core::library::roundup::{Ranked, RoundupCard};

use crate::core_api::NaviaCore;
use crate::{AlbumRow, ArtistRow, SongRow, album_row, artist_row, song_row};

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoundupCardKind {
    Intro,
    Minutes,
    TopArtist,
    TopArtists,
    TopSong,
    TopSongs,
    TopAlbum,
    TopAlbums,
    Months,
    BiggestDay,
    Genres,
    NewArtists,
    Bookends,
    Streak,
    Laps,
    Summary,
}

impl From<RoundupCard> for RoundupCardKind {
    fn from(c: RoundupCard) -> Self {
        match c {
            RoundupCard::Intro => Self::Intro,
            RoundupCard::Minutes => Self::Minutes,
            RoundupCard::TopArtist => Self::TopArtist,
            RoundupCard::TopArtists => Self::TopArtists,
            RoundupCard::TopSong => Self::TopSong,
            RoundupCard::TopSongs => Self::TopSongs,
            RoundupCard::TopAlbum => Self::TopAlbum,
            RoundupCard::TopAlbums => Self::TopAlbums,
            RoundupCard::Months => Self::Months,
            RoundupCard::BiggestDay => Self::BiggestDay,
            RoundupCard::Genres => Self::Genres,
            RoundupCard::NewArtists => Self::NewArtists,
            RoundupCard::Bookends => Self::Bookends,
            RoundupCard::Streak => Self::Streak,
            RoundupCard::Laps => Self::Laps,
            RoundupCard::Summary => Self::Summary,
        }
    }
}

#[derive(uniffi::Record)]
pub struct RoundupOfferRow {
    pub year: i32,
    pub banner: bool,
}

#[derive(uniffi::Record)]
pub struct RoundupSongRow {
    pub song: SongRow,
    pub plays: u32,
}

#[derive(uniffi::Record)]
pub struct RoundupArtistRow {
    pub artist: ArtistRow,
    pub plays: u32,
    pub minutes: u32,
}

#[derive(uniffi::Record)]
pub struct RoundupAlbumRow {
    pub album: AlbumRow,
    pub plays: u32,
}

#[derive(uniffi::Record)]
pub struct RoundupMonthRow {
    pub month: u32,
    pub artist: ArtistRow,
}

#[derive(uniffi::Record)]
pub struct RoundupDayRow {
    pub day: i64,
    pub plays: u32,
    pub minutes: u32,
    pub song: SongRow,
    pub song_plays: u32,
}

#[derive(uniffi::Record)]
pub struct RoundupPlayRow {
    pub song: SongRow,
    pub at: i64,
}

#[derive(uniffi::Record)]
pub struct RoundupGenreRow {
    pub name: String,
    pub plays: u32,
    pub share: f64,
}

#[derive(uniffi::Record)]
pub struct RoundupStreakRow {
    pub days: u32,
    pub from: i64,
    pub to: i64,
    pub plays: u32,
}

#[derive(uniffi::Record)]
pub struct RoundupRow {
    pub year: i32,
    pub complete: bool,
    pub plays: u32,
    pub minutes: u32,
    pub songs: u32,
    pub artists: u32,
    pub cards: Vec<RoundupCardKind>,
    pub top_songs: Vec<RoundupSongRow>,
    pub top_artists: Vec<RoundupArtistRow>,
    pub top_albums: Vec<RoundupAlbumRow>,
    pub months: Vec<RoundupMonthRow>,
    pub biggest_day: Option<RoundupDayRow>,
    pub first: Option<RoundupPlayRow>,
    pub last: Option<RoundupPlayRow>,
    pub genres: Vec<RoundupGenreRow>,
    pub new_artists: u32,
    pub top_new_artists: Vec<RoundupArtistRow>,
    pub streak: RoundupStreakRow,
    pub active_days: u32,
    pub laps: u32,
    pub top_artist_song: Option<SongRow>,
    pub top_album_song: Option<SongRow>,
    pub top_genre_song: Option<SongRow>,
    pub top_new_artist_song: Option<SongRow>,
}

#[uniffi::export]
impl NaviaCore {
    pub fn roundup_offer(&self) -> Option<RoundupOfferRow> {
        self.db.roundup_offer().ok().flatten().map(|o| RoundupOfferRow { year: o.year, banner: o.banner })
    }

    pub fn roundup_years(&self) -> Vec<i32> {
        self.db.roundup_years().unwrap_or_default()
    }

    pub fn roundup(&self, year: i32) -> Option<RoundupRow> {
        let r = self.db.roundup(year).ok().flatten()?;
        let song = |rowid: u32| self.db.songs_by_rowid(&[rowid]).ok()?.into_iter().next().map(|(r, s)| song_row(Some(r), s));
        let artist = |rowid: u32| self.db.artists_by_rowid(&[rowid]).ok()?.into_iter().next().map(|(r, a)| artist_row(Some(r), a));
        let album = |rowid: u32| self.db.albums_by_rowid(&[rowid]).ok()?.into_iter().next().map(|(r, a)| album_row(Some(r), a));
        let artists = |list: &[Ranked]| list.iter().filter_map(|a| Some(RoundupArtistRow { artist: artist(a.rowid)?, plays: a.plays, minutes: a.minutes })).collect::<Vec<_>>();
        Some(RoundupRow {
            year: r.year,
            complete: r.complete,
            plays: r.plays,
            minutes: r.minutes,
            songs: r.songs,
            artists: r.artists,
            cards: r.cards().into_iter().map(Into::into).collect(),
            top_songs: r.top_songs.iter().filter_map(|s| Some(RoundupSongRow { song: song(s.rowid)?, plays: s.plays })).collect(),
            top_artists: artists(&r.top_artists),
            top_albums: r.top_albums.iter().filter_map(|a| Some(RoundupAlbumRow { album: album(a.rowid)?, plays: a.plays })).collect(),
            months: r.months.iter().filter_map(|m| Some(RoundupMonthRow { month: m.month, artist: artist(m.artist)? })).collect(),
            biggest_day: r.biggest_day.as_ref().and_then(|d| Some(RoundupDayRow { day: d.day, plays: d.plays, minutes: d.minutes, song: song(d.song)?, song_plays: d.song_plays })),
            first: song(r.first.song).map(|s| RoundupPlayRow { song: s, at: r.first.at }),
            last: song(r.last.song).map(|s| RoundupPlayRow { song: s, at: r.last.at }),
            genres: r.genres.iter().map(|g| RoundupGenreRow { name: g.name.clone(), plays: g.plays, share: g.share }).collect(),
            new_artists: r.new_artists,
            top_new_artists: artists(&r.top_new_artists),
            streak: RoundupStreakRow { days: r.streak.days, from: r.streak.from, to: r.streak.to, plays: r.streak.plays },
            active_days: r.active_days,
            laps: r.laps,
            top_artist_song: r.top_artist_song.and_then(song),
            top_album_song: r.top_album_song.and_then(song),
            top_genre_song: r.top_genre_song.and_then(song),
            top_new_artist_song: r.top_new_artist_song.and_then(song),
        })
    }
}
