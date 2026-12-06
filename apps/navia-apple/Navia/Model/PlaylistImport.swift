import Foundation
import NaviaCoreFFI
import Observation

nonisolated enum ImportServiceKind: String, Sendable {
    case deezer, spotify
    var name: String { self == .deezer ? "Deezer" : "Spotify" }
    init(_ s: ImportService) { self = s == .deezer ? .deezer : .spotify }
    var core: ImportService { self == .deezer ? .deezer : .spotify }
    init(pageKey: String) { self.init(publicPlaylistService(key: pageKey)) }
}

nonisolated enum ImportLinkGuess: Equatable {
    case playlist(ImportServiceKind)
    case profile(ImportServiceKind)

    static func read(_ text: String) -> ImportLinkGuess? {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !t.isEmpty, !t.contains(" ") else { return nil }
        if t.hasPrefix("spotify:user:") || (t.contains("open.spotify.com/") && t.contains("/user/")) { return .profile(.spotify) }
        if t.hasPrefix("spotify:playlist:") || t.contains("open.spotify.com/") || t.contains("spotify.link/") { return .playlist(.spotify) }
        if t.contains("deezer.com/") || t.contains("deezer.page.link/") || t.hasPrefix("deezer:") { return .playlist(.deezer) }
        return nil
    }

    var service: ImportServiceKind {
        switch self { case .playlist(let s), .profile(let s): s }
    }
}

nonisolated struct ImportTrackInfo: Identifiable, Sendable {
    let index: Int
    let title: String
    let artists: [String]
    let album: String
    let duration: Int?
    var id: Int { index }
}

nonisolated enum ImportShortfallKind: Sendable, Equatable {
    case limited(retryAt: Date?)
    case unavailable
}

nonisolated struct SourcePlaylistInfo: Sendable {
    let service: ImportServiceKind
    let title: String
    let creator: String
    let description: String
    let total: Int
    let pictureURL: URL?
    let shortfall: ImportShortfallKind?
    let tracks: [ImportTrackInfo]
}

nonisolated enum MatchLevel: Sendable { case exact, likely, unsure }

nonisolated struct ImportCandidate: Sendable {
    let song: SongRow
    let level: MatchLevel
}

nonisolated struct ImportMatchInfo: Sendable {
    let index: Int
    let found: ImportCandidate?
}

nonisolated enum ImportProblem: Error, Sendable, Equatable {
    case badLink, notFound, canceled
    case unreadable(String)
    case unavailable(String)
}

nonisolated struct ImportCreatedInfo: Sendable {
    let id: String
    let coverProblem: String?
}

@MainActor protocol PlaylistImporting: AnyObject {
    func resolve(_ link: String) async -> Result<ImportLinkGuess, ImportProblem>
    func read(_ link: String) async -> Result<SourcePlaylistInfo, ImportProblem>
    func match(onMatch: @escaping @MainActor (ImportMatchInfo) -> Void, onLookup: @escaping @MainActor (Int, Int) -> Void) async -> Result<Void, ImportProblem>
    func nameTaken(_ name: String) -> Bool
    func create(name: String, description: String, isPublic: Bool, takeUnsure: [Int], sync: Bool) async -> Result<ImportCreatedInfo, ImportProblem>
    func cancel()
}

private nonisolated final class ImportEvents: ImportListener, @unchecked Sendable {
    let match: @Sendable (ImportMatchRow) -> Void
    let lookup: @Sendable (UInt32, UInt32) -> Void
    init(match: @escaping @Sendable (ImportMatchRow) -> Void, lookup: @escaping @Sendable (UInt32, UInt32) -> Void) { self.match = match; self.lookup = lookup }
    func onLookup(done: UInt32, total: UInt32) { lookup(done, total) }
    func onMatch(row: ImportMatchRow) { match(row) }
}

final class CoreImportSession: PlaylistImporting {
    private let core: NaviaCore
    private let run: PlaylistImport

    init(core: NaviaCore) {
        self.core = core
        run = core.playlistImport()
    }

