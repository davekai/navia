# Autoplay and recommendations

Navia's recommendation engine is in `crates/navia-core/src/engine/`. It picks what plays when the queue ends
(Autoplay), builds song and artist radio, and fills mixes. Autoplay has two modes: **Navia** uses this engine,
and **Server** plays the server's similar songs in order.

The engine uses what the server provides and what you do in Navia. Every source is optional. If the server has
no Last.fm, no external agents or no ratings, the engine uses what's left.

## Sources

- Your own listening: plays, stars, your playlists and the playing song's artist. Smart playlists are skipped:
  they're rules, not taste, and fetching one makes the server recalculate it.
- With "Use Spotify and Deezer for recommendations" on:
  - With a Spotify account connected, Spotify's own Autoplay for the song playing, in place of the song radio. Navia
    sends what this queue has played and holds and the last songs it suggested, so clearing, refreshing or starting the
    same song again brings other songs. It reads up to 4 pages of 50 while the library has too few of them, then up to 2
    more for the earlier suggestions that fit, asks again when its list runs low, and keeps none of the answers. Asking plays nothing and adds nothing to the account's history.
  - Without an account, in Private Mode, or when the account is signed out, limited or doesn't answer: Spotify's song
    radio, the same generic radio anyone gets. The song is found on Spotify by its ISRC first, then by title and
    artist.
  - When that and your own listening leave too few songs, the same for the song you picked before it.
  - Spotify's similar artists (an artist page's "fans also like"), whose best-known songs fill in only when too few
    songs qualify after that, more of them when still short. A page read for an artist's top songs is kept for
    Autoplay too. 35 similar artists at most.
  - Deezer's top tracks for popularity, and BPM for songs without a BPM tag. A Deezer artist is confirmed by the ISRC
    of one of its songs in your library when it can be; otherwise the namesake with the most fans, and "The Band" is
    never "Band".
- `getSimilarSongs2` by song only when the switch is off, or Spotify gave nothing, and only for a
  few seconds. The server tops an agent's answer up with songs that change on every call, so Navia asks twice and
  keeps only the part both answers share. Similar artists from `getArtistInfo2` fill in only with the switch off.
- Never `getRandomSongs`. A random pick from the local library costs nothing.

Spotify is asked 2 seconds after a song starts, so songs skipped sooner ask nothing. Radios and artist pages go
one at a time, 2 seconds apart, the newest first; one for a song skipped while waiting is never sent, one already
asked finishes and is kept. When a list starts, its last songs' radios and similar artists are fetched ahead.

Playlist Recommended uses Spotify's playlist extender with the playlist's songs as the seed, and Refresh moves to
the next songs it ranks. The server's similar songs answer when the switch is off or Spotify gives nothing.

## Deezer limits

The whole app shares one Deezer client: 5 requests a second, at most 300 an hour, and duplicate requests merged.
After a quota error it waits 10 seconds, doubling up to 10 minutes, and uses cached answers meanwhile.

