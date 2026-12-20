import AppKit
import Foundation
import NaviaCoreFFI
import Observation

nonisolated struct SpotifyAccountInfo: Sendable, Equatable {
    let id: String
    let name: String
    let picture: URL?
}

nonisolated struct AccountPlaylistInfo: Identifiable, Sendable {
    enum Kind: Sendable { case liked, own, collaborative, followed }
    let id: String
    let name: String
    let kind: Kind
    let owner: String
    let picture: URL?
    let count: Int?
    var canTwoWay: Bool { kind == .own || kind == .collaborative }
}

nonisolated enum ImportMode: String, CaseIterable, Sendable {
    case once, sync, twoWay
    var symbol: String {
        switch self {
        case .once: "arrow.down.circle"
        case .sync: "arrow.triangle.2.circlepath"
        case .twoWay: "arrow.left.arrow.right"
        }
    }
    var label: String {
        switch self {
        case .once: L("Import once")
        case .sync: L("Keep in sync")
        case .twoWay: L("Two-way")
        }
    }
    var likedLabel: String {
        switch self {
        case .once: L("Merge once")
        case .sync: L("Keep in sync")
        case .twoWay: L("Two-way")
        }
    }
}

nonisolated struct SyncDoneInfo: Sendable {
    struct Side: Sendable { let added: Int; let removed: Int; let moved: Int }
    let toSpotify: Side
    let toNavia: Side

    init(core d: SyncDoneRow) {
        toSpotify = Side(added: Int(d.toSpotify.added), removed: Int(d.toSpotify.removed), moved: Int(d.toSpotify.moved))
        toNavia = Side(added: Int(d.toNavia.added), removed: Int(d.toNavia.removed), moved: Int(d.toNavia.moved))
    }
}

nonisolated struct MissingSongInfo: Identifiable, Sendable {
    let remoteID: String
    let title: String
    let artists: [String]
    let album: String
    let duration: Int
    var id: String { SpotifyAccountModel.missingPrefix + remoteID }

    init(core m: MissingSongRow) {
        remoteID = m.remoteId
        title = m.title
        artists = m.artists
        album = m.album
        duration = m.durationSeconds.map(Int.init) ?? 0
    }

    var row: SongRow {
        SongRow(id: id, title: title, artist: artists.joined(separator: ", "), album: album, albumID: "", duration: duration, genre: "", year: nil,
                plays: 0, isFavorite: false, isDownloaded: false, artworkURL: nil, tintHex: nil)
    }
}

nonisolated struct SpotifyProblem: Error, Sendable { let text: String }

private nonisolated final class SpotifyKeychain: SecretStoreCallback, @unchecked Sendable {
    private func account(_ key: String) -> String { "spotify:" + key }
    func get(key: String) -> String? { NaviaKeychain.read(account(key)).flatMap { String(data: $0, encoding: .utf8) } }
    func set(key: String, value: String) -> Bool { NaviaKeychain.write(account(key), Data(value.utf8)) }
    func delete(key: String) -> Bool { NaviaKeychain.delete(account(key)) }
}

private nonisolated final class BrowserOpener: LinkOpener, @unchecked Sendable {
    func openLink(url: String) {
        guard let link = URL(string: url) else { return }
        Task { @MainActor in NSWorkspace.shared.open(link) }
    }
}

private nonisolated final class LiveEvents: LiveListener, @unchecked Sendable {
    let synced: @Sendable (PlaylistSyncedRow) -> Void
    let liked: @Sendable (LikedMergeRow) -> Void
    init(synced: @escaping @Sendable (PlaylistSyncedRow) -> Void, liked: @escaping @Sendable (LikedMergeRow) -> Void) {
        self.synced = synced
        self.liked = liked
    }
    func onPlaylistSynced(row: PlaylistSyncedRow) { synced(row) }
    func onLikedMerged(row: LikedMergeRow) { liked(row) }
    func onLive(connected: Bool) {}
}

@Observable final class SpotifyAccountModel {
    enum State: Equatable {
        case off(problem: String?)
        case connecting
        case on
    }

    nonisolated static let missingPrefix = "spotify-missing:"
    nonisolated static let likedID = "liked"
    nonisolated static let likedKey = "spotify:liked"

