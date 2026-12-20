import NaviaCoreFFI
import SwiftUI

/// An album's own page, tinted from its artwork.
struct AlbumPage: View {
    let shell: ShellModel
    let id: String

    var body: some View {
        PageFrame(shell: shell, nav: .icons) {
            if let album = shell.library.albumSoon(id: id) {
                AlbumDetail(shell: shell, album: album)
            } else if shell.library.readingAlbum(id) {
                // read off the main thread, under the page's entrance.
                Color.clear
            } else {
                PageScroll { EmptyStateView(symbol: "square.stack", title: L("This album isn't in the library")) }
            }
        }
        .pageTone(hex: shell.library.liveTint(id))
    }
}

/// One album's artwork, title, actions and songs. Used as a page and inside the Albums split view.
struct AlbumDetail: View {
    let shell: ShellModel
    let album: AlbumRow
    var embedded = false
    @State private var holder = Once<any SongsViewModel>()
    @Environment(\.pageMemory) private var memory
    @Environment(\.pageContext.gutter) private var gutter
    @Environment(\.pageContext.end) private var end
    @Environment(\.pageContext.dockUnder) private var dockUnder
    @Environment(\.pageContext.hasBar) private var hasBar
    @Environment(\.pageInk) private var ink
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let songs = holder.get("songs-\(album.id)", in: memory) { shell.library.songs(forAlbum: album.id) }
        let header = AlbumHeader(shell: shell, album: album, songs: songs, embedded: embedded)
            .padding(.leading, gutter)
            .padding(.trailing, end + gutter + dockUnder)
            .padding(.top, PagePadding.top)
            .padding(.bottom, T.albumSectionGap)
        let hosted = header.background(alignment: .top) { if !embedded { PageBackdrop(top: .tint(album.tintHex ?? "2a2b33")) } }

        ZStack(alignment: .top) {
            if isSnapshot {
                hosted.frame(maxHeight: .infinity, alignment: .top)
            } else if songs.totalCount == 0 {
                VStack(spacing: 0) {
                    hosted
                    if songs.isLoading { PageLoadingView(compact: true) } else { EmptyStateView(title: L("No songs in this album"), compact: true) }
                }
                .frame(maxHeight: .infinity, alignment: .top)
            } else {
                SongsTable(songs: songs, shell: shell, revision: songs.revision, editRevision: songs.editRevision,
                           nowPlayingID: shell.player.current?.id, variant: .album, pageHeader: AnyView(hosted),
                           bottomInset: PagePadding.bottom(hasBar: hasBar), discs: discs(songs),
                           trailing: trailing(footer: shell.library.albumFooter(album: album), more: shell.library.moreBy(album: album)),
                           heat: shell.deezerChoice == true ? AlbumHeat(ranks: shell.library.albumHeat(album: album), tint: Tint(hex: album.tintHex).fg) : nil,
                           keep: "table-\(album.id)")
            }
            if songs.count == 0 && songs.totalCount > 0 && !isSnapshot {
                EmptyStateView(symbol: "magnifyingglass", title: L("No songs match"),
                               hint: songs.query.isEmpty ? L("No songs on this album are in this filter.") : L("Nothing in this album matches “{query}”.", ["query": songs.query]),
                               compact: true, actionTitle: L("Clear")) { songs.query = ""; songs.filter = .all }
                    .padding(.top, PagePadding.top + T.heroArt + T.px(140))
            }
        }
        .onChange(of: album.id, initial: true) { shell.library.reaskMissingHeat(album: album) }
    }
}

extension AlbumDetail {
    /// the key changes with everything that can change the height, because the table only measures on a new key.
    fileprivate func trailing(footer: [String], more: MoreBy?) -> TrailingSongs? {
        guard !footer.isEmpty || more != nil else { return nil }
        let width = footer.isEmpty ? "" : "\(Int((end + dockUnder).rounded()))"
        let ids = more.map { [$0.artist.id] + $0.albums.map(\.id) } ?? []
        let section = VStack(alignment: .leading, spacing: 0) {
            if !footer.isEmpty { footerLines(footer) }
            if let more { moreBy(more) }
        }
        return .section(AnyView(section), key: (footer + [width] + ids).joined(separator: " "))
    }

