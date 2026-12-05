import SwiftUI

struct DiscoverPage: View {
    let shell: ShellModel
    let tab: DiscoverTab
    @Environment(\.pageContext[atMost: 760]) private var one

    var body: some View {
        PageFrame(shell: shell, refresh: tab == .forYou ? nil : .rows) {
            PageScroll { content }
        }
    }

    @ViewBuilder private var content: some View {
        switch tab {
        case .forYou: forYou
        case .new: new
        case .radio: radio
        }
    }

    @ViewBuilder private func roundups(_ years: [Int]) -> some View {
        if !years.isEmpty {
            Shelf(title: L("Your Roundups")) { ForEach(years, id: \.self) { year in RoundupYearCard(year: year, shell: shell) { shell.openRoundup(year: year) } } }
        }
    }

    @ViewBuilder private var forYou: some View {
        let top = shell.library.yourTop()
        let years = shell.library.roundupYears()
        if let rows = shell.library.forYou() {
            if !rows.mixes.isEmpty {
                Shelf(title: L("Your Mixes")) { ForEach(rows.mixes) { mix in
                    MixCard(mix: mix, shell: shell) { shell.go(.mix(mix.id)) }
                } }
            }
            let season = shell.library.roundupOffer?.banner == true
            if season { roundups(years) }
            YourTopSection(shell: shell, lists: top)
            if !season { roundups(years) }
            albumShelf(L("New to You"), rows.newToYou)
            albumShelf(L("Unplayed from Your Top Artists"), rows.unplayed)
            SongShelf(title: L("Forgotten Favorites"), note: L("Not played in 6 months"), songs: rows.forgotten, shell: shell)
            albumShelf(L("On This Day"), rows.onThisDay, note: dayAndMonth(day: coreLocalDay()))
            albumShelf(L("Not Played Recently"), rows.notPlayedRecently)
            if rows.isEmpty && top.isEmpty {
                LibraryEmptyState(library: shell.library, symbol: "clock", title: L("Nothing here yet"), hint: L("Play some music and these rows fill in."))
            }
        }
    }

    @ViewBuilder private func albumShelf(_ title: String, _ albums: [AlbumRow], note: String? = nil) -> some View {
        if !albums.isEmpty {
            let shared = albums.sharedNames
            Shelf(title: title, note: note) { ForEach(albums) { album in AlbumCard(album: album, shell: shell, showEdition: shared.contains(album.name.lowercased())) { shell.go(.album(album.id)) } } }
        }
    }

    @ViewBuilder private var new: some View {
        let library = shell.library
        let releases = library.newReleases()
        let upcoming = library.upcomingHome()
        let recent = library.recentAlbums(limit: 22)
        let features = NewFeature.pick(releases: releases, upcoming: upcoming, recent: recent)
        if features.isEmpty {
            LibraryEmptyState(library: library, symbol: "music.note.list", title: L("Nothing here yet"))
        } else {
            let featured = Set(features.map(\.id))
            featureRow(features)
            let shelf = releases.albums.filter { !featured.contains(NewFeature.albumID($0.id)) }
            if !shelf.isEmpty {
                let shared = shelf.sharedNames
                Shelf(title: L("New Releases"), note: releases.year.map { L("Released in {year}", ["year": String($0)]) }) {
                    ForEach(shelf) { album in
                        AlbumCard(album: album, released: releases.year == nil, shell: shell, showEdition: shared.contains(album.name.lowercased())) { shell.go(.album(album.id)) }
                    }
                }
            }
            UpcomingShelf(albums: upcoming.filter { !featured.contains(NewFeature.upcomingID($0.id)) }, shell: shell)
            SongShelf(title: L("Recently Added Songs"), songs: library.latestSongs(limit: 8), shell: shell, showAlbum: false)
            albumShelf(L("Recently Added Albums"), recent.filter { !featured.contains(NewFeature.albumID($0.id)) })
        }
    }