    func resolve(_ link: String) async -> Result<ImportLinkGuess, ImportProblem> {
        do {
            return switch try await core.readImportLink(link: link) {
            case .playlist(let service, _): .success(.playlist(ImportServiceKind(service)))
            case .profile(let service, _): .success(.profile(ImportServiceKind(service)))
            }
        } catch let e as ImportFailure {
            return .failure(Self.problem(e))
        } catch {
            return .failure(.unavailable("\(error)"))
        }
    }

    func read(_ link: String) async -> Result<SourcePlaylistInfo, ImportProblem> {
        do {
            let p = try await run.read(link: link)
            return .success(SourcePlaylistInfo(
                service: ImportServiceKind(p.service), title: p.title, creator: p.creator, description: p.description, total: Int(p.total),
                pictureURL: p.pictureUrl.flatMap(URL.init(string:)),
                shortfall: p.shortfall.map {
                    switch $0 {
                    case .limited(let at): .limited(retryAt: at.map { Date(timeIntervalSince1970: Double($0) / 1000) })
                    case .unavailable: .unavailable
                    }
                },
                tracks: p.tracks.map { ImportTrackInfo(index: Int($0.index), title: $0.title, artists: $0.artists, album: $0.album, duration: $0.durationSeconds.map(Int.init)) }))
        } catch let e as ImportFailure {
            return .failure(Self.problem(e))
        } catch {
            return .failure(.unavailable("\(error)"))
        }
    }

    func match(onMatch: @escaping @MainActor (ImportMatchInfo) -> Void, onLookup: @escaping @MainActor (Int, Int) -> Void) async -> Result<Void, ImportProblem> {
        let events = ImportEvents(match: { row in
            let info = ImportMatchInfo(index: Int(row.index), found: row.found.map(Self.candidate))
            Task { @MainActor in onMatch(info) }
        }, lookup: { done, total in
            Task { @MainActor in onLookup(Int(done), Int(total)) }
        })
        do {
            let result = try await run.matchSongs(listener: events)
            for row in result.rows { onMatch(ImportMatchInfo(index: Int(row.index), found: row.found.map(Self.candidate))) }
            return .success(())
        } catch let e as ImportFailure {
            return .failure(Self.problem(e))
        } catch {
            return .failure(.unavailable("\(error)"))
        }
    }

    func nameTaken(_ name: String) -> Bool { run.nameTaken(name: name) }

    func create(name: String, description: String, isPublic: Bool, takeUnsure: [Int], sync: Bool) async -> Result<ImportCreatedInfo, ImportProblem> {
        let made = await run.create(name: name, description: description, public: isPublic, takeUnsure: takeUnsure.map(UInt32.init), sync: sync, profile: nil)
        if let id = made.id { return .success(ImportCreatedInfo(id: id, coverProblem: made.coverProblem)) }
        return .failure(.unavailable(made.problem ?? L("Couldn’t create the playlist.")))
    }

    func cancel() { run.cancel() }

    private nonisolated static func candidate(_ c: MatchCandidateRow) -> ImportCandidate {
        ImportCandidate(song: SongRow(core: c.song), level: c.confidence == .exact ? .exact : c.confidence == .likely ? .likely : .unsure)
    }

    static func problem(_ e: ImportFailure) -> ImportProblem {
        switch e {
        case .BadLink: .badLink
        case .NotFound: .notFound
        case .Canceled: .canceled
        case .Unreadable(let message): .unreadable(message)
        case .Unavailable(let message): .unavailable(message)
        }
    }
}

@Observable final class PlaylistImportFlow {
    enum Step { case link, sheet }
    private(set) var step = Step.link
    var text = "" { didSet { if text != oldValue { error = nil } } }
    private(set) var error: String?
    private(set) var reading = false
    private(set) var playlist: SourcePlaylistInfo?
    private(set) var matches: [Int: ImportMatchInfo] = [:]
    private(set) var lookups: (done: Int, of: Int)?
    private(set) var matched = false
    private(set) var matchProblem: String?
    var name = ""
    var description = ""
    var isPublic = false
    var sync = false
    var takeUnsure: Set<Int> = []
    private(set) var creating = false
    private(set) var createProblem: String?
    @ObservationIgnored let session: (any PlaylistImporting)?
    @ObservationIgnored private var lastLink = ""

    init(session: (any PlaylistImporting)?) {
        self.session = session
    }