    @ObservationIgnored let connection: SpotifyConnection
    @ObservationIgnored let sources: PlaylistSources
    @ObservationIgnored private let core: NaviaCore
    private(set) var state: State
    private(set) var account: SpotifyAccountInfo?
    private(set) var busyUntil: Date?
    private(set) var pairs: Set<String> = []
    private(set) var syncing: Set<String> = []
    private(set) var problems: [String: String] = [:]
    private(set) var likedMode: ImportMode?
    /// the server has favorites on. without them Liked Songs has nothing to merge into.
    var favoritesOn = true {
        didSet { if favoritesOn != oldValue { readLikedMode() } }
    }
    @ObservationIgnored var onFavorites: () -> Void = {}
    private(set) var editable: Set<String>?
    /// whether the Spotify playlist a two-way playlist syncs with is public, for those this account owns.
    private(set) var publicOnSpotify: [String: Bool] = [:]
    @ObservationIgnored private var visibilityRead: Set<String> = []
    private(set) var rowsRevision = 0
    @ObservationIgnored private var signIn: Task<Void, Never>?
    @ObservationIgnored var foundPlaylists: [String: FoundPlaylistInfo] = [:]

    init(core: NaviaCore, sources: PlaylistSources) {
        connection = core.spotifyConnection(secrets: SpotifyKeychain())
        self.sources = sources
        self.core = core
        state = connection.signedIn() ? .on : .off(problem: nil)
        refreshPairs()
        readLikedMode()
        if state == .on { Task { await loadAccount() } }
    }

    func startLive() {
        connection.startLive(listener: LiveEvents(synced: { [weak self] row in Task { @MainActor in self?.heard(row) } },
                                                  liked: { [weak self] row in Task { @MainActor in self?.heard(row) } }))
    }

    func stopLive() { connection.stopLive() }

    private func heard(_ row: PlaylistSyncedRow) {
        if let problem = row.problem {
            problems[row.playlistId] = note(problem)
        } else {
            problems[row.playlistId] = nil
            if row.done?.changesNothing == false { changed() }
        }
    }

    private func heard(_ row: LikedMergeRow) {
        if let problem = row.problem {
            problems[Self.likedKey] = note(problem)
        } else {
            problems[Self.likedKey] = nil
            if row.starred + row.unstarred > 0 { onFavorites() }
        }
    }

    private func note(_ p: SyncProblemRow) -> String {
        if p.signedOut {
            state = .off(problem: L("Spotify signed you out. Connect again."))
            account = nil
            return L("Spotify signed you out. Connect again.")
        }
        if let at = p.busyUntilMs {
            busyUntil = Date(timeIntervalSince1970: Double(at) / 1000)
            return busyText ?? p.message
        }
        return p.message
    }

    var isOn: Bool { state == .on }
    var offersLiked: Bool { favoritesOn && (isOn || likedMode != nil) }
    var isBusy: Bool { busyUntil.map { $0 > .now } ?? false }

    var busyText: String? {
        guard let busyUntil, busyUntil > .now else { return nil }
        return L("Spotify is limiting requests, try again at {time}.", ["time": busyUntil.formatted(date: .omitted, time: .shortened)])
    }

    // MARK: account

    func connect() {
        guard state != .connecting, !isBusy else { return }
        state = .connecting
        signIn = Task { @MainActor in
            do {
                _ = try await connection.signIn(opener: BrowserOpener())
                state = .on
                NSApp.activate()
                await loadAccount()
            } catch let e as ConnectFailure {
                switch e {
                case .Canceled: state = .off(problem: nil)
                case .Busy(let seconds):
                    busyUntil = .now.addingTimeInterval(Double(seconds))
                    state = .off(problem: nil)
                case .Port(let port): state = .off(problem: L("Couldn’t wait for the sign-in: another app is using port {port}.", ["port": "\(port)"]))
                case .Unavailable(let message): state = .off(problem: message)
                case .Refused, .TimedOut, .SignedOut: state = .off(problem: L("Spotify didn’t finish the sign-in. Try again."))
                }
            } catch {
                state = .off(problem: error.localizedDescription)
            }
            signIn = nil
        }
    }