| Cached | For |
| --- | --- |
| Artist ids | 90 days, misses 7 days |
| Related artists (an artist page's Similar Artists) | 7 days |
| Top tracks | 1 day |
| Track details | kept |

Spotify radios are kept a day, similar artists 30 days, track and artist ids 90 days (misses 7 days).

The cache is capped at about 20 MB and drops the least recently used entries first.

## What Navia learns

- **Play log:** every play, with how far it got, how it ended (finished, skipped or replaced), whether you or
  Autoplay picked it, and a session id. A new session starts after 30 minutes of silence.
- **Appeal:** for each song, finished plays against skips in the first 30 seconds, fading over months. A new song
  starts from its artist's appeal, then its genre's, then the server's plays, stars and rating.
- **Neighbors:** songs finished within about 5 songs of each other in a session, the top 50 per song. Autoplay's
  own picks don't count.

## Scoring

**Score = relatedness × (0.65 + 0.35 × appeal)**

Appeal only reorders songs that are about equally related, so a favorite never beats a clearly closer match.

Relatedness adds up these parts, each weighted by how much evidence there is:

| Part | Weight |
| --- | --- |
| Neighbors and playlists | 0.35 |
| The server's similar songs | 0.20 |
| Same or similar artist | 0.20 |
| Genre | 0.20 |
| Era: 1 for the same year, ½ at 8 years apart, 0 at 16 | 0.15 |

Songs scoring under about 0.35 are dropped. Only the main seed's own lists (the server's and Deezer's radio) can
fill in when there are too few.

Appeal is sampled (Thompson sampling) and multiplied by freshness, which also makes room for new songs. Early
skips lower it.

## Seeds

Whatever you start (a song, a list or a radio) begins a new context. Until Autoplay first asks for songs, it
follows the song you started, or the last 3 songs of the list. When it asks, it follows the song playing and up to
two more songs you picked and heard since that start. Songs heard before the start never count, and neither do
Autoplay's own picks. Radio from a song uses that song alone.

## Variety

- A song that played in this queue, waits in it or was removed from it isn't offered again there.
- Autoplay remembers the last 200 songs it suggested, from any queue and across launches. Spotify is asked to leave them
  out, and a radio's list leaves them out too. Only rows that were on the screen, and songs that went to the player,
  count. What you play yourself doesn't. It's a count and never a time: each new suggestion pushes out the oldest.
- New songs come first. When too few of them fit the song, earlier suggestions that fit come back at once, the longest ago
  first, before anything that fits less. A small library or a narrow genre keeps getting what fits.
- What you play or get suggested in Private Mode is never sent later. It only counts on your computer.
- Nothing is held back for having been heard, shown or skipped, and nothing depends on the day. Only Suggest Less
  pushes a song down.
- A similar artist's songs come in order of popularity, the next ones once the first were offered in this queue.
- Spotify adds the same popular songs to most radios. A list counts at most 5 songs that 3 or more of the radios
  kept in the last 30 days also name, its best-placed first.

## Order

Autoplay keeps 25 songs ahead and picks them one place at a time. Each song by an artist already in those 25
counts for less than the one before, and more so when that artist just played, so a repeat waits longer each
time. An album counts less when it's already there. How often an artist comes back follows how well its songs
fit, so a strong match may return a few times and a loose one once. Songs you know get a little more weight at
the start and a little less later, without a fixed rhythm. Artists you never played get a small lift. Two
limits stay: never two in a row, and at most 4 by one artist in 25. They give way only when nothing else is left, so a small library still gets a full list.

## Skips

Skips never change what Autoplay offers. They count in the Fewer Repeats shuffle, where a song skipped lately waits a
little: an early skip counts most, a late one barely, and jumping past an Autoplay song or removing it half. It fades
within a month, and finishing the song or starting it yourself clears it at once. To hear less of a song or an artist,
use Suggest Less.

## Artist Radio

`artist_radio.rs` builds a station of up to 50 songs: Deezer's artist radio first, then Spotify's, as far as your
library has the songs. Spotify's count only when they're close to the artist by genre, year or similar artists, or when
Spotify names their artist twice.

- In the Navia mode, a station with fewer than 25 songs is filled up to 25 from your library. The artist's own songs and
  those of the artists Spotify calls similar take turns, at most 6 by one artist. The artist's other songs follow only
  when the similar artists have no more. Popular songs and the ones you know come first, in another order each time.
  Similar artists are kept 30 days, and asked for only when a station is short.
- The server's similar songs come in only when Deezer and Spotify both gave nothing.
- In the Server mode, the server's similar songs fill the station instead, and nothing is added from the library.
- With "Use Spotify and Deezer for recommendations" off, or offline, the station is the server's alone.

## Testing

`autoplay_replay` and `autoplay_compare` in `crates/navia-core/examples/` replay play logs
offline. They measure how many of the songs you played next are in the top 20, and how well finished and skipped
songs are told apart.
