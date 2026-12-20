import NaviaCoreFFI
import SwiftUI

/// What's saved on this device: total size, kept playlists and albums, then songs downloaded on their own.
struct DownloadsPage: View {
    let shell: ShellModel
    @State private var entries: [DownloadEntry]?
    @State private var singles: Set<String> = []
    @State private var selection = RowSelection()
    @Environment(\.pageContext) private var ctx

    var body: some View {
        PageFrame(shell: shell, nav: .none, title: L("Downloads")) {
            PageScroll { content }
        }
        .task(id: "\(shell.library.collectionRevision)-\(shell.library.synced?.revision ?? 0)") {
            entries = await shell.library.downloadEntries()
            singles = shell.library.synced?.singleIDs() ?? Set(entries?.map(\.song.id) ?? [])
            selection.clear()
        }
    }

    @ViewBuilder private var content: some View {
        if let entries {
            if entries.isEmpty && kept.isEmpty {
                EmptyStateView(title: L("No downloads yet"), hint: L("Choose Download in the menu of a song, album or playlist to play it offline."))
            } else {
                list(entries)
            }
        }
    }

    private func list(_ entries: [DownloadEntry]) -> some View {
        let total = entries.reduce(Int64(0)) { $0 + $1.bytes }
        let columns = ListColumns(ctx, buttons: 1)
        let compact = columns.compact
        return VStack(alignment: .leading, spacing: T.px(16)) {
            HStack(spacing: T.px(16)) {
                (Text(countLabel(entries.count)).foregroundStyle(T.t1.color).fontWeight(T.emphasisWeight)
                    + Text(" · " + L("{size} on this device", ["size": formatSize(total)])).foregroundStyle(T.t2.color))
                    .font(.navia(T.textMD))
                Spacer(minLength: 0)
                ActionButton(title: L("Clear All"), symbol: "trash") { confirmClear(entries, total: total) }
            }
            let own = entries.filter { singles.contains($0.song.id) }
            if !kept.isEmpty {
                VStack(alignment: .leading, spacing: T.px(6)) {
                    Text(L("Playlists and Albums")).font(.navia(T.textSection, T.sectionWeight)).foregroundStyle(T.t1.color)
                    Text(L("Kept in step with the server: songs added download by themselves, and songs taken out are removed unless another download holds them."))
                        .font(.navia(T.textSM)).foregroundStyle(T.t2.color).fixedSize(horizontal: false, vertical: true).padding(.bottom, T.px(4))
                    VStack(spacing: 0) {
                        ForEach(kept) { row in
                            CollectionRow(shell: shell, row: row, compact: compact, nameWidth: columns.name, stateWidth: columns.side)
                        }
                    }
                }
                .padding(.top, T.px(14))
            }
            if !own.isEmpty {
                VStack(alignment: .leading, spacing: T.px(6)) {
                    if !kept.isEmpty { Text(L("Songs")).font(.navia(T.textSection, T.sectionWeight)).foregroundStyle(T.t1.color).padding(.top, T.px(14)) }
                    LazyVStack(spacing: 0) {
                        ForEach(Array(own.enumerated()), id: \.element.song.id) { index, entry in
                            songRow(entry, index: index, rows: own, columns: columns)
                        }
                    }
                    .rowClicks(selection, RowActions(play: { play(own, at: $0) }, menu: { songMenu(own, at: $0) }, onDelete: { removeSongs(chosenOr($0, own)) })) { point, size in
                        RowPlace.row(at: point, in: size, height: T.listRowH, count: own.count)
                    }
                }
            }
        }
        .padding(.horizontal, T.gutter)
        .frame(maxWidth: T.px(980))
        .frame(maxWidth: .infinity)
    }

    /// a song downloaded on its own, selectable like Cached Songs: click, Shift and Cmd-click, the arrows, Return, Delete
    /// and a menu acting on the selection.
    private func songRow(_ entry: DownloadEntry, index: Int, rows: [DownloadEntry], columns: ListColumns) -> some View {
        let playing = entry.song.id == shell.player.current?.id
        return SelectableRow(index: index, selection: selection, height: T.listRowH, radius: T.rRow, hoverFill: T.row.color,
                             selectedFill: shell.theme.rowSelected.color, leadWidth: T.thumb,
                             onPlay: { play(rows, at: $0) }, leadPad: T.listRowPadX, trailPad: T.listRowPadX) {
            ListSongArt(song: entry.song).allowsHitTesting(false)
        } text: {
            ListSongCells(song: entry.song, bytes: entry.bytes, compact: columns.compact, nameWidth: columns.name, albumWidth: columns.side,
                          playing: playing ? shell.theme.accentSoft.color : nil)
        } trailing: {
            ListRowButton(symbol: "xmark", help: L("Remove Download"), label: L("Remove download of {title}", ["title": entry.song.title])) { removeSongs([entry]) }
        }
    }

