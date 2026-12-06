import SwiftUI

struct SpotifyPublicPage: View {
    let shell: ShellModel
    let id: String
    @State private var holder = Once<PublicPlaylistModel>()
    @Environment(\.pageContext.dockUnder) private var dockUnder
    @Environment(\.pageContext.hasBar) private var hasBar
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let model = holder.get { PublicPlaylistModel(id: id, shell: shell) }
        let found = model.opened?.playlist ?? shell.library.spotify?.foundPlaylists[id]
        let header = PublicPlaylistHeader(shell: shell, model: model, found: found)
            .padding(.leading, T.gutter)
            .padding(.trailing, T.gutter + dockUnder)
            .padding(.top, PagePadding.top)
            .padding(.bottom, T.sectionGap)
            .background(alignment: .top) { PageBackdrop(top: .toneTint) }
        PageFrame(shell: shell, nav: .icons, edgeFade: true) {
            ZStack(alignment: .top) {
                if isSnapshot || model.songs.count == 0 {
                    VStack(spacing: 0) {
                        header
                        if !isSnapshot { emptyState(model) }
                    }
                    .frame(maxHeight: .infinity, alignment: .top)
                } else {
                    SongsTable(songs: model.songs, shell: shell, revision: model.songs.revision, editRevision: model.songs.editRevision,
                               nowPlayingID: shell.player.current?.id, pageHeader: AnyView(header),
                               bottomInset: PagePadding.bottom(hasBar: hasBar), sort: model.songs.sort, descending: model.songs.descending,
                               missing: MissingRows(note: L("Not in the library")) { _ in [] })
                }
            }
        }
        .pageTone(id: "public-\(id)", cover: found?.picture.map { PlaylistCoverSource.image($0) } ?? PlaylistCoverSource.none)
        .task(id: id) { await model.open() }
    }

    @ViewBuilder private func emptyState(_ model: PublicPlaylistModel) -> some View {
        if let problem = model.problem {
            EmptyStateView(symbol: "exclamationmark.triangle", title: problem, compact: true)
        } else if let opened = model.opened, opened.settled {
            EmptyStateView(symbol: "music.note.list", title: Ln("The song isn’t in the library", "None of the {count} songs are in the library", opened.total), compact: true)
        } else {
            PageLoadingView(compact: true)
        }
    }
}

@Observable final class PublicPlaylistModel {
    let id: String
    let songs: any SongsViewModel
    private(set) var opened: OpenedPlaylistInfo?
    private(set) var problem: String?
    private(set) var saving = false
    private(set) var savedAs: String?
    @ObservationIgnored private let shell: ShellModel
    @ObservationIgnored private var opening = false
    var service: ImportServiceKind { ImportServiceKind(pageKey: id) }

    init(id: String, shell: ShellModel) {
        self.id = id
        self.shell = shell
        songs = shell.library.songs(forArtistTop: [])
        savedAs = shell.library.spotify?.savedAs(id)
    }

    func open() async {
        guard !opening, opened?.settled != true, let spotify = shell.library.spotify else { return }
        opening = true
        problem = nil
        (songs as? LocalSongsModel)?.startLoading()
        let result = await spotify.openPublic(id) { [weak self] early in
            Task { await self?.show(early) }
        }
        switch result {
        case .success(let done): await show(done)
        case .failure(let why): if opened == nil { problem = why.text }
        }
        (songs as? LocalSongsModel)?.finishLoading()
        opening = false
    }