    func cancelSignIn() {
        connection.cancelSignIn()
        signIn?.cancel()
        state = .off(problem: nil)
    }

    func disconnect() async {
        await connection.signOut()
        state = .off(problem: nil)
        account = nil
        publicOnSpotify = [:]
        visibilityRead = []
        refreshPairs()
        readLikedMode()
    }

    private func loadAccount() async {
        do {
            let me = try await connection.account()
            account = SpotifyAccountInfo(id: me.id, name: me.name, picture: me.picture.flatMap(URL.init(string:)))
        } catch let e as SyncFailure {
            noteFailure(e)
        } catch {}
    }

    func playlists() async -> Result<[AccountPlaylistInfo], SpotifyProblem> {
        do {
            let lib = try await connection.library()
            if account == nil { await loadAccount() }
            let me = account?.id
            var out: [AccountPlaylistInfo] = []
            if favoritesOn, let liked = lib.likedSongs {
                out.append(AccountPlaylistInfo(id: Self.likedID, name: L("Liked Songs"), kind: .liked, owner: account?.name ?? "", picture: nil, count: Int(liked)))
            }
            editable = Set(lib.playlists.filter(\.editable).map(\.id))
            out += lib.playlists.map { p in
                let kind: AccountPlaylistInfo.Kind = !p.editable ? .followed : (me == nil || p.ownerId == me) ? .own : .collaborative
                return AccountPlaylistInfo(id: p.id, name: p.name, kind: kind, owner: p.ownerName, picture: p.picture.flatMap(URL.init(string:)), count: nil)
            }
            return .success(out)
        } catch let e as SyncFailure {
            return .failure(SpotifyProblem(text: noteFailure(e)))
        } catch {
            return .failure(SpotifyProblem(text: error.localizedDescription))
        }
    }

    @discardableResult func noteFailure(_ e: SyncFailure) -> String {
        switch e {
        case .SignedOut:
            state = .off(problem: L("Spotify signed you out. Connect again."))
            account = nil
            return L("Spotify signed you out. Connect again.")
        case .Busy(let at):
            busyUntil = Date(timeIntervalSince1970: Double(at) / 1000)
            return busyText ?? ""
        case .Partial: return L("Spotify sent only part of the playlist. Try again later.")
        case .ReadOnly: return L("Only the owner and collaborators can change this playlist on Spotify.")
        case .NotPaired: return L("This playlist isn’t synced both ways.")
        case .Changed: return L("The playlist changed meanwhile.")
        case .Unavailable(let message): return message
        }
    }

    // MARK: importing

    func importPlaylists(_ picks: [(playlist: AccountPlaylistInfo, mode: ImportMode)], progress: @escaping @MainActor (Int, Int, Int) -> Void,
                         imported: @escaping @MainActor (BatchOutcome) -> Void) async {
        let profile = account.map { SourceProfile(service: .spotify, id: $0.id, name: $0.name, picture: $0.picture) }
        await sources.importBatch(picks.map { BatchPick(service: .spotify, sourceID: $0.playlist.id, sync: $0.mode != .once, twoWay: $0.mode == .twoWay) },
                                  profile: profile, progress: progress, imported: imported)
        refreshPairs()
    }

    // MARK: two-way

    func refreshPairs() {
        pairs = Set(sources.sources.values.filter { $0.service == .spotify && connection.isTwoWay(playlistId: $0.playlistID) }.map(\.playlistID))
    }

    func isTwoWay(_ playlistID: String) -> Bool { pairs.contains(playlistID) }

    func rows(_ playlistID: String, stored: [SongRow]) -> [SongRow] {
        guard isTwoWay(playlistID) else { return stored }
        var pool: [String: [SongRow]] = [:]
        for song in stored { pool[song.id, default: []].append(song) }
        var out: [SongRow] = []
        for row in connection.rows(playlistId: playlistID) {
            switch row {
            case .song(let id):
                if let song = pool[id]?.first { pool[id]?.removeFirst(); out.append(song) }
            case .missing(let song):
                out.append(MissingSongInfo(core: song).row)
            }
        }
        for song in stored where !(pool[song.id]?.isEmpty ?? true) {
            pool[song.id]?.removeFirst()
            out.append(song)
        }
        return out
    }

