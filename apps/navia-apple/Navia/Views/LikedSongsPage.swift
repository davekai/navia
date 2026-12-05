import SwiftUI

/// Every song this user favorited, newest first. Built in, so it isn't a playlist and can't be reordered.
struct LikedSongsPage: View {
    let shell: ShellModel
    @State private var holder = Once<any SongsViewModel>()
    @Environment(\.pageMemory) private var memory
    @Environment(\.pageContext.dockUnder) private var dockUnder
    @Environment(\.pageContext.hasBar) private var hasBar
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let songs = holder.get("songs", in: memory) { shell.library.likedSongs() }
        let all = songs.entireList()
        let header = LikedHeader(shell: shell, songs: songs, tracks: all)
            .padding(.leading, T.gutter)
            .padding(.trailing, T.gutter + dockUnder)
            .padding(.top, PagePadding.top)
            .padding(.bottom, T.sectionGap)
            .background(alignment: .top) { PageBackdrop(top: .toneTint) }
        PageFrame(shell: shell, nav: .icons, edgeFade: true) {
            EmptyView()
        } content: {
            ZStack(alignment: .top) {
                if isSnapshot {
                    header.frame(maxHeight: .infinity, alignment: .top)
                } else if songs.count == 0 {
                    VStack(spacing: 0) {
                        header
                        empty(songs)
                    }
                    .frame(maxHeight: .infinity, alignment: .top)
                } else {
                    SongsTable(songs: songs, shell: shell, revision: songs.revision, editRevision: songs.editRevision,
                               nowPlayingID: shell.player.current?.id, pageHeader: AnyView(header),
                               bottomInset: PagePadding.bottom(hasBar: hasBar), sort: songs.sort, descending: songs.descending)
                }
            }
        }
        .pageTone(id: "liked", cover: .bundled(.likedSongs))
    }

    @ViewBuilder private func empty(_ songs: any SongsViewModel) -> some View {
        if !songs.query.isEmpty {
            EmptyStateView(symbol: "magnifyingglass", title: L("No songs match"), hint: L("Nothing in Liked Songs matches “{query}”.", ["query": songs.query]), compact: true, actionTitle: L("Clear")) { songs.query = "" }
        } else if songs.isLoading {
            PageLoadingView()
        } else {
            LibraryEmptyState(library: shell.library, symbol: "heart", title: L("No liked songs yet"), hint: L("Click the heart on a song to like it."))
        }
    }
}

private struct LikedHeader: View {
    let shell: ShellModel
    let songs: any SongsViewModel
    let tracks: [SongRow]

    var body: some View {
        VStack(alignment: .leading, spacing: T.headActionsGap) {
            CoverHead(title: L("Liked Songs")) {
                PlaylistCover.likedSongs
            } meta: {
                Text(songsAndLength(tracks.count, seconds: tracks.reduce(0) { $0 + $1.duration })).font(.navia(T.textMD))
                HeaderDescription(about: AboutText(title: L("Liked Songs"), art: .cover(.likedSongs), text: L("Every song you've liked, newest first.")), shell: shell)
            }
            HStack(spacing: T.actionRowGap) {
                PlayActions(songs: tracks, shell: shell, smartPage: .liked) {
                    MenuIconButton(symbol: "ellipsis", label: L("More")) {
                        PlaylistMenu.likedSourceItems(shell: shell) + [SongMenu.addToPlaylist(tracks, name: L("Liked Songs"), shell: shell)]
                    }
                }
                Spacer(minLength: 0)
                GlassGroup {
                    SortButton(symbol: "arrow.up.arrow.down", label: L("Sort"), options: SongSort.likedSorts, title: \.label, current: songs.sort, descending: sortDirection(songs.sort.hasDirection, get: { songs.descending }, set: { songs.descending = $0 })) { songs.sort = $0 }
                }
                SearchPill(placeholder: L("Search Songs"), text: Binding(get: { songs.query }, set: { songs.query = $0 }), accent: shell.theme.accent)
            }
        }
    }
}
