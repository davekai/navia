import AppKit
import NaviaCoreFFI
import SwiftUI

nonisolated struct RoundupOffer: Equatable, Sendable {
    let year: Int
    let banner: Bool
}

nonisolated struct RoundupOfferSlot: Sendable {
    let offer: RoundupOffer?
}

nonisolated struct RoundupYearsSlot: Sendable {
    let years: [Int]
}

nonisolated struct RoundupSlot: Sendable {
    let roundup: Roundup?
}

nonisolated enum RoundupCard: String, CaseIterable, Sendable {
    case intro, minutes, topArtist, topArtists, topSong, topSongs, topAlbum, topAlbums, months, biggestDay, genres, newArtists, bookends, streak, laps, summary, landed

    init(core: RoundupCardKind) {
        switch core {
        case .intro: self = .intro
        case .minutes: self = .minutes
        case .topArtist: self = .topArtist
        case .topArtists: self = .topArtists
        case .topSong: self = .topSong
        case .topSongs: self = .topSongs
        case .topAlbum: self = .topAlbum
        case .topAlbums: self = .topAlbums
        case .months: self = .months
        case .biggestDay: self = .biggestDay
        case .genres: self = .genres
        case .newArtists: self = .newArtists
        case .bookends: self = .bookends
        case .streak: self = .streak
        case .laps: self = .laps
        case .summary: self = .summary
        }
    }

    @MainActor func hue(accent: RGBA) -> Double {
        switch self {
        case .intro: OKLCH.from(accent).h * 180 / .pi
        case .landed: T.roundupLandedHue
        default: T.roundupHues[Self.allCases.firstIndex(of: self) ?? 0]
        }
    }

    func title(year: Int) -> String {
        switch self {
        case .intro: L("Your {year}", ["year": String(year)])
        case .minutes: L("Minutes Listened")
        case .topArtist: L("Top Artist")
        case .topArtists: L("Top Artists")
        case .topSong: L("Song of the Year")
        case .topSongs: L("Top Songs")
        case .topAlbum: L("Top Album")
        case .topAlbums: L("Top Albums")
        case .months: L("Month by Month")
        case .biggestDay: L("Biggest Day")
        case .genres: L("Top Genre")
        case .newArtists: L("New Artists")
        case .bookends: L("First and Latest")
        case .streak: L("Longest Streak")
        case .laps: L("Laps Around Earth")
        case .summary: L("Your Summary")
        case .landed: L("See you next orbit")
        }
    }
}

