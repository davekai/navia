import Foundation
import NaviaCoreFFI

nonisolated struct FoundPlaylistInfo: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let description: String
    let owner: String
    let picture: URL?
    let ownerPicture: URL?

    init(core f: FoundPlaylistRow) {
        id = f.id
        name = f.name
        description = f.description
        owner = f.ownerName
        picture = f.picture.flatMap(URL.init(string:))
        ownerPicture = f.ownerPicture.flatMap(URL.init(string:))
    }

    var row: PlaylistRow {
        PlaylistRow(id: id, name: name, songCount: 0, duration: 0, summary: description, isSmart: false, isPublic: true, rules: nil,
                    ownerName: owner, isMine: false, coverURL: picture)
    }
}

nonisolated struct OpenedPlaylistInfo: Sendable {
    let service: ImportServiceKind
    /// the service's own id, `playlist.id` being the page's key.
    let sourceID: String
    let playlist: FoundPlaylistInfo
    let total: Int
    let songIDs: [String]
    let settled: Bool
    let rows: [TwoWayRow]

    init(core o: OpenedPlaylistRow) {
        service = ImportServiceKind(o.service)
        sourceID = o.sourceId
        playlist = FoundPlaylistInfo(core: o.playlist)
        total = Int(o.total)
        songIDs = o.songIds
        settled = o.settled
        rows = o.rows
    }
}

nonisolated struct FoundPlaylists: Sendable {
    var playlists: [FoundPlaylistInfo] = []
    var more = false
}

private nonisolated final class OpenedEvents: OpenedListener, @unchecked Sendable {
    let early: @Sendable (OpenedPlaylistRow) -> Void
    init(early: @escaping @Sendable (OpenedPlaylistRow) -> Void) { self.early = early }
    func onEarly(opened: OpenedPlaylistRow) { early(opened) }
}

extension SpotifyAccountModel {
    static let searchPause = Duration.milliseconds(450)

    func keptPlaylists(_ query: String, pages: Int) -> FoundPlaylists? {
        guard isOn else { return nil }
        return connection.keptPlaylistSearch(query: query, pages: UInt32(pages)).map(remember)
    }

    func searchPlaylists(_ query: String, pages: Int) async -> FoundPlaylists {
        guard isOn, !isBusy else { return FoundPlaylists() }
        return remember(await connection.searchPlaylists(query: query, pages: UInt32(pages)))
    }

    private func remember(_ rows: FoundPlaylistsRow) -> FoundPlaylists {
        let found = rows.playlists.map(FoundPlaylistInfo.init(core:))
        for p in found { foundPlaylists[p.id] = p }
        return FoundPlaylists(playlists: found, more: rows.more)
    }

    func openPublic(_ id: String, early: @escaping @MainActor (OpenedPlaylistInfo) -> Void) async -> Result<OpenedPlaylistInfo, SpotifyProblem> {
        let events = OpenedEvents { row in Task { @MainActor in early(OpenedPlaylistInfo(core: row)) } }
        do {
            let opened = OpenedPlaylistInfo(core: try await connection.openPlaylist(key: id, listener: events))
            foundPlaylists[id] = opened.playlist
            return .success(opened)
        } catch let e as ImportFailure {
            return .failure(SpotifyProblem(text: PlaylistImportFlow.text(CoreImportSession.problem(e))))
        } catch {
            return .failure(SpotifyProblem(text: L("Couldn’t read this playlist on {service}. Try again later.", ["service": ImportServiceKind(pageKey: id).name])))
        }
    }

    func savedAs(_ id: String) -> String? { connection.savedAs(key: id) }

    func savePublic(_ sourceID: String, service: ImportServiceKind, mode: ImportMode) async -> BatchOutcome? {
        guard !sources.importing else { return nil }
        return await sources.importBatch([BatchPick(service: service, sourceID: sourceID, sync: mode == .sync, twoWay: false)], profile: nil,
                                         progress: { _, _, _ in }, imported: { _ in }).first
    }
}

enum PublicPlaylistMenu {
    static func entries(_ found: FoundPlaylistInfo, shell: ShellModel) -> [MenuEntry] {
        SongMenu.several([], shell: shell, list: SongList(
            source: PlaySource(name: found.name, link: .publicPlaylist(found.id)),
            downloads: false,
            fetch: { await shell.publicPlaylistSongs(found.id) },
            playable: true,
            shares: false,
            tail: [.divider, save(found, shell: shell)]
                + (spotify(found) ? [MenuEntry(title: L("Open in Spotify")) { SpotifyAccountModel.openSource(found.id) }] : [])))
    }

    private static func spotify(_ found: FoundPlaylistInfo) -> Bool {
        ImportServiceKind(pageKey: found.id) == .spotify
    }

    private static func save(_ found: FoundPlaylistInfo, shell: ShellModel) -> MenuEntry {
        if let saved = shell.library.spotify?.savedAs(found.id), shell.library.playlist(id: saved) != nil {
            return MenuEntry(title: L("Go to Playlist"), symbol: "music.note.list") { shell.go(.playlist(saved)) }
        }
        let busy = shell.library.spotify?.sources.importing != false
        let pick = { (mode: ImportMode) in MenuEntry(title: mode.label, symbol: mode.symbol, subtitle: mode == .once ? L("Makes a copy") : spotify(found) ? L("Adds what’s new on Spotify") : nil) {
            Task { @MainActor in await shell.savePublicPlaylist(found.id, name: found.name, mode: mode) }
        } }
        return MenuEntry(title: L("Save"), enabled: !busy, submenu: [pick(.once), pick(.sync)], symbol: "plus")
    }
}

extension ShellModel {
    func publicPlaylistSongs(_ id: String) async -> [SongRow]? {
        guard let spotify = library.spotify else { return nil }
        switch await spotify.openPublic(id, early: { _ in }) {
        case .success(let opened): return await library.songRows(ids: opened.songIDs)
        case .failure(let why): showToast(why.text); return nil
        }
    }

    /// a playlist page opened from a link pasted into Search, until its name is kept in Recent Searches.
    func openPastedPlaylist(_ key: String) {
        linkPage = key
        if case .search = route { replace(.publicPlaylist(key)) } else { go(.publicPlaylist(key)) }
    }

    @discardableResult
    func savePublicPlaylist(_ sourceID: String, service: ImportServiceKind = .spotify, name: String, mode: ImportMode) async -> String? {
        guard let spotify = library.spotify, !spotify.sources.importing else { return nil }
        let outcome = await spotify.savePublic(sourceID, service: service, mode: mode)
        guard let outcome, let made = outcome.playlistID else {
            showToast(outcome?.problem ?? L("Couldn’t read this playlist on {service}. Try again later.", ["service": service.name]))
            return nil
        }
        showToast(outcome.coverProblem.map { L("Created {name}, but couldn’t set its cover: {reason}", ["name": name, "reason": $0]) }
                  ?? Ln("Created {name} with {count} song", "Created {name} with {count} songs", outcome.found, ["name": name]))
        go(.playlist(made))
        return made
    }
}