    private func featureRow(_ features: [NewFeature]) -> some View {
        Group {
            if one {
                VStack(spacing: T.px(13)) { ForEach(features) { feature($0) } }
            } else {
                HStack(alignment: .top, spacing: T.px(13)) { ForEach(features) { feature($0).frame(maxWidth: .infinity) } }
            }
        }
        .padding(.horizontal, T.gutter)
    }

    private func feature(_ item: NewFeature) -> some View {
        Button { shell.go(item.route) } label: {
            VStack(alignment: .leading, spacing: 0) {
                Text(item.label).textCase(.uppercase).font(.navia(T.textSM, .semibold)).tracking(0.03 * T.textSM).foregroundStyle(T.t2.color)
                Text(item.title).font(.navia(T.textFeature, .medium)).lineLimit(1).fullTextHelp(item.title).padding(.top, T.px(4))
                Text(item.artist).font(.navia(T.textFeature, .semibold)).foregroundStyle(T.t2.color).lineLimit(1).fullTextHelp(item.artist).padding(.bottom, T.px(14))
                ZStack {
                    (item.tintHex.flatMap(RGBA.init(hex:)) ?? T.tintFallback).color
                    ArtworkView(url: item.artworkURL, blurred: true)
                        .scaleEffect(1.4)
                        .blur(radius: T.heroGlowBlur)
                        .saturation(T.heroGlowSaturation)
                        .opacity(T.heroGlowOpacity)
                    ArtworkView(url: item.artworkURL, size: .square(T.px(284) * 0.8))
                        .clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
                        .artShadow()
                }
                .frame(height: T.px(284))
                .frame(maxWidth: .infinity)
                .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .rightClickMenu { item.album.map { AlbumMenu.entries($0, shell: shell) } ?? item.upcoming.map { UpcomingMenu.entries($0, shell: shell) } ?? [] }
    }

    @ViewBuilder private var radio: some View {
        let stations = shell.library.stations
        if !stations.isEmpty {
            VStack(alignment: .leading, spacing: T.px(14)) {
                SectionTitle(title: L("Stations")).padding(.leading, T.gutter)
                HStack(spacing: T.cardGap) { ForEach(stations) { station in StationCard(shell: shell, station: station) } ; Spacer(minLength: 0) }
                    .padding(.horizontal, T.gutter)
            }
        }
        if stations.isEmpty {
            LibraryEmptyState(library: shell.library, symbol: "dot.radiowaves.left.and.right", title: L("No radio stations"))
        }
    }
}

private struct YourTopSection: View {
    let shell: ShellModel
    let lists: [TopList]
    @PageState("topRange") private var picked: TopRange? = nil

    var body: some View {
        if !lists.isEmpty {
            let list = lists.first { $0.range == picked } ?? lists.first
            VStack(alignment: .leading, spacing: T.topRowGap) {
                ShelfHead(title: L("Your Top"))
                if let list {
                    if lists.count > 1 {
                        SegmentedChoice(look: .glass, value: list.range, options: lists.map { .init(value: $0.range, label: $0.range.label) },
                                        accent: shell.theme.accent, label: L("Your Top")) { picked = $0 }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, T.gutter)
                    }
                    SongColumnsView(songs: list.songs, shell: shell, source: PlaySource(name: L("Your Top")))
                    if !list.albums.isEmpty {
                        let shared = list.albums.sharedNames
                        Shelf(title: L("Your Top"), head: false) {
                            ForEach(list.albums) { album in AlbumCard(album: album, shell: shell, showEdition: shared.contains(album.name.lowercased())) { shell.go(.album(album.id)) } }
                        }
                    }
                    if !list.artists.isEmpty {
                        Shelf(title: L("Your Top"), head: false) { ForEach(list.artists) { artist in ArtistCard(artist: artist, shell: shell) { shell.go(.artist(artist.id)) } } }
                    }
                }
            }
        }
    }
}

private struct StationCard: View {
    let shell: ShellModel
    let station: RadioStation
    @State private var hovering = false