    private func chosenOr(_ index: Int, _ rows: [DownloadEntry]) -> [DownloadEntry] {
        let picked = selection.selected.contains(index) ? selection.selected.sorted() : [index]
        return picked.filter { $0 < rows.count }.map { rows[$0] }
    }

    private func songMenu(_ rows: [DownloadEntry], at index: Int) -> [MenuEntry] {
        let chosen = chosenOr(index, rows)
        var entries: [MenuEntry] = []
        if chosen.count == 1 { entries.append(MenuEntry(title: L("Play"), symbol: "play.fill") { play(rows, at: index) }) }
        let title = chosen.count == 1 ? L("Remove Download") : Ln("Remove {count} Download", "Remove {count} Downloads", chosen.count)
        entries.append(MenuEntry(title: title, symbol: "xmark") { removeSongs(chosen) })
        return entries
    }

    private func play(_ rows: [DownloadEntry], at index: Int) {
        guard rows.indices.contains(index) else { return }
        shell.player.play(rows.map(\.song), at: index, shuffle: false)
    }

    private func removeSongs(_ chosen: [DownloadEntry]) {
        guard !chosen.isEmpty else { return }
        selection.clear()
        shell.library.setDownloaded(songs: chosen.map(\.song), false)
    }

    /// kept Liked Songs stays on disk while the server has favorites off, unlisted until they're back.
    private var kept: [SyncedDownloads.Row] {
        (shell.library.synced?.rows ?? []).filter { shell.library.favoritesOn || $0.kind != .liked }
    }

    private func confirmClear(_ entries: [DownloadEntry], total: Int64) {
        // a hidden Liked Songs and its songs stay while the server has favorites off.
        let keepLiked = !shell.library.favoritesOn
        let liked = keepLiked ? shell.library.synced?.likedIDs() ?? [] : []
        let entries = entries.filter { !liked.contains($0.song.id) }
        let total = entries.reduce(Int64(0)) { $0 + $1.bytes }
        let songs = entries.map(\.song)
        let kept = self.kept.count
        var message = L("{songs} and {size} will be removed from this device. Nothing changes on the server.", ["songs": countLabel(entries.count), "size": formatSize(total)])
        if kept > 0 { message += " " + Ln("{count} playlist or album stops downloading.", "{count} playlists and albums stop downloading.", kept) }
        shell.confirm(ConfirmRequest(title: L("Clear all downloads?"), message: message, confirmTitle: L("Clear All")) { [library = shell.library] in
            // Kept playlists and albums stop too, so nothing downloads again.
            if let synced = library.synced { synced.clearAll(keepLiked: keepLiked) } else { library.setDownloaded(songs: songs, false) }
        })
    }

    private func countLabel(_ n: Int) -> String { Ln("{count} song", "{count} songs", n) }
}

private struct CollectionRow: View {
    let shell: ShellModel
    let row: SyncedDownloads.Row
    let compact: Bool
    let nameWidth: CGFloat
    let stateWidth: CGFloat
    @State private var hovering = false

    var body: some View {
        let playlist = row.kind == .playlist ? shell.library.playlist(id: row.collectionID) : nil
        let album = row.kind == .album ? shell.library.album(id: row.collectionID) : nil
        let liked = row.kind == .liked
        let name = liked ? L("Liked Songs") : playlist?.name ?? album?.name ?? ""
        let kind = liked ? nil : playlist.map { $0.isSmart ? L("Smart Playlist") : L("Playlist") } ?? L("Album")
        let count = liked ? Int(row.status.total) : playlist?.songCount ?? album?.songCount ?? 0
        let sub = LinkPiece.joined([LinkPiece.plain(kind ?? ""), album.map { LinkPiece.artist($0) } ?? [], LinkPiece.plain(Ln("{count} song", "{count} songs", count))], separator: " • ")
        let route: Route = switch row.kind {
        case .playlist: .playlist(row.collectionID)
        case .album: .album(row.collectionID)
        case .liked: .liked
        }
        HStack(spacing: T.px(14)) {
            Group {
                if liked { PlaylistCover.likedSongs } else if let playlist { PlaylistCover(playlist: playlist, small: true) } else { ArtworkView(url: album?.artworkURL) }
            }
            .frame(width: T.px(42), height: T.px(42))
            .clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
            let label = VStack(alignment: .leading, spacing: T.px(1)) {
                Text(name).font(.navia(T.textMD, T.rowTitleWeight)).foregroundStyle(T.t1.color).lineLimit(1).fullTextHelp(name)
                LinkedText(pieces: sub, shell: shell).font(.navia(T.textSM)).foregroundStyle(T.t2.color)
            }
            .frame(maxWidth: compact ? .infinity : nameWidth, alignment: .leading)
            .contentShape(Rectangle())
            Button { shell.go(route) } label: { label }
                .buttonStyle(.plain)
                .linkedLabel(LinkPiece.spoken(name, sub)) { label }
            if !compact {
                HStack(spacing: T.downloadMarkGap) {
                    if row.status.phase != .done {
                        DownloadGlyph(kind: SyncedDownloads.glyph(row.status), progress: row.status.progress, size: T.downloadMark, theme: shell.theme, ink: T.t2)
                    }
                    Text(SyncedDownloads.statusText(row.status)).lineLimit(1)
                }
                .font(.navia(T.textSM)).foregroundStyle(T.t2.color)
                .frame(width: stateWidth, alignment: .leading)
            }
            Text(formatSize(Int64(row.status.bytes))).font(.navia(T.textSM).monospacedDigit()).foregroundStyle(T.t2.color)
                .frame(width: T.px(72), alignment: .trailing)
            ListRowButton(symbol: "xmark", help: L("Remove Download"), label: L("Remove download of {title}", ["title": name])) { shell.toggleCollectionDownload(row.kind, id: row.collectionID, name: name) }
        }
        .padding(.horizontal, T.listRowPadX)
        .frame(height: T.listRowH)
        .background(RoundedRectangle(cornerRadius: T.rRow, style: .continuous).fill(hovering ? T.row.color : .clear))
        .onHover { hovering = $0 }
    }
}