    var guess: ImportLinkGuess? { ImportLinkGuess.read(text) }
    var total: Int { playlist?.tracks.count ?? 0 }
    var checked: Int { matched ? total : matches.count }
    var shortRead: Bool { (playlist?.total ?? 0) > total }

    var found: [(track: ImportTrackInfo, song: SongRow)] { rows(.exact, .likely) }
    var unsure: [(track: ImportTrackInfo, song: SongRow)] { rows(.unsure) }
    var missing: [ImportTrackInfo] { playlist?.tracks.filter { matches[$0.index]?.found == nil } ?? [] }
    var songCount: Int { found.count + unsure.filter { takeUnsure.contains($0.track.index) }.count }
    var soFar: [(track: ImportTrackInfo, song: SongRow?)] {
        (playlist?.tracks ?? []).compactMap { t in matches[t.index].map { (t, $0.found?.song) } }
    }

    private func rows(_ levels: MatchLevel...) -> [(track: ImportTrackInfo, song: SongRow)] {
        (playlist?.tracks ?? []).compactMap { t in
            guard let f = matches[t.index]?.found, levels.contains(f.level) else { return nil }
            return (t, f.song)
        }
    }

    func go() {
        let link = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !reading, !link.isEmpty else { return }
        guard let session else { error = L("Importing a playlist needs the server."); return }
        reading = true
        error = nil
        Task { @MainActor in
            switch await session.resolve(link) {
            case .failure(let problem):
                reading = false
                error = Self.text(problem)
                return
            case .success(.profile):
                reading = false
                error = Self.text(.badLink)
                return
            case .success(.playlist):
                break
            }
            lastLink = link
            let answer = await session.read(link)
            reading = false
            switch answer {
            case .success(let p):
                playlist = p
                name = p.title
                description = p.description
                step = .sheet
                startMatching()
            case .failure(.canceled):
                break
            case .failure(let problem):
                error = Self.text(problem)
            }
        }
    }

    func retry() {
        guard let session, !lastLink.isEmpty, !reading, matched else { return }
        reading = true
        matchProblem = nil
        Task { @MainActor in
            let answer = await session.read(lastLink)
            reading = false
            switch answer {
            case .success(let p):
                playlist = p
                startMatching()
            case .failure(.canceled): break
            case .failure(let problem): matchProblem = Self.text(problem)
            }
        }
    }

    private func startMatching() {
        guard let session else { return }
        matches = [:]
        matched = false
        lookups = nil
        matchProblem = nil
        takeUnsure = []
        Task { @MainActor in
            let done = await session.match(onMatch: { [weak self] in self?.matches[$0.index] = $0 },
                                           onLookup: { [weak self] done, of in self?.lookups = done < of ? (done, of) : nil })
            lookups = nil
            switch done {
            case .success: matched = true
            case .failure(.canceled): break
            case .failure(let problem): matchProblem = Self.text(problem)
            }
        }
    }

    var nameTaken: Bool {
        let n = name.trimmingCharacters(in: .whitespaces)
        return !n.isEmpty && (session?.nameTaken(n) ?? false)
    }

    var canCreate: Bool { matched && !creating && songCount > 0 && !name.trimmingCharacters(in: .whitespaces).isEmpty }

    func create(done: @escaping (ImportCreatedInfo, String, Int) -> Void) {
        guard let session, canCreate else { return }
        let title = name.trimmingCharacters(in: .whitespaces)
        creating = true
        createProblem = nil
        let count = songCount
        Task { @MainActor in
            let made = await session.create(name: title, description: description.trimmingCharacters(in: .whitespaces), isPublic: isPublic,
                                            takeUnsure: takeUnsure.sorted(), sync: sync)
            creating = false
            switch made {
            case .success(let made): done(made, title, count)
            case .failure(let problem): createProblem = Self.text(problem)
            }
        }
    }

    func cancel() { session?.cancel() }

    static func text(_ p: ImportProblem) -> String {
        switch p {
        case .badLink: L("This isn’t a link to a Deezer or Spotify playlist.")
        case .notFound: L("This playlist is private or no longer exists.")
        case .canceled: ""
        case .unreadable(let why): L("Couldn’t read this playlist: {reason}", ["reason": why])
        case .unavailable(let why): why
        }
    }
}