    private func show(_ next: OpenedPlaylistInfo) async {
        guard opened?.settled != true else { return }
        if shell.linkPage == id {
            shell.linkPage = nil
            shell.library.rememberSearch(next.playlist.name)
        }
        let found = await shell.library.songRows(ids: next.songIDs)
        guard opened?.settled != true else { return }
        let byID = Dictionary(found.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let rows = next.rows.compactMap { row -> SongRow? in
            switch row {
            case .song(let id): byID[id]
            case .missing(let song): MissingSongInfo(core: song).row
            }
        }
        (songs as? LocalSongsModel)?.setRows(rows)
        opened = next
    }

    func save(_ mode: ImportMode) {
        guard !saving, let spotify = shell.library.spotify, !spotify.sources.importing else { return }
        saving = true
        Task { @MainActor in
            guard let opened else { saving = false; return }
            let made = await shell.savePublicPlaylist(opened.sourceID, service: opened.service, name: opened.playlist.name, mode: mode)
            saving = false
            if let made { savedAs = made }
        }
    }
}

private struct PublicPlaylistHeader: View {
    let shell: ShellModel
    let model: PublicPlaylistModel
    let found: FoundPlaylistInfo?

    var body: some View {
        let tracks = model.songs.entireList()
        let name = found?.name ?? ""
        VStack(alignment: .leading, spacing: T.headActionsGap) {
            CoverHead(title: name) {
                PlaylistCover(playlist: found?.row ?? emptyRow, animates: true)
            } meta: {
                if let opened = model.opened {
                    let seconds = tracks.reduce(0) { $0 + $1.duration }
                    Text(Ln("{found} of {count} song available", "{found} of {count} songs available", opened.total, ["found": fmtInt(tracks.count)])
                         + (tracks.isEmpty ? "" : " • \(longDuration(seconds))"))
                        .font(.navia(T.textMD))
                }
                if let found {
                    if spotify {
                        SourceLine(service: ImportServiceKind.spotify.name, owner: found.owner, ownerPicture: found.ownerPicture)
                            .opensSpotifySource(found.id)
                    } else {
                        SourceLine(service: ImportServiceKind.deezer.name, owner: found.owner, ownerPicture: found.ownerPicture)
                    }
                    if !found.description.isEmpty {
                        HeaderDescription(about: AboutText(title: name, subtitle: found.owner.isEmpty ? nil : L("By {name}", ["name": found.owner]),
                                                           art: .cover(PlaylistCover(playlist: found.row)), text: found.description), shell: shell)
                    }
                }
            }
            HStack(spacing: T.actionRowGap) {
                PlayActions(songs: tracks, shell: shell) {
                    saveButton(tracks)
                    MenuIconButton(symbol: "ellipsis", label: L("More")) {
                        [SongMenu.addToPlaylist(tracks, name: name, shell: shell)]
                            + (spotify ? [MenuEntry(title: L("Open in Spotify")) { SpotifyAccountModel.openSource(model.id) }] : [])
                    }
                }
                Spacer(minLength: 0)
            }
        }
    }

    private var spotify: Bool { model.service == .spotify }

    private var emptyRow: PlaylistRow {
        PlaylistRow(id: model.id, name: "", songCount: 0, duration: 0, summary: "", isSmart: false, isPublic: true, rules: nil)
    }

    @ViewBuilder private func saveButton(_ tracks: [SongRow]) -> some View {
        if let saved = model.savedAs, shell.library.playlist(id: saved) != nil {
            TextPillButton(symbol: "music.note.list", title: L("Go to Playlist")) { shell.go(.playlist(saved)) }
        } else if model.saving {
            TextPillButton(symbol: nil, title: L("Save"), disabled: true, glyph: AnyView(Spinner(side: T.importSpinner))) {}
        } else {
            MenuPillButton(symbol: "plus", title: L("Save"), disabled: tracks.isEmpty || shell.library.spotify?.sources.importing == true) {
                [MenuEntry(title: ImportMode.once.label, symbol: ImportMode.once.symbol, subtitle: L("Makes a copy")) { model.save(.once) },
                 MenuEntry(title: ImportMode.sync.label, symbol: ImportMode.sync.symbol, subtitle: spotify ? L("Adds what’s new on Spotify") : nil) { model.save(.sync) }]
            }
        }
    }
}