nonisolated struct Roundup: Sendable {
    nonisolated struct Ranked<Item: Sendable>: Sendable {
        let item: Item
        let plays: Int
        var minutes = 0
    }
    nonisolated struct Month: Sendable {
        let month: Int
        let artist: ArtistRow
    }
    nonisolated struct Day: Sendable {
        let day: Int
        let plays: Int
        let minutes: Int
        let song: SongRow
        let songPlays: Int
    }
    nonisolated struct Play: Sendable {
        let song: SongRow
        let at: Date
    }
    nonisolated struct Genre: Sendable {
        let name: String
        let share: Double
    }
    nonisolated struct Streak: Sendable {
        let days: Int
        let from: Int
        let to: Int
        let plays: Int
    }

    let year: Int
    let complete: Bool
    let plays: Int
    let minutes: Int
    let songs: Int
    let artists: Int
    let cards: [RoundupCard]
    let topSongs: [Ranked<SongRow>]
    let topArtists: [Ranked<ArtistRow>]
    let topAlbums: [Ranked<AlbumRow>]
    let months: [Month]
    let biggestDay: Day?
    let first: Play?
    let last: Play?
    let genres: [Genre]
    let newArtists: Int
    let topNewArtists: [Ranked<ArtistRow>]
    let streak: Streak
    let activeDays: Int
    let laps: Int
    let topArtistSong: SongRow?
    let topAlbumSong: SongRow?
    let topGenreSong: SongRow?
    let topNewArtistSong: SongRow?

    init(core r: RoundupRow) {
        year = Int(r.year)
        complete = r.complete
        plays = Int(r.plays)
        minutes = Int(r.minutes)
        songs = Int(r.songs)
        artists = Int(r.artists)
        cards = r.cards.map(RoundupCard.init(core:))
        topSongs = r.topSongs.map { Ranked(item: SongRow(core: $0.song), plays: Int($0.plays)) }
        topArtists = r.topArtists.map { Ranked(item: ArtistRow(core: $0.artist), plays: Int($0.plays), minutes: Int($0.minutes)) }
        topAlbums = r.topAlbums.map { Ranked(item: AlbumRow(core: $0.album), plays: Int($0.plays)) }
        months = r.months.map { Month(month: Int($0.month), artist: ArtistRow(core: $0.artist)) }
        biggestDay = r.biggestDay.map { Day(day: Int($0.day), plays: Int($0.plays), minutes: Int($0.minutes), song: SongRow(core: $0.song), songPlays: Int($0.songPlays)) }
        first = r.first.map { Play(song: SongRow(core: $0.song), at: Date(timeIntervalSince1970: TimeInterval($0.at))) }
        last = r.last.map { Play(song: SongRow(core: $0.song), at: Date(timeIntervalSince1970: TimeInterval($0.at))) }
        genres = r.genres.map { Genre(name: $0.name, share: $0.share) }
        newArtists = Int(r.newArtists)
        topNewArtists = r.topNewArtists.map { Ranked(item: ArtistRow(core: $0.artist), plays: Int($0.plays), minutes: Int($0.minutes)) }
        streak = Streak(days: Int(r.streak.days), from: Int(r.streak.from), to: Int(r.streak.to), plays: Int(r.streak.plays))
        activeDays = Int(r.activeDays)
        laps = Int(r.laps)
        topArtistSong = r.topArtistSong.map { SongRow(core: $0) }
        topAlbumSong = r.topAlbumSong.map { SongRow(core: $0) }
        topGenreSong = r.topGenreSong.map { SongRow(core: $0) }
        topNewArtistSong = r.topNewArtistSong.map { SongRow(core: $0) }
    }

    func songs(for cards: [RoundupCard]) -> [RoundupCard: SongRow] {
        var out: [RoundupCard: SongRow] = [:]
        for card in cards {
            let own: SongRow? = switch card {
            case .topSong, .topSongs: topSongs.first?.item
            case .topArtist, .topArtists: topArtistSong
            case .topAlbum, .topAlbums: topAlbumSong
            case .biggestDay: biggestDay?.song
            case .genres: topGenreSong
            case .newArtists: topNewArtistSong
            case .bookends: first?.song
            default: nil
            }
            if let own { out[card] = own }
        }
        let used = Set(out.values.map(\.id))
        let pool = topSongs.map(\.item) + [last?.song, topArtistSong, topAlbumSong, topGenreSong].compactMap { $0 }
        var seen = Set<String>()
        let fresh = pool.filter { !used.contains($0.id) && seen.insert($0.id).inserted }
        let fill = fresh.isEmpty ? topSongs.map(\.item) : fresh
        guard !fill.isEmpty else { return out }
        var next = 0
        for card in cards where out[card] == nil {
            out[card] = fill[next % fill.count]
            next += 1
        }
        return out
    }

    var title: String { L("Your {year} Roundup", ["year": String(year)]) }

    func title(for name: String?) -> String {
        guard let name, !name.isEmpty else { return title }
        let vars = ["name": name, "year": String(year)]
        // English and German take no possessive s after a name ending in an s sound.
        let last = name.lowercased().last.map(String.init) ?? ""
        switch currentLanguage() {
        case "de" where "sßxz".contains(last): return L("{name}’ Roundup {year}||after s", vars)
        case "en" where last == "s": return L("{name}’ {year} Roundup||after s", vars)
        default: return L("{name}’s {year} Roundup", vars)
        }
    }

    var artURLs: [URL] {
        var urls: [URL?] = topSongs.map(\.item.artworkURL) + topArtists.map(\.item.photoURL) + topAlbums.map(\.item.artworkURL)
        urls += months.map(\.artist.photoURL) + topNewArtists.map(\.item.photoURL)
        urls += [biggestDay?.song.artworkURL, first?.song.artworkURL, last?.song.artworkURL]
        var seen = Set<URL>()
        return urls.compactMap { $0 }.filter { seen.insert($0).inserted }
    }
}

