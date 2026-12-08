import SwiftUI

struct AlbumsPage: View {
    let shell: ShellModel
    let scope: AlbumScope
    @State private var holder = Once<any AlbumsViewModel>()
    @State private var filtersHolder = Once<FiltersModel>()
    @State private var listed = Once<any SongsViewModel>()
    @State private var pick = AlbumPick.first
    @AppStorage("albumLayout") private var layout = PageLayout.grid.rawValue
    @Environment(\.pageMemory) private var memory
    @Environment(\.pageContext.dockUnder) private var dockUnder
    @Environment(\.isSnapshot) private var isSnapshot

    private var heading: String {
        if case .artist(_, let section) = scope { return section.title }
        return L("Albums")
    }

    private var ownerName: String? {
        if case .artist(let id, _) = scope { return shell.library.artist(id: id)?.name }
        return nil
    }

    /// Cards name the album's artist, except on an artist's own sections.
    private var byArtist: Bool {
        if case .artist(_, let section) = scope { return section != .appearsOn }
        return false
    }

    var body: some View {
        let albums = holder.get("albums", in: memory, read: { $0.query }, restore: { $0.query = $1 }) {
            let model = shell.library.albums(scope: scope)
            // A link can ask for a sort, such as Home's Recently Added opening Albums by date added.
            if let sort = shell.takeAlbumsSort() { model.sort = sort }
            return model
        }
        let filters = filtersHolder.get("filters", in: memory, read: { $0.pageState }, restore: { $0.pageState = $1 }) {
            let model = FiltersModel(core: (shell.library as? CoreLibraryModel)?.core, page: .albums)
            model.onChange = { [weak albums] settings in albums?.filterSettings = settings }
            return model
        }
        let narrowed = !albums.query.isEmpty || filters.isFiltering
        let total = albums.count == 0 ? nil : Ln("{count} album", "{count} albums", albums.count)
        PageFrame(shell: shell, nav: .none, title: heading, detail: ownerName ?? (narrowed ? Ln("{count} match", "{count} matches", albums.count) : total), edgeFade: layout == PageLayout.split.rawValue && albums.count > 0, refresh: .library) {
            GlassGroup {
                SortButton(symbol: "arrow.up.arrow.down", label: L("Sort"), options: sorts, title: \.label, current: albums.sort, descending: sortDirection(true, get: { albums.descending }, set: { albums.descending = $0 })) { albums.sort = $0 }
            }
            LayoutToggle(layout: $layout)
            SearchPill(placeholder: L("Search Albums"), text: Binding(get: { albums.query }, set: { albums.query = $0 }), accent: shell.theme.accent)
        } content: {
            Group {
                if albums.count == 0 {
                    PageScroll(row: { filterRow(filters) }) { emptyState(albums, filters: filters) }
                } else if layout == PageLayout.split.rawValue {
                    split(albums, filters: filters)
                } else {
                    grid(albums, filters: filters)
                }
            }
            .task(id: albums.count > 0) { await filters.load() }
        }
    }

    @ViewBuilder private func filterRow(_ filters: FiltersModel) -> some View {
        if !filters.available.isEmpty {
            FilterRow(shell: shell, filters: filters)
                .padding(.horizontal, T.gutter)
        }
    }

    private var sorts: [AlbumSort] { [.plays, .recent, .name, .year] }

    @ViewBuilder private func emptyState(_ albums: any AlbumsViewModel, filters: FiltersModel) -> some View {
        if albums.isLoading {
            PageLoadingView()
        } else if filters.isFiltering {
            EmptyStateView(symbol: "magnifyingglass", title: L("No albums match"),
                           hint: albums.query.isEmpty ? filteredHint(filters) : L("Nothing matches “{query}” with these filters.", ["query": albums.query]),
                           actionTitle: L("Clear All")) {
                albums.query = ""
                filters.clear()
            }
        } else if !albums.query.isEmpty {
            EmptyStateView(symbol: "magnifyingglass", title: L("No albums match"), hint: L("Nothing here matches “{query}”.", ["query": albums.query]),
                           actionTitle: L("Clear Search")) { albums.query = "" }
        } else {
            LibraryEmptyState(library: shell.library, symbol: "square.stack", title: L("No albums"))
        }
    }