    private func footerLines(_ lines: [String]) -> some View {
        VStack(alignment: .leading, spacing: T.albumFooterLineGap) {
            ForEach(lines, id: \.self) { Text(verbatim: $0).fixedSize(horizontal: false, vertical: true) }
        }
        .font(.navia(T.textXS))
        .foregroundStyle(ink.t3.color)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.leading, gutter)
        .padding(.trailing, end + gutter + dockUnder)
        .padding(.top, T.albumFooterTop)
    }

    /// "More by <album artist>" after the songs. It's hosted in the table, so it takes the page context and side
    /// room itself.
    fileprivate func moreBy(_ more: MoreBy) -> some View {
        let shared = more.albums.sharedNames
        return Shelf(title: L("More by {name}", ["name": more.artist.name]),
                     more: ShelfMore(title: L("See Discography")) { shell.openAlbums(.artist(more.artist.id, nil), sort: .year) }) {
            ForEach(more.albums) { other in
                AlbumCard(album: other, byArtist: true, shell: shell, showEdition: shared.contains(other.name.lowercased())) { shell.go(.album(other.id)) }
            }
        }
        .padding(.top, T.sectionGap)
        .padding(.trailing, end + dockUnder)
        .foregroundStyle(T.t1.color)
    }

    /// Disc names for the song list's headers, only when the album spans more than one disc.
    fileprivate func discs(_ songs: any SongsViewModel) -> [Int: String]? {
        Set(songs.entireList().compactMap(\.disc)).count > 1 ? album.discTitles : nil
    }
}

private struct AlbumHeader: View {
    let shell: ShellModel
    let album: AlbumRow
    let songs: any SongsViewModel
    let embedded: Bool
    @Environment(\.pageContext[atMost: 620]) private var stacked

    private var tint: Tint { Tint(hex: album.tintHex) }

    var body: some View {
        let library = shell.library
        let current = library.album(id: album.id) ?? album
        let tracks = songs.entireList()
        VStack(alignment: .leading, spacing: T.albumSectionGap) {
            AlbumHead(artworkURL: album.artworkURL, stacked: stacked, motion: embedded ? nil : AlbumMotion(shell: shell, albumID: album.id)) {
                AlbumTitle(name: album.name, explicit: album.isExplicit)
                artistLine.padding(.top, T.albumArtistGap)
                metaLine.padding(.top, T.albumMetaGap)
                if !album.blurb.isEmpty {
                    HeaderDescription(about: AboutText(title: album.name, subtitle: album.artist.isEmpty ? nil : album.artist, art: album.artworkURL.map { .artwork($0, .album) }, text: album.blurb), shell: shell)
                        .padding(.top, T.albumArtistGap)
                }
            }
            ActionRow(spacing: T.px(8)) {
                PlayActions(songs: tracks, shell: shell) {
                    if library.favoritesOn {
                        IconButton(symbol: "heart", label: L("Favorite"), active: current.isFavorite, inGlass: true, pop: true) { library.toggleFavorite(album: album.id) }
                    }
                    DownloadToggle(kind: .album, id: album.id, name: album.name, hasSongs: !tracks.isEmpty, shell: shell)
                    if embedded {
                        IconButton(symbol: "arrow.up.right", label: L("Go to Album"), inGlass: true) { shell.go(.album(album.id)) }
                    }
                    MenuIconButton(symbol: "ellipsis", label: L("More")) { AlbumMenu.entries(current, shell: shell) }
                }
            } trailing: {
                GlassGroup {
                    MenuIconButton(symbol: "rectangle.split.2x1", label: L("Columns"), size: T.menuButtonGlyph) { AlbumColumn.menu(deezer: shell.deezerChoice == true) }
                }
                GlassGroup {
                    SortButton(symbol: "line.3.horizontal.decrease", label: L("Filter songs"), options: SongFilter.offered(favorites: shell.library.favoritesOn), title: \.label, current: songs.filter) { songs.filter = $0 }
                }
                SearchPill(placeholder: L("Search Album"), text: Binding(get: { songs.query }, set: { songs.query = $0 }), accent: shell.theme.accent)
            }
        }
        .foregroundStyle(T.t1.color)
    }