@Observable final class RoundupStory {
    let roundup: Roundup
    let art: [URL: NSImage]
    let listener: String?
    let field: RoundupFieldPipeline?
    let sound: RoundupSound?
    let cards: [RoundupCard]
    @ObservationIgnored private let songs: [RoundupCard: SongRow]
    @ObservationIgnored var onEnd: (() -> Void)?
    var style = RoundupStyle.color
    var source = RoundupSource.artist
    var look = RoundupLook.fade
    var posterHead = RoundupPosterHead.roundup
    var lists = RoundupLists.artistsSongs
    var accent = Theme.defaultAccent
    private(set) var index = 0
    private(set) var from = 0
    private(set) var leftAt: Double = 0
    private(set) var changeStart: Date?
    private(set) var shownAt = Date()
    private(set) var settled = false
    private(set) var zoomBase: Float = 0
    private(set) var paused = false
    private(set) var muted = false
    @ObservationIgnored let opened = CACurrentMediaTime()
    @ObservationIgnored private var advanceStart = Date()
    @ObservationIgnored private var pausedAt: Date?
    @ObservationIgnored private var pausedWhileHidden = false
    @ObservationIgnored private var inks: [String: RoundupInks] = [:]

    init(roundup: Roundup, art: [URL: NSImage], listener: String?, field: RoundupFieldPipeline?, sound: RoundupSound?) {
        self.roundup = roundup
        self.art = art
        self.listener = listener
        self.field = field
        self.sound = sound
        cards = roundup.cards + [.landed]
        songs = roundup.songs(for: cards)
        var seen = Set<String>()
        sound?.prepare(cards.compactMap { songs[$0] }.filter { seen.insert($0.id).inserted })
        start()
    }

    var title: String { roundup.title(for: listener) }
    var card: RoundupCard { cards[index] }
    var exportCards: [RoundupCard] { cards.filter { $0 != .landed } }
    var isLast: Bool { index == cards.count - 1 }
    var reduced: Bool { Motion.shared.reduced || LowPower.shared.on }
    private var changeLength: Double { reduced ? T.roundupTransitionReduced : T.roundupTransition }

    func next() { if isLast { onEnd?() } else { go(index + 1) } }
    func back() { go(index - 1) }
    func restart() {
        setPaused(false)
        go(0)
    }

    private func go(_ i: Int) {
        guard cards.indices.contains(i), i != index else { return }
        if changeStart != nil { finishChange() }
        let now = Date()
        leftAt = min(elapsed(now), T.roundupBuildEnd)
        from = index
        index = i
        changeStart = now
        let started = now
        DispatchQueue.main.asyncAfter(deadline: .now() + changeLength) { [weak self] in
            if let self, self.changeStart == started { self.finishChange() }
        }
        shownAt = now.addingTimeInterval(changeLength * (reduced ? 1 : T.roundupBuildAfter))
        start()
    }

    private func start() {
        settled = false
        advanceStart = shownAt
        if paused { pausedAt = shownAt }
        let at = shownAt
        DispatchQueue.main.asyncAfter(deadline: .now() + max(0, at.timeIntervalSinceNow) + T.roundupBuildEnd) { [weak self] in
            if let self, self.shownAt == at, self.changeStart == nil { self.settled = true }
        }
        sound?.play(songs[card])
    }

    private func finishChange() {
        if !reduced { zoomBase += 1 }
        changeStart = nil
        if shownAt.addingTimeInterval(T.roundupBuildEnd) <= Date() { settled = true }
    }

    func setPaused(_ on: Bool) {
        pausedWhileHidden = false
        guard on != paused else { return }
        if on {
            pausedAt = Date()
        } else if let at = pausedAt {
            advanceStart += max(0, Date().timeIntervalSince(max(at, advanceStart)))
            pausedAt = nil
        }
        paused = on
        sound?.setPaused(on)
    }

    func setHidden(_ hidden: Bool) {
        if hidden {
            guard !paused else { return }
            setPaused(true)
            pausedWhileHidden = true
        } else if pausedWhileHidden {
            setPaused(false)
        }
    }