    private func filteredHint(_ filters: FiltersModel) -> String {
        if filters.value(.favorite) == nil { return L("No albums here are in this genre.") }
        return filters.value(.genre) == nil ? L("No favorite albums here.") : L("No favorite albums here are in this genre.")
    }

    private func grid(_ albums: any AlbumsViewModel, filters: FiltersModel) -> some View {
        PageScroll(row: { filterRow(filters) }) {
            LazyCardGrid(count: albums.count) { index, width in
                if let album = albums.album(at: index) {
                    AlbumCard(album: album, width: width, byArtist: byArtist, shell: shell) { shell.go(.album(album.id)) }
                }
            }
        }
    }

    private func split(_ albums: any AlbumsViewModel, filters: FiltersModel) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            filterRow(filters)
                .padding(.top, PagePadding.rowTop)
                .padding(.bottom, T.filterRowGap)
                .padding(.trailing, dockUnder)
            splitView(albums, top: filters.available.isEmpty ? PagePadding.top : 0)
        }
    }

    private func splitView(_ albums: any AlbumsViewModel, top: CGFloat) -> some View {
        SplitView(top: top) {
            SplitItem(on: pick == .all, last: albums.count == 0, title: L("All Albums"), subtitle: "\(albumCount(albums.count)) • \(songCount(albums.totalSongs))", action: { pick = .all }) {
                Image(systemName: "square.stack").font(.system(size: T.splitGlyph))
            }
            ForEach(0..<albums.count, id: \.self) { index in
                AlbumSplitRow(albums: albums, index: index, pick: pick, shell: shell) { pick = .album($0, index: index) }
            }
        } detail: {
            AlbumSplitDetail(shell: shell, albums: albums, pick: pick, songs: { listed.get { albums.listedAlbumsSongs() } })
        }
    }
}

private enum AlbumPick: Equatable {
    case first, all
    case album(AlbumRow, index: Int)

    func shows(_ album: AlbumRow, at index: Int) -> Bool {
        switch self {
        case .first: index == 0
        case .all: false
        case .album(let picked, _): picked.id == album.id
        }
    }
}

private struct AlbumSplitRow: View {
    let albums: any AlbumsViewModel
    let index: Int
    let pick: AlbumPick
    let shell: ShellModel
    let action: (AlbumRow) -> Void

    var body: some View {
        let album = albums.album(at: index)
        SplitItem(on: album.map { pick.shows($0, at: index) } ?? false, last: index == albums.count - 1, title: album?.name ?? "",
                  subtitle: album.map { [$0.year.map(String.init), songCount($0.songCount)].compactMap { $0 }.joined(separator: " • ") } ?? "",
                  action: { if let album { action(album) } }) {
            ArtworkView(url: album?.artworkURL)
                .clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
        }
        .rightClickMenu { album.map { AlbumMenu.entries($0, shell: shell) } ?? [] }
        .collectionDrag({ album.map { .album($0, shell: shell) } }, shell: shell)
    }
}

private struct AlbumSplitDetail: View {
    let shell: ShellModel
    let albums: any AlbumsViewModel
    let pick: AlbumPick
    let songs: () -> any SongsViewModel
    @Environment(\.pageContext.hasBar) private var hasBar

    var body: some View {
        switch pick {
        case .all:
            let songs = songs()
            SongsTable(songs: songs, shell: shell, revision: songs.revision, editRevision: songs.editRevision, nowPlayingID: shell.player.current?.id,
                       bottomInset: PagePadding.bottom(hasBar: hasBar), keep: "table-all")
        case .first:
            if let album = albums.album(at: 0) { AlbumDetail(shell: shell, album: album, embedded: true).id(album.id) }
        case .album(let picked, let index):
            let album = albums.album(at: index).flatMap { $0.id == picked.id ? $0 : nil } ?? picked
            AlbumDetail(shell: shell, album: album, embedded: true).id(album.id)
        }
    }
}
