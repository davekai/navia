import Foundation
import NaviaCoreFFI
import Observation

nonisolated struct PlaylistSourceInfo: Identifiable, Sendable {
    let playlistID: String
    let service: ImportServiceKind
    let sourceID: String
    let name: String
    let owner: String
    let ownerPicture: URL?
    let profileID: String?
    let sync: Bool
    var id: String { playlistID }

    init(core r: PlaylistSourceRow) {
        playlistID = r.playlistId
        service = ImportServiceKind(r.service)
        sourceID = r.sourceId
        name = r.name
        owner = r.ownerName
        ownerPicture = r.ownerPicture.flatMap(URL.init(string:))
        profileID = r.profileId
        sync = r.sync
    }
}

nonisolated struct SourceUpdateInfo: Sendable {
    let playlistID: String
    let added: Int
    let notInLibrary: Int
    let problem: String?

    init(core r: SourceUpdateRow) {
        playlistID = r.playlistId
        added = Int(r.added)
        notInLibrary = Int(r.notInLibrary)
        problem = r.problem
    }

    init(playlistID: String, added: Int, notInLibrary: Int, problem: String?) {
        self.playlistID = playlistID
        self.added = added
        self.notInLibrary = notInLibrary
        self.problem = problem
    }

    var text: String {
        if let problem { return problem }
        if added == 0 && notInLibrary == 0 { return L("No new songs") }
        let songs = Ln("{count} new song added", "{count} new songs added", added)
        return notInLibrary > 0 ? "\(songs), \(Ln("{count} not in the library", "{count} not in the library", notInLibrary))" : songs
    }

    static func sum(_ all: [SourceUpdateInfo]) -> SourceUpdateInfo {
        SourceUpdateInfo(playlistID: "", added: all.reduce(0) { $0 + $1.added }, notInLibrary: all.reduce(0) { $0 + $1.notInLibrary },
                         problem: all.compactMap(\.problem).first)
    }
}

private nonisolated final class SourceEvents: SourceListener, @unchecked Sendable {
    let progress: @Sendable (UInt32, UInt32, UInt32) -> Void
    let imported: @Sendable (BatchResultRow) -> Void
    init(progress: @escaping @Sendable (UInt32, UInt32, UInt32) -> Void = { _, _, _ in }, imported: @escaping @Sendable (BatchResultRow) -> Void = { _ in }) {
        self.progress = progress
        self.imported = imported
    }
    func onProgress(index: UInt32, matched: UInt32, total: UInt32) { progress(index, matched, total) }
    func onImported(row: BatchResultRow) { imported(row) }
    func onUpdated(row: SourceUpdateRow) {}
}

/// the syncs the listener started that run now, how far each has come, and the ones whose last try failed.
@Observable final class SyncWatch {
    struct Count: Equatable {
        let done: Int
        /// 0 until the source has been read.
        let of: Int
    }

    @ObservationIgnored private let core: NaviaCore
    private(set) var running: [String: Count] = [:]
    private(set) var failed: Set<String> = []
    /// seconds between reads of the core's count.
    private static let poll = 0.25

    init(core: NaviaCore) { self.core = core }

    /// runs `work` for `key` (a playlist id, or `SpotifyAccountModel.likedKey`), which says what to tell and whether it worked.
    func run(_ key: String, _ work: () async -> (text: String, ok: Bool)) async -> String {
        failed.remove(key)
        running[key] = Count(done: 0, of: 0)
        let reading = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(Self.poll))
                guard let self, self.running[key] != nil, let now = self.core.sourceSyncProgress(key: key) else { continue }
                self.running[key] = Count(done: Int(now.done), of: Int(now.of))
            }
        }
        let done = await work()
        reading.cancel()
        running[key] = nil
        if !done.ok { failed.insert(key) }
        return done.text
    }

    func forget(_ key: String) { failed.remove(key) }
}

@Observable final class PlaylistSources {
    @ObservationIgnored private let core: NaviaCore
    let watch: SyncWatch
    private(set) var sources: [String: PlaylistSourceInfo] = [:]
    private(set) var updating: Set<String> = []
    private(set) var importing = false
    @ObservationIgnored var onChange: () -> Void = {}

    init(core: NaviaCore) {
        self.core = core
        watch = SyncWatch(core: core)
        reload()
    }