/// A list page row's column widths: art, then name and album sharing the rest 2 to 1.3, then size and buttons.
/// `compact` drops the album under 620 wide.
struct ListColumns {
    let compact: Bool
    let name: CGFloat
    let side: CGFloat

    init(_ ctx: PageContext, buttons: Int) {
        compact = ctx[atMost: 620]
        let rowWidth = min(T.listPageW - 2 * T.gutter, (ctx.layoutWidth > 0 ? ctx.layoutWidth : ctx.pageWidth) - 2 * T.gutter) - 2 * T.listRowPadX
        let shared = max(0, rowWidth - T.thumb - T.px(72) - CGFloat(buttons) * T.px(38) - CGFloat(3 + buttons) * T.px(14))
        name = shared * 2 / 3.3
        side = shared * 1.3 / 3.3
    }
}

/// a list page row's text cells: title over artist, the album when there's room, and the size. clicks go to the row.
struct ListSongCells: View {
    let song: SongRow
    let bytes: Int64
    let compact: Bool
    let nameWidth: CGFloat
    let albumWidth: CGFloat
    /// the title's color while it's the song playing.
    var playing: Color? = nil

    var body: some View {
        name.allowsHitTesting(false)
        if !compact {
            Text(song.album).font(.navia(T.textSM)).foregroundStyle(T.t2.color).lineLimit(1).fullTextHelp(song.album)
                .frame(width: albumWidth, alignment: .leading)
                .allowsHitTesting(false)
        }
        Text(formatSize(bytes)).font(.navia(T.textSM).monospacedDigit()).foregroundStyle(T.t2.color)
            .frame(width: T.px(72), alignment: .trailing)
            .allowsHitTesting(false)
    }

    private var name: some View {
        VStack(alignment: .leading, spacing: T.px(1)) {
            Text(song.title).font(.navia(T.textMD, T.rowTitleWeight)).foregroundStyle(playing ?? T.t1.color).lineLimit(1).fullTextHelp(song.title)
            Text(song.artist).font(.navia(T.textSM)).foregroundStyle(T.t2.color).lineLimit(1).fullTextHelp(song.artist)
        }
        .frame(maxWidth: compact ? .infinity : nameWidth, alignment: .leading)
    }
}

/// A list page row's artwork (`T.thumb`, `T.rSM`).
struct ListSongArt: View {
    let song: SongRow

    var body: some View {
        ArtworkView(url: song.artworkURL, size: .square(T.thumb))
            .clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
    }
}

/// A list page row's button at its end. The icon brightens and a pill fills on hover.
struct ListRowButton: View {
    let symbol: String
    let help: String
    let label: String
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: T.downloadsRowGlyph, weight: T.softGlyphWeight))
                .foregroundStyle((hovering ? T.t1 : T.t2).color)
                .frame(width: T.px(38), height: T.px(34))
                .background(HoverFillBackground(on: hovering))
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(help)
        .accessibilityLabel(label)
    }
}

/// a size in bytes: "34 MB" in lists, or `fine` as file browsers show a file, "34.2 MB". nothing is "0 KB".
func formatSize(_ bytes: Int64, fine: Bool = false) -> String {
    let value = Double(bytes)
    if value >= 1e9 { return L("{size} GB", ["size": fmtDec(value / 1e9, fine ? 2 : 1)]) }
    if value >= 1e6 { return L("{size} MB", ["size": fine ? fmtDec(value / 1e6, 1) : fmtInt(Int((value / 1e6).rounded()))]) }
    return L("{size} KB", ["size": fmtInt(bytes <= 0 ? 0 : max(1, Int((value / 1e3).rounded())))])
}