    @ViewBuilder private var artistLine: some View {
        if album.credits.filter({ $0.artistID != nil }).count > 1 {
            // Several album artists, each its own link.
            LinkedText(pieces: LinkPiece.artist(album), shell: shell)
                .font(.navia(T.textSubtitle, T.albumArtistWeight))
                .foregroundStyle(tint.fg.color)
        } else {
            AlbumArtistLine(name: album.artist, artistID: album.artistID, color: tint.fg, shell: shell)
        }
    }

    private var metaLine: some View {
        let hiRes = songs.entireList().contains(where: \.isHiRes)
        return HStack(spacing: 0) {
            if !album.genre.isEmpty {
                LinkedText(pieces: [LinkPiece(id: 0, text: album.genre, route: .songs(genre: album.genre))], shell: shell)
                    .fontWeight(T.albumMetaWeight).foregroundStyle(tint.fg.color)
                Text(" • ")
            }
            if let year = album.year { Text("\(String(year)) • ") }
            // The edition as its own meta item, like "Deluxe Edition".
            if let edition = album.edition { Text("\(edition) • ") }
            Text(songsAndLength(album.songCount, seconds: album.duration))
            if let status = shell.library.synced?.status(.album, album.id) { Text(" • " + SyncedDownloads.statusText(status)) }
            if hiRes {
                Text(" • ")
                Image(systemName: "waveform").font(.system(size: T.hiResGlyph)).padding(.trailing, T.px(5))
                Text(L("Hi-res Lossless"))
            }
        }
        .font(.navia(T.albumMetaText, T.albumMetaWeight))
        .foregroundStyle(tint.fgDim.color)
    }
}

/// the album whose motion cover takes the place of its art.
struct AlbumMotion {
    let shell: ShellModel
    let albumID: String
}

struct AlbumHead<Info: View>: View {
    let artworkURL: URL?
    let stacked: Bool
    var motion: AlbumMotion? = nil
    @ViewBuilder var info: Info
    @Environment(\.pageCovered) private var covered

    var body: some View {
        (stacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: T.albumHeadGap)) : AnyLayout(HStackLayout(alignment: .top, spacing: T.albumHeadGap))) {
            ArtworkView(url: artworkURL, animates: true)
                .overlay { if let motion { motionCover(motion) } }
                .frame(width: T.heroArt, height: T.heroArt)
                .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
                .artShadow()
            VStack(alignment: .leading, spacing: 0) { info }
                .padding(.top, T.albumInfoPadTop)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func motionCover(_ motion: AlbumMotion) -> some View {
        let side = T.heroArt
        return AppleArtRead(shell: motion.shell, kind: .album, id: AppleArt.motionAllowed ? motion.albumID : nil, box: { _ in CGSize(width: side, height: side) }) { shown in
            if let video = shown?.art?.video, let core = (motion.shell.library as? CoreLibraryModel)?.core {
                MotionVideo(key: "album:\(motion.albumID)", video: video, core: core, playing: !covered)
            }
        }
    }
}

struct AlbumTitle: View {
    let name: String
    let explicit: Bool

    var body: some View {
        Text(title: name, explicit: explicit, size: T.textTitle, weight: T.titleWeight.ns).font(.navia(T.textTitle, T.titleWeight)).foregroundStyle(T.tEm.color).lineSpacing(T.px(2)).lineLimit(2).truncationMode(.tail).fullTextHelp(name)
    }
}

struct AlbumArtistLine: View {
    let name: String
    let artistID: String?
    let color: RGBA
    let shell: ShellModel

    var body: some View {
        if let artistID {
            Button { shell.go(.artist(artistID)) } label: {
                HStack(spacing: T.px(5)) {
                    Text(name).lineLimit(1).truncationMode(.tail).fullTextHelp(name)
                    Image(systemName: "chevron.right").font(.system(size: T.albumArtistChevronGlyph, weight: T.glyphWeight))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .font(.navia(T.textSubtitle, T.albumArtistWeight))
            .foregroundStyle(color.color)
        } else {
            Text(name).font(.navia(T.textSubtitle, T.albumArtistWeight)).foregroundStyle(color.color)
        }
    }
}

