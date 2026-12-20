<p align="center">
  <img alt="Navia" src="assets/brand/navia-app-icon-dark.svg" width="128">
</p>

<h3 align="center">Navia</h3>

<p align="center">A native music client for <a href="https://www.navidrome.org/">Navidrome</a>.</p>
<p align="center">Linux, macOS and Windows.</p>

<p align="center">
  <a href="https://github.com/davekai/navia/releases/latest"><img alt="Download for Linux" src="docs/readme/download-linux.svg"></a>
  <a href="https://github.com/davekai/navia/releases/latest"><img alt="Download for macOS" src="docs/readme/download-macos.svg"></a>
  <a href="https://github.com/davekai/navia/releases/latest"><img alt="Download for Windows" src="docs/readme/download-windows.svg"></a>
</p>

<p align="center">
  <img alt="Navia on macOS: Home with Artist Radio and On Repeat, and the side player" src="docs/screenshots/home.webp">
</p>

<table>
  <tr>
    <td><img alt="Listening along with a friend's Spotify" src="docs/screenshots/listen-along.webp"></td>
    <td><img alt="Synced lyrics in the full-screen player" src="docs/screenshots/lyrics.webp"></td>
  </tr>
  <tr>
    <td><img alt="The queue with Autoplay's picks" src="docs/screenshots/queue.webp"></td>
    <td><img alt="Navia on Linux (KDE Plasma) with synced lyrics in the side player" src="docs/screenshots/linux-home.webp"></td>
  </tr>
</table>

<p align="center">
  <img alt="The mini player" src="docs/screenshots/mini-players.webp" width="640">
</p>

## Features

- **Listen along**: two ways, in sync. With someone on the same Navidrome server, or with a friend's Spotify through Discord.
- **Custom Autoplay and radios**: when your music ends, Navia keeps going with songs that match what you were playing, from your listening, the server, Deezer and Spotify.
- **Mixes and For You**: daily mixes, Smart Shuffle, new releases and upcoming albums.
- **Roundup**: a year in review of your listening.
- **Lyrics**: synced and word-by-word, with duets, backing vocals, translations and right-to-left scripts.
- **Island** (macOS): the playing song around the camera, with word-by-word lyrics and controls on hover.
- **Spotify**: connect an account to import playlists and Liked Songs and keep them in sync both ways.
- **Playlist import**: from a Spotify or Deezer link, matched to the songs on the server. Paste a link into Search to open the playlist.
- **AirPlay**: play to AirPlay 2 TVs and speakers, including from Linux and Windows.
- **Gapless, crossfade and Mix**: gapless playback, crossfade, and transitions that blend songs on the beat.
- **Offline**: download songs, albums, playlists and Liked Songs, along with song caching.
- **Mini player**, **sleep timer** and **fuzzy search** with history.
- **Smart playlists** with a rule editor.
- **Discord Rich Presence**: show what you're listening to on Discord.

## Install

Download the latest version from [Releases](../../releases).

- **Windows**: installer, with automatic updates.
- **macOS**: `.dmg`, for Apple Silicon and Intel.
- **Linux**: AppImage, with automatic updates, plus `.rpm`, `.pkg.tar.zst` (Arch) and `.deb`.

### Fedora

Navia is in [COPR](https://copr.fedorainfracloud.org/coprs/davekai/navia/), so `dnf` keeps it up to date:

```sh
sudo dnf copr enable davekai/navia
sudo dnf install navia
```

## Build from source

See [docs/building.md](docs/building.md). Loop videos on Linux and Windows need FFmpeg: run `packaging/ffmpeg/build.sh target/ffmpeg`,
then build with `FFMPEG_DIR=$PWD/target/ffmpeg` and `--features video,navia-video/static`.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[GPL-3.0](LICENSE)
