import NaviaCoreFFI
import SwiftUI

struct HomePage: View {
    let shell: ShellModel

    var body: some View {
        let library = shell.library
        let essentials = library.essentialsArtists(limit: 12)
        let world = library.worldOf()
        let recent = library.recentAlbums(limit: Int(shelfCount.homeAlbums))
        let top = library.topAlbums(limit: Int(shelfCount.homeAlbums))
        let repeating = library.onRepeat()
        let because = library.becauseYouPlayed()
        let rotation = library.backInRotation()
        let stations = library.artistStations()
        let inspired = library.mixesInspired()
        let upcoming = library.upcomingHome()
        let banner = library.roundupOffer.flatMap { $0.banner ? library.roundup(year: $0.year) : nil }
        let picks = library.artistPicksOffered && !library.artistOffer().isEmpty
        PageFrame(shell: shell, nav: .icons, refresh: .rows) {
            PageScroll {
                if essentials.isEmpty && world == nil && recent.isEmpty && top.isEmpty && repeating.isEmpty && because == nil && stations.isEmpty && inspired.isEmpty && rotation.isEmpty && banner == nil && !picks {
                    LibraryEmptyState(library: library, symbol: "music.note.list", title: L("Nothing here yet"))
                } else {
                    if let banner { RoundupBanner(shell: shell, roundup: banner) }
                    if picks { ArtistPickCard(shell: shell) }
                    if !stations.isEmpty {
                        Shelf(title: L("Artist Radio"), note: L("Non-stop music from the artists you've been playing")) {
                            ForEach(stations) { station in
                                ArtistStationCard(station: station, shell: shell) { shell.startArtistRadio(station.seed) }
                            }
                        }
                    }
                    if !inspired.isEmpty {
                        PagedShelf(title: L("Mixes inspired by"), note: L("From songs you love and play lately"), count: inspired.count) { index in
                            let song = inspired[index]
                            WideSongRow(song: song, shell: shell) { shell.startSongRadio(song) }
                        }
                    }
                    SongShelf(title: L("On Repeat"), note: L("Last 4 weeks"), songs: repeating, shell: shell)
                    if let world, !world.albums.isEmpty {
                        Shelf(title: L("World of {name}", ["name": world.artist.name]), action: { shell.go(.artist(world.artist.id)) }) {
                            let shared = world.albums.sharedNames
                            ForEach(world.albums) { album in
                                AlbumCard(album: album, shell: shell, showEdition: shared.contains(album.name.lowercased())) { shell.go(.album(album.id)) }
                            }
                        }
                    }
                    if let because {
                        Shelf(title: L("Because you've been playing {name}", ["name": because.seed.name]), action: { shell.go(.artist(because.seed.id)) }) {
                            ForEach(because.artists) { artist in ArtistCard(artist: artist, shell: shell) { shell.go(.artist(artist.id)) } }
                        }
                    }
                    albumShelf(L("Recently Added"), recent) { shell.openAlbums(sort: .recent) }
                    UpcomingShelf(albums: upcoming, shell: shell)
                    if !essentials.isEmpty {
                        Shelf(title: L("Essentials"), action: { shell.go(.artists) }) {
                            ForEach(essentials) { artist in
                                PlayTile(artist: artist, band: L("Essentials"), title: L("{name} Essentials", ["name": artist.name]), subtitle: subtitle(artist), shell: shell) {
                                    library.essentialsSongs(for: artist)
                                }
                            }
                        }
                    }
                    albumShelf(L("Most Played"), top) { shell.go(.albums(.all)) }
                    if !rotation.isEmpty {
                        Shelf(title: L("Back in Rotation")) {
                            ForEach(rotation) { artist in ArtistCard(artist: artist, shell: shell) { shell.go(.artist(artist.id)) } }
                        }
                    }
                }
            }
            // the artists Home leads to most, kept ready so their pages open whole.
            .task(id: (stations.map(\.seed.id) + [world?.artist.id].compactMap { $0 }).joined(separator: " ")) {
                // after Home has settled, so opening and scrolling it don't share the time.
                try? await Task.sleep(for: .seconds(T.homePrefetchWait))
                guard !Task.isCancelled else { return }
                for id in (stations.map(\.seed.id) + [world?.artist.id].compactMap { $0 }).prefix(T.artistPrefetchHome) { shell.prefetch(artist: id) }
            }
        }
    }

    private func subtitle(_ artist: ArtistRow) -> String {
        let genre = shell.library.essentialsSongs(for: artist).first?.genre ?? ""
        return genre.isEmpty ? L("Music") : genre
    }

    @ViewBuilder private func albumShelf(_ title: String, _ albums: [AlbumRow], open: @escaping () -> Void) -> some View {
        if !albums.isEmpty {
            let shared = albums.sharedNames
            Shelf(title: title, action: open) {
                ForEach(albums) { album in
                    AlbumCard(album: album, shell: shell, showEdition: shared.contains(album.name.lowercased())) { shell.go(.album(album.id)) }
                }
            }
        }
    }
}