    func removeMissing(_ playlistID: String, id: String) {
        guard id.hasPrefix(Self.missingPrefix) else { return }
        try? connection.removeMissing(playlistId: playlistID, remoteId: String(id.dropFirst(Self.missingPrefix.count)))
        rowsRevision += 1
        edited(playlistID)
    }

    // MARK: syncing on its own

    func edited(_ playlistID: String) {
        guard isOn, isTwoWay(playlistID) else { return }
        Task { @MainActor in _ = try? await self.connection.syncAfterEdit(playlistId: playlistID) }
    }

    func opened(_ playlistID: String) async {
        guard isOn, let source = sources.source(of: playlistID), source.service == .spotify else { return }
        await loadEditable()
        await readPublicOnSpotify(playlistID, again: false)
    }

    /// reads `publicOnSpotify` for a two-way playlist, unless it was read before and `again` is off.
    func readPublicOnSpotify(_ playlistID: String, again: Bool) async {
        guard isOn, !isBusy, isTwoWay(playlistID), again || !visibilityRead.contains(playlistID) else { return }
        visibilityRead.insert(playlistID)
        do {
            publicOnSpotify[playlistID] = try await connection.publicOnSpotify(playlistId: playlistID)
        } catch let e as SyncFailure {
            noteFailure(e)
        } catch {}
    }

    /// makes the Spotify playlist a two-way playlist syncs with public or private, answers why not.
    func setPublicOnSpotify(_ playlistID: String, _ on: Bool) async -> String? {
        do {
            try await connection.setPublicOnSpotify(playlistId: playlistID, makePublic: on)
            publicOnSpotify[playlistID] = on
            return nil
        } catch let e as SyncFailure {
            return noteFailure(e)
        } catch {
            return error.localizedDescription
        }
    }

    func loadEditable() async {
        guard isOn, editable == nil, !isBusy else { return }
        _ = await playlists()
    }

    func canTwoWay(_ source: PlaylistSourceInfo) -> Bool {
        isOn && source.service == .spotify && source.sourceID != Self.likedID && (editable?.contains(source.sourceID) ?? false)
    }

    func setMode(_ playlistID: String, _ mode: ImportMode) async -> String? {
        switch mode {
        case .once:
            stopTwoWay(playlistID)
            return nil
        case .sync:
            if isTwoWay(playlistID) { try? connection.setTwoWay(playlistId: playlistID, on: false) }
            sources.setSyncing(playlistID, true)
            changed()
            return nil
        case .twoWay:
            sources.setSyncing(playlistID, true)
            return await startTwoWay(playlistID)
        }
    }

    func syncNow(_ playlistID: String) async -> String {
        guard !syncing.contains(playlistID) else { return L("Syncing…") }
        syncing.insert(playlistID)
        defer { syncing.remove(playlistID) }
        return await sources.watch.run(playlistID) {
            do {
                let done = try await connection.syncNow(playlistId: playlistID)
                problems[playlistID] = nil
                changed()
                return (Self.doneText(SyncDoneInfo(core: done), name: sources.source(of: playlistID)?.name ?? "", twoWay: isTwoWay(playlistID)), true)
            } catch let e as SyncFailure {
                return (noteFailure(e), false)
            } catch {
                return (error.localizedDescription, false)
            }
        }
    }

    func startTwoWay(_ playlistID: String) async -> String {
        try? connection.setTwoWay(playlistId: playlistID, on: true)
        refreshPairs()
        return await syncNow(playlistID)
    }

    func stopTwoWay(_ playlistID: String) {
        problems[playlistID] = nil
        sources.setSyncing(playlistID, false)
        changed()
    }

    private func changed() {
        sources.changed()
        refreshPairs()
        rowsRevision += 1
    }

    static func doneText(_ info: SyncDoneInfo, name: String, twoWay: Bool) -> String {
        let up = info.toSpotify.added + info.toSpotify.removed + info.toSpotify.moved
        let down = info.toNavia.added + info.toNavia.removed + info.toNavia.moved
        if up == 0 && down == 0 { return L("Already in sync with Spotify") }
        var parts: [String] = []
        if down > 0 { parts.append(twoWay && up > 0 ? L("{changes} here", ["changes": changeText(info.toNavia)]) : changeText(info.toNavia)) }
        if up > 0 { parts.append(L("{changes} on Spotify", ["changes": changeText(info.toSpotify)])) }
        return syncedText(name, parts)
    }