    func setMuted(_ on: Bool) {
        muted = on
        sound?.muted = on
    }

    func progress(_ now: Date) -> Double {
        min(1, max(0, (pausedAt ?? now).timeIntervalSince(advanceStart) / T.roundupEvery))
    }

    func change(_ now: Date) -> Double? {
        guard let s = changeStart else { return nil }
        return min(1, max(0, now.timeIntervalSince(s) / changeLength))
    }

    func elapsed(_ now: Date) -> Double { now.timeIntervalSince(shownAt) }

    func clock() -> Float { Float(CACurrentMediaTime() - opened) }

    // MARK: colors

    func lead(_ card: RoundupCard) -> (url: URL?, at: Double)? {
        let r = roundup
        switch card {
        case .topArtists: return (r.topArtists.first?.item.photoURL, RoundupBuild.rankLanded(r.topArtists.count))
        case .topSongs: return (r.topSongs.first?.item.artworkURL, RoundupBuild.rankLanded(r.topSongs.count))
        case .topAlbums: return (r.topAlbums.first?.item.artworkURL, RoundupBuild.rankLanded(r.topAlbums.count))
        case .topArtist: return (r.topArtists.first?.item.photoURL, RoundupBuild.pictureLanded)
        case .topSong: return (r.topSongs.first?.item.artworkURL, RoundupBuild.pictureLanded)
        case .topAlbum: return (r.topAlbums.first?.item.artworkURL, RoundupBuild.pictureLanded)
        default: return nil
        }
    }

    private func shift(_ card: RoundupCard, _ s: Double) -> (ring: (field: [RGBA], hue: Double), m: Double)? {
        guard let picture = lead(card), let ring = PictureColors.ring(picture.url, art) else { return nil }
        let x: Double = s - picture.at
        let m: Double = reduced ? RoundupEase.clamp(x / T.roundupRevealReduced) : RoundupEase.smooth(x / T.roundupColorShift)
        guard m > 0 else { return nil }
        return (ring: ring, m: m)
    }

    func colors(_ card: RoundupCard, _ s: Double) -> [RGBA] {
        let own = roundupRing(card.hue(accent: accent))
        guard let to = shift(card, s) else { return own }
        return zip(own, to.ring.field).map { $0.mixed(with: $1, amount: 1 - to.m) }
    }

    func inks(_ card: RoundupCard, _ s: Double) -> RoundupInks {
        let hue = card.hue(accent: accent)
        let own = cachedInks("\(hue)") { RoundupInks(hue: hue, field: roundupRing(hue)) }
        guard let to = shift(card, s) else { return own }
        let picture = cachedInks("picture \(to.ring.hue) \(to.ring.field.map(\.r))") { RoundupInks(hue: to.ring.hue, field: to.ring.field) }
        return own.toward(picture, to.m)
    }

    private func cachedInks(_ key: String, _ make: () -> RoundupInks) -> RoundupInks {
        if let done = inks[key] { return done }
        let made = make()
        inks[key] = made
        return made
    }

    static func loadArt(_ urls: [URL]) async -> [URL: NSImage] {
        let pixels = Int(T.roundupArt * 2)
        return await withTaskGroup(of: (URL, NSImage?).self) { group in
            func ask(_ url: URL) { group.addTask { (url, await ArtworkLoader.shared.load(url, pixels: pixels, remember: false)) } }
            var waiting = urls.makeIterator()
            for _ in 0..<artAtOnce { if let url = waiting.next() { ask(url) } }
            var out: [URL: NSImage] = [:]
            for await (url, image) in group {
                if let image { out[url] = image }
                if let url = waiting.next() { ask(url) }
            }
            return out
        }
    }

    private static let artAtOnce = 6
}

enum RoundupStyle: CaseIterable { case color, light, dark }
enum RoundupSource: CaseIterable { case artist, album }
enum RoundupLook: CaseIterable { case fade, square, tilted, disc, mosaic, poster }
enum RoundupPosterHead: CaseIterable { case roundup, picture }
enum RoundupLists: CaseIterable { case artistsSongs, artistsAlbums, songsAlbums }