    private func reload() {
        sources = Dictionary(core.importedPlaylists().map { (r: PlaylistSourceRow) in (r.playlistId, PlaylistSourceInfo(core: r)) }, uniquingKeysWith: { a, _ in a })
    }

    func source(of playlistID: String) -> PlaylistSourceInfo? { sources[playlistID] }

    var synced: [PlaylistSourceInfo] { sources.values.filter(\.sync).sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending } }

    func isSynced(_ playlistID: String) -> Bool { sources[playlistID]?.sync ?? false }

    func fillOwnerPicture(_ playlistID: String) async {
        guard let source = sources[playlistID], source.ownerPicture == nil, !source.owner.isEmpty, source.service == .spotify else { return }
        guard await core.fillOwnerPicture(playlistId: playlistID) != nil else { return }
        reload()
    }

    func update(_ playlistID: String) async -> String {
        updating.insert(playlistID)
        defer { updating.remove(playlistID) }
        let text = await watch.run(playlistID) {
            let done: SourceUpdateInfo
            do { done = SourceUpdateInfo(core: try await core.updateFromSource(playlistId: playlistID)) } catch {
                done = SourceUpdateInfo(playlistID: playlistID, added: 0, notInLibrary: 0, problem: error.localizedDescription)
            }
            return (done.text, done.problem == nil)
        }
        changed()
        return text
    }

    func updateAll() async -> [SourceUpdateInfo] {
        let ids = Set(synced.map(\.playlistID))
        updating.formUnion(ids)
        ids.forEach(watch.forget)
        defer { updating.subtract(ids) }
        let done: [SourceUpdateInfo]
        do { done = try await core.updateAllFromSources(listener: SourceEvents()).map(SourceUpdateInfo.init(core:)) } catch {
            done = [SourceUpdateInfo(playlistID: "", added: 0, notInLibrary: 0, problem: error.localizedDescription)]
        }
        changed()
        return done
    }

    func setSyncing(_ playlistID: String, _ on: Bool) {
        try? core.setSyncing(playlistId: playlistID, on: on)
        if !on { watch.forget(playlistID) }
        reload()
    }

    func refreshLinked() async {
        await core.refreshLinkedPlaylists()
        changed()
    }

    func changed() {
        reload()
        onChange()
    }

    // MARK: batch import

    @discardableResult
    func importBatch(_ items: [BatchPick], profile: SourceProfile?, progress: @escaping @MainActor (Int, Int, Int) -> Void, imported: @escaping @MainActor (BatchOutcome) -> Void) async -> [BatchOutcome] {
        importing = true
        defer { importing = false }
        let events = SourceEvents(progress: { index, matched, total in Task { @MainActor in progress(Int(index), Int(matched), Int(total)) } },
                                  imported: { row in Task { @MainActor in imported(BatchOutcome(core: row)) } })
        let rows = try? await core.importPlaylists(items: items.map { BatchItem(service: $0.service.core, sourceId: $0.sourceID, sync: $0.sync, twoWay: $0.twoWay) },
                                                   profile: profile.map { ProfileRefRow(id: $0.id, picture: $0.picture?.absoluteString) }, listener: events)
        changed()
        return (rows ?? []).map(BatchOutcome.init(core:))
    }

    func rename(_ playlistID: String, to name: String) async -> String? {
        do { return try await core.updatePlaylistDetails(id: playlistID, name: name, comment: nil, public: nil) } catch { return "\(error)" }
    }

    func imported(from sourceID: String, service: ImportServiceKind) -> PlaylistSourceInfo? {
        core.importedFrom(service: service.core, sourceId: sourceID).map(PlaylistSourceInfo.init(core:))
    }
}

nonisolated struct SourceProfile: Identifiable, Sendable {
    let service: ImportServiceKind
    let id: String
    let name: String
    let picture: URL?
}

nonisolated struct BatchPick: Sendable {
    let service: ImportServiceKind
    let sourceID: String
    var sync = false
    var twoWay = false
}

nonisolated struct BatchOutcome: Sendable {
    let index: Int
    let playlistID: String?
    let total: Int
    let found: Int
    let problem: String?
    let coverProblem: String?

    init(core r: BatchResultRow) {
        index = Int(r.index)
        playlistID = r.playlistId
        total = Int(r.total)
        found = Int(r.found)
        problem = r.problem
        coverProblem = r.coverProblem
    }
}
