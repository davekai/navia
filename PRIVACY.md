# Privacy

Navia plays music from your self-hosted Navidrome server, and your plays, favorites and playlists sync with it. Your settings, listening history, downloads, and cached songs, artwork and lyrics are stored locally.

Logins are saved in Keychain on macOS, Credential Manager on Windows, or your keyring on Linux. If you export your settings, passwords and the Spotify sign-in aren't in the file.

Autoplay and radio learn locally from what you play, skip and favorite.

## Third-party services

When you use one of these, Navia talks to it directly to do what you asked for:

- **Spotify** (optional), which receives the artist or song that's playing, for recommendations, and the links of playlists you import. If you connect your account, it also receives the songs in your queue for Autoplay, and your changes to synced playlists.
- **Deezer** (optional), which receives the artist or song that's playing, for recommendations, and the links of playlists you import.
- **Apple Music** (optional), which receives artist and album names, for artist banners and motion covers.
- **Discord** (optional), which receives the song, artist, album and cover of what you're playing, for your status.
- **Lanyard** (optional), which receives your friend's Discord ID, so you can listen along with them.
- **MusicBrainz and Wikidata**, which receive the artist's ID when you open an artist's info, for their links.
- **GitHub** (optional), which is asked for the latest version of Navia.

Discord can only show a cover with a public link. Navia uses your server's if it has a public address, or finds one by artist and album on Deezer, Apple Music, MusicBrainz or the Cover Art Archive. You can choose which in Settings.

## Private Mode

While it's on, your plays aren't counted or scrobbled, your Discord status is hidden, and what you play isn't used for later suggestions from Spotify.

## Analytics and crash reports

None right now. If they're added later, they'll be listed here.

## Privacy policies of third-party services

The services on this page handle the data they receive under their own policies:

- Music: [Spotify](https://www.spotify.com/legal/privacy-policy/), [Deezer](https://www.deezer.com/legal/personal-datas), [Apple Music](https://www.apple.com/legal/privacy/)
- Friends and status: [Discord](https://discord.com/privacy), [Lanyard](https://github.com/Phineas/lanyard)
- Artist links and covers: [MusicBrainz](https://metabrainz.org/privacy), [Cover Art Archive](https://archive.org/about/terms), [Wikidata](https://foundation.wikimedia.org/wiki/Policy:Privacy_policy)
- Updates: [GitHub](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement)

## Questions

If something here isn't clear, [open an issue](https://github.com/davekai/navia/issues).