    var body: some View {
        let on = shell.player.station == station
        let playing = on && shell.player.isPlaying
        Button {
            if on { shell.player.togglePlayPause() } else { shell.player.playStation(station) }
        } label: {
            ZStack(alignment: .bottomLeading) {
                LinearGradient(colors: [shell.theme.accent.color, shell.theme.accent.mixed(with: RGBA(0, 0, 0), amount: 0.4).color], startPoint: .topLeading, endPoint: .bottomTrailing)
                VStack(alignment: .leading, spacing: 0) {
                    Text(station.name).font(.navia(T.textFeature, .semibold)).lineLimit(1).fullTextHelp(station.name)
                    Text(on ? (playing ? L("Playing now") : L("Paused")) : L("Internet radio")).font(.navia(T.textMD)).foregroundStyle(T.t2.color)
                }
                .padding(T.px(16))
                if hovering || on {
                    Image(systemName: playing ? "pause.fill" : "play.fill")
                        .font(.system(size: T.px(15)))
                        .contentTransition(Motion.isReduced ? .identity : .symbolEffect(.replace))
                        .frame(width: T.px(34), height: T.px(34))
                        .background(Circle().fill(T.hover.color))
                        .padding(T.px(14))
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                }
            }
            .frame(width: T.px(300), height: T.px(150))
            .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .rightClickMenu { StationMenu.entries(station, shell: shell) }
        .accessibilityLabel(playing ? L("Pause {title}", ["title": station.name]) : L("Play {title}", ["title": station.name]))
    }
}

struct NewFeature: Identifiable {
    let id: String
    let label: String
    let title: String
    let artist: String
    let artworkURL: URL?
    let tintHex: String?
    let route: Route
    let album: AlbumRow?
    var upcoming: UpcomingAlbum? = nil

    static let count = 3

    static func albumID(_ id: String) -> String { "album:\(id)" }
    static func upcomingID(_ id: UInt64) -> String { "upcoming:\(id)" }

    static func pick(releases: NewReleases, upcoming: [UpcomingAlbum], recent: [AlbumRow]) -> [NewFeature] {
        let library = releases.albums.prefix(count).map { album in
            let when = album.releaseDay.map { dayAndMonth(day: $0) } ?? releases.year.map(String.init) ?? ""
            return NewFeature(album, label: L("New Release • {date}", ["date": when]))
        }
        let now = Date()
        let deezer = upcoming.prefix(count - library.count).map { album in
            let when = releaseDay(album.releaseDate).map { dayAndMonth(day: $0) } ?? ""
            let label = TimeLeft(album, now: now).out ? L("Out Now • {date}", ["date": when]) : L("Coming • {date}", ["date": when])
            return NewFeature(id: upcomingID(album.id), label: label, title: album.title, artist: album.artist, artworkURL: album.coverURL,
                              tintHex: nil, route: .upcoming(album.id), album: nil, upcoming: album)
        }
        if !library.isEmpty || !deezer.isEmpty { return library + deezer }
        return recent.prefix(count).map { album in
            NewFeature(album, label: L("Recently Added • {date}", ["date": album.addedDay.map { dayAndMonth(day: $0) } ?? ""]))
        }
    }

    private init(_ album: AlbumRow, label: String) {
        self.init(id: Self.albumID(album.id), label: label, title: album.name, artist: album.artist, artworkURL: album.artworkURL,
                  tintHex: album.tintHex, route: .album(album.id), album: album)
    }

    private init(id: String, label: String, title: String, artist: String, artworkURL: URL?, tintHex: String?, route: Route, album: AlbumRow?, upcoming: UpcomingAlbum? = nil) {
        (self.id, self.label, self.title, self.artist, self.artworkURL, self.tintHex, self.route, self.album, self.upcoming) = (id, label, title, artist, artworkURL, tintHex, route, album, upcoming)
    }

    private static func releaseDay(_ iso: String) -> Int? {
        let parts = iso.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3 else { return nil }
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(identifier: "UTC")!
        return utc.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2])).map { Int($0.timeIntervalSince1970 / 86_400) }
    }
}