    /// "Liked Songs synced: 412 added, 197 not in the library."
    static func syncedText(_ name: String, _ parts: [String]) -> String {
        L("{name} synced: {changes}.", ["name": name, "changes": parts.joined(separator: ", ")])
    }

    static func changeText(_ side: SyncDoneInfo.Side) -> String {
        let parts = [side.added > 0 ? Ln("{count} added", "{count} added", side.added) : nil,
                     side.removed > 0 ? Ln("{count} removed", "{count} removed", side.removed) : nil,
                     side.moved > 0 ? Ln("{count} moved", "{count} moved", side.moved) : nil].compactMap { $0 }
        return parts.isEmpty ? L("no changes") : parts.joined(separator: ", ")
    }

    nonisolated static func openSource(_ sourceID: String) {
        guard let link = URL(string: playlistSourceLink(service: .spotify, sourceId: sourceID)) else { return }
        Task { @MainActor in NSWorkspace.shared.open(link) }
    }

    // MARK: Liked Songs and the favorites

    private func readLikedMode() {
        likedMode = switch connection.likedMode() {
        case .off: nil
        case .sync: .sync
        case .twoWay: .twoWay
        }
    }

    func setLikedMode(_ mode: ImportMode?) async -> String {
        guard !syncing.contains(Self.likedKey) else { return L("Syncing…") }
        syncing.insert(Self.likedKey)
        defer { syncing.remove(Self.likedKey) }
        let row: LikedModeRow = switch mode {
        case nil: .off
        case .once?: likedMode == .twoWay ? .twoWay : likedMode == .sync ? .sync : .off
        case .sync?: .sync
        case .twoWay?: .twoWay
        }
        let change: () async -> (text: String, ok: Bool) = {
            do {
                let done = try await self.connection.setLikedMode(mode: row, once: mode == .once)
                self.readLikedMode()
                self.problems[Self.likedKey] = nil
                if done.starred + done.unstarred > 0 { self.onFavorites() }
                if mode == nil { return (L("Liked Songs won’t sync with Spotify anymore"), true) }
                return (Self.likedText(done), true)
            } catch let e as SyncFailure {
                self.readLikedMode()
                return (self.noteFailure(e), false)
            } catch {
                return (error.localizedDescription, false)
            }
        }
        guard mode != nil else {
            sources.watch.forget(Self.likedKey)
            return await change().text
        }
        return await sources.watch.run(Self.likedKey, change)
    }

    func mergeLikedNow() async -> String {
        guard !syncing.contains(Self.likedKey) else { return L("Syncing…") }
        syncing.insert(Self.likedKey)
        defer { syncing.remove(Self.likedKey) }
        return await sources.watch.run(Self.likedKey) {
            do {
                let done = try await connection.mergeLikedNow()
                problems[Self.likedKey] = nil
                if done.starred + done.unstarred > 0 { onFavorites() }
                return (Self.likedText(done), true)
            } catch let e as SyncFailure {
                return (noteFailure(e), false)
            } catch {
                return (error.localizedDescription, false)
            }
        }
    }

    static func likedText(_ d: LikedMergeRow) -> String {
        var parts: [String] = []
        if d.starred > 0 { parts.append(Ln("{count} added", "{count} added", Int(d.starred))) }
        if d.unstarred > 0 { parts.append(Ln("{count} removed", "{count} removed", Int(d.unstarred))) }
        if d.liked > 0 { parts.append(Ln("{count} liked on Spotify", "{count} liked on Spotify", Int(d.liked))) }
        if d.unliked > 0 { parts.append(Ln("{count} unliked on Spotify", "{count} unliked on Spotify", Int(d.unliked))) }
        if d.notInLibrary > 0 { parts.append(Ln("{count} not in the library", "{count} not in the library", Int(d.notInLibrary))) }
        if parts.isEmpty { return L("Liked Songs and your favorites already match") }
        return syncedText(L("Liked Songs"), parts)
    }
}
