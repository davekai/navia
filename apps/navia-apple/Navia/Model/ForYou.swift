import Foundation
import NaviaCoreFFI

/// One of today's For You mixes, made from the server's similar songs once a day. Nothing is saved on the server
/// until Save as Playlist.
nonisolated struct MixInfo: Identifiable, Sendable {
    /// `artist:<id>` or `genre:<name>`, the mix page's address.
    let id: String
    let isGenre: Bool
    let name: String
    let songs: [SongRow]
    /// Main artists in order of first appearance.
    let artists: [String]
    let seed: ArtistRow?
    let covers: [URL]

    var title: String { L("{name} Mix", ["name": name]) }
    var duration: Int { songs.reduce(0) { $0 + $1.duration } }
}

/// For You's rows. Each is empty when the server has no data for it.
nonisolated struct ForYouRows: Sendable {
    var mixes: [MixInfo] = []
    var newToYou: [AlbumRow] = []
    var unplayed: [AlbumRow] = []
    var forgotten: [SongRow] = []
    var onThisDay: [AlbumRow] = []
    var notPlayedRecently: [AlbumRow] = []
    /// False for the placeholder shown while the page loads.
    var loaded = true

    var isEmpty: Bool { mixes.isEmpty && newToYou.isEmpty && unplayed.isEmpty && forgotten.isEmpty && onThisDay.isEmpty && notPlayedRecently.isEmpty }
}

nonisolated enum TopRange: Hashable, Sendable {
    case month, year, allTime

    var label: String {
        switch self {
        case .month: L("This Month")
        case .year: L("This Year")
        case .allTime: L("All Time")
        }
    }

    init(core r: NaviaCoreFFI.TopRangeKind) {
        switch r {
        case .month: self = .month
        case .year: self = .year
        case .allTime: self = .allTime
        }
    }
}

nonisolated struct TopList: Sendable {
    let range: TopRange
    let songs: [SongRow]
    let albums: [AlbumRow]
    let artists: [ArtistRow]
}

nonisolated extension TopList {
    init(core t: NaviaCoreFFI.TopListRow) {
        range = TopRange(core: t.range)
        songs = t.songs.map { SongRow(core: $0) }
        albums = t.albums.map { AlbumRow(core: $0) }
        artists = t.artists.map { ArtistRow(core: $0) }
    }
}

nonisolated extension MixInfo {
    init(core m: NaviaCoreFFI.MixRow) {
        self.init(id: m.id, isGenre: m.isGenre, name: m.name, songs: m.songs.map { SongRow(core: $0) }, artists: m.artists,
                  seed: m.seed.map { ArtistRow(core: $0) }, covers: m.coverAlbumIds.compactMap { CoreArt.url(for: $0) })
    }
}

nonisolated extension ForYouRows {
    init(core r: NaviaCoreFFI.ForYouRow) {
        self.init(mixes: r.mixes.map { MixInfo(core: $0) }, newToYou: r.newToYou.map { AlbumRow(core: $0) }, unplayed: r.unplayed.map { AlbumRow(core: $0) },
                  forgotten: r.forgotten.map { SongRow(core: $0) }, onThisDay: r.onThisDay.map { AlbumRow(core: $0) }, notPlayedRecently: r.notPlayedRecently.map { AlbumRow(core: $0) })
        // an empty page while the mixes are being made isn't final.
        loaded = !(r.building && isEmpty)
    }
}

/// days since 1970 in the local time zone on the core's clock, so day-keyed rows turn over with the core's.
nonisolated func coreLocalDay() -> Int { Int(NaviaCoreFFI.localDay()) }

/// A day of the year, such as "November 11", in the user's language. `day` is days since 1970, local.
nonisolated func dayAndMonth(day: Int) -> String {
    DayAndMonth.text(day)
}

/// one formatter for every day-and-month, made again when the language changes.
nonisolated private enum DayAndMonth {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var made: (language: String, formatter: DateFormatter)?

    static func text(_ day: Int) -> String {
        lock.lock(); defer { lock.unlock() }
        let language = currentLanguage()
        if made?.language != language {
            let f = DateFormatter()
            f.locale = Locale(identifier: language)
            f.timeZone = TimeZone(identifier: "UTC")
            f.setLocalizedDateFormatFromTemplate("MMMMd")
            made = (language, f)
        }
        return made!.formatter.string(from: Date(timeIntervalSince1970: Double(day) * 86_400))
    }
}
