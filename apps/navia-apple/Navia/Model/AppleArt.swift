import AppKit
import NaviaCoreFFI
import Observation
import VideoToolbox

/// Apple's banners, logos and motion art from the core, kept per ask so a page shows them at once when it opens again.
@MainActor @Observable final class AppleArt {
    static let shared = AppleArt()

    struct Ask: Hashable {
        let kind: AppleArtKind
        let id: String
        let width: Int
        let height: Int
        let logo: Int
        let motion: Bool
        /// the album's 3:4 motion cover where there is one, else the square one.
        let tall: Bool

        var still: Ask { Ask(kind: kind, id: id, width: width, height: height, logo: logo, motion: false, tall: tall) }
    }

    private struct Answer {
        let row: AppleArtRow?
        let at: Date
    }

    private var answers: [Ask: Answer] = [:]
    /// when each answer was last shown, read in view bodies, so not observed.
    @ObservationIgnored private var used: [Ask: Date] = [:]
    @ObservationIgnored private var asking: Set<Ask> = []
    /// artists' logos for pages without a banner, by artist and size.
    private var logos: [String: AppleArtImage] = [:]
    @ObservationIgnored weak var core: NaviaCore?
    /// the artist banner's box in pixels as last shown, the size prefetches keep on disk.
    @ObservationIgnored var bannerBox = CGSize(width: 2560, height: 1280)

    nonisolated static let hevcInHardware = VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC)
    /// a miss is asked again after this many seconds.
    private static let reask: TimeInterval = 60
    private static let kept = 64

    private init() {}

    /// the account's core, whose slow pass over the library's artists starts now and waits while the system saves
    /// power or runs hot.
    func attach(_ core: NaviaCore?) {
        self.core = core
        core?.startAppleArtPass()
        if following {
            core?.setAppleArtQuiet(quiet: LowPower.shared.on || Heat.shared.hot)
        } else {
            following = true
            followQuiet()
        }
    }

    @ObservationIgnored private var following = false

    private func followQuiet() {
        withObservationTracking {
            core?.setAppleArtQuiet(quiet: LowPower.shared.on || Heat.shared.hot)
        } onChange: {
            Task { @MainActor in AppleArt.shared.followQuiet() }
        }
    }

    /// false under Reduce Motion, Low Power and heavy thermal pressure.
    static var motionAllowed: Bool { !Motion.shared.reduced && !LowPower.shared.on && !Heat.shared.hot }

    /// sizes in points, asked for in pixels rounded up to `appleArtSizeStep`. `motion` defaults to whether it may play.
    static func ask(_ kind: AppleArtKind, id: String, size: CGSize, logo: CGFloat = 0, tall: Bool = false, motion: Bool? = nil, scale: CGFloat) -> Ask {
        func step(_ points: CGFloat) -> Int { Int((points * scale / T.appleArtSizeStep).rounded(.up) * T.appleArtSizeStep) }
        return Ask(kind: kind, id: id, width: step(size.width), height: step(size.height), logo: logo > 0 ? step(logo) : 0, motion: motion ?? motionAllowed, tall: tall)
    }

    /// what the core holds in memory for an artist or album: whether art shows, its tone, the logo's size and the last
    /// files. nil when nothing is known yet.
    func known(_ kind: AppleArtKind, id: String, tall: Bool = false) -> AppleArtKnown? {
        core?.appleArtKnown(kind: kind, id: id, motion: Self.motionAllowed, tall: tall)
    }

    /// the core has answered `ask`, with art or without.
    func answered(_ ask: Ask) -> Bool { answers[ask] != nil }

    /// the answer for `ask`, else nil while it's on its way.
    func shown(_ ask: Ask) -> AppleArtRow? {
        guard let answer = answers[ask] else { return nil }
        used[ask] = Date()
        return answer.row
    }

    func load(_ ask: Ask, core: NaviaCore) async {
        // an empty answer isn't kept once the core knows art shows, as after a lookup that found it.
        if let answer = answers[ask], answer.row != nil
            || (Date().timeIntervalSince(answer.at) < Self.reask && known(ask.kind, id: ask.id, tall: ask.tall)?.shows != true) { return }
        guard !asking.contains(ask) else { return }
        asking.insert(ask)
        defer { asking.remove(ask) }
        var wanted = AppleArtAsk(kind: ask.kind, id: ask.id, widthPx: UInt32(ask.width), heightPx: UInt32(ask.height),
                                 logoPx: UInt32(ask.logo), motion: ask.motion, hevcInHardware: Self.hevcInHardware, tall: ask.tall)
        // an album's video starts over its cover, so its first frame, for opening it again later, comes after it.
        wanted.videoAlone = ask.kind == .album && ask.motion
        let row = await core.appleArt(ask: wanted)
        keep(row, for: ask)
        guard wanted.videoAlone, let row, row.frame == nil else { return }
        wanted.videoAlone = false
        if let whole = await core.appleArt(ask: wanted) { keep(whole, for: ask) }
    }

    private func keep(_ row: AppleArtRow?, for ask: Ask) {
        if answers.count >= Self.kept, let oldest = answers.keys.min(by: { (used[$0] ?? .distantPast) < (used[$1] ?? .distantPast) }) {
            answers.removeValue(forKey: oldest)
            used.removeValue(forKey: oldest)
        }
        answers[ask] = Answer(row: row, at: Date())
        used[ask] = Date()
    }

    /// the size at its source of the logo that takes the name's place, nil without one and where a banner shows it.
    func logoSize(artist id: String, embedded: Bool) -> CGSize? {
        guard let known = known(.artist, id: id), known.logoWidth > 0, embedded || !known.shows else { return nil }
        return CGSize(width: CGFloat(known.logoWidth), height: CGFloat(known.logoHeight))
    }

    /// nil until its file is here.
    func logo(artist id: String, side: UInt32) -> AppleArtImage? { logos["\(id)@\(side)"] }

    func loadLogo(artist id: String, side: UInt32) async {
        guard logo(artist: id, side: side) == nil, let image = await core?.appleLogo(id: id, sidePx: side) else { return }
        if logos.count >= Self.kept { logos.removeAll() }
        logos["\(id)@\(side)"] = image
    }

    /// keeps an artist's banner on disk at the size it shows, behind lookups someone is waiting for.
    func prefetch(artist id: String) {
        guard let core else { return }
        let logo = Int((max(T.appleLogoMaxW, T.appleLogoMaxH) * (NSScreen.main?.backingScaleFactor ?? 2)).rounded(.up))
        core.appleArtPrefetch(ask: AppleArtAsk(kind: .artist, id: id, widthPx: UInt32(bannerBox.width), heightPx: UInt32(bannerBox.height),
                                               logoPx: UInt32(logo), motion: false, hevcInHardware: Self.hevcInHardware, tall: false))
    }

    /// keeps an artist's record ready, without images, behind lookups someone is waiting for.
    func prefetchRecord(artist id: String) {
        core?.appleArtRecordPrefetch(kind: .artist, id: id)
    }

    struct AlbumVideo {
        var shows = false
        var tall = false
        /// where the square one sits in the tall one, when they show the same picture.
        var fit: AppleTallFit?
    }

    /// whether an album has a video and a 3:4 one, as far as is known without asking. one that couldn't be read doesn't
    /// count.
    func video(album id: String) -> AlbumVideo {
        // read before anything is known, so a view drawn during the lookup is drawn again after it.
        let asked = answers.filter { $0.key.kind == .album && $0.key.id == id && $0.key.motion }
        guard let known = known(.album, id: id), known.shows else { return AlbumVideo() }
        return AlbumVideo(shows: asked.isEmpty || asked.contains { $0.value.row != nil }, tall: known.tall, fit: known.fit)
    }

    /// looks up the playing song's album and the next one's, so a player knows at once whether they have a video.
    func ready(playing: String?, next: String?) {
        core?.appleArtReadyAlbums(playing: playing, next: next)
    }

    func forgetAll() {
        answers.removeAll()
        used.removeAll()
        logos.removeAll()
        BannerImages.shared.clear()
    }
}

/// the few banner pictures and logos decoded lately, apart from the cover cache so they never push covers out.
@MainActor final class BannerImages {
    static let shared = BannerImages()
    struct Logo {
        let image: NSImage
        /// its own color reads over the banner and the page, else it shows white.
        let own: Bool
    }
    struct Picture {
        let image: NSImage
        /// where the art sits inside black bars, as shares of the picture, nil when it fills the picture.
        let band: CGRect?
    }

    private var pictures: [String: (Picture, Date)] = [:]
    private var logos: [String: (Logo, Date)] = [:]
    private static let kept = 8

    func picture(_ path: String) -> Picture? {
        guard let hit = pictures[path] else { return nil }
        pictures[path] = (hit.0, Date())
        return hit.0
    }

    func logo(_ key: String) -> Logo? {
        guard let hit = logos[key] else { return nil }
        logos[key] = (hit.0, Date())
        return hit.0
    }

    /// `key` is the file's path, then `@` and what it was decoded for. the same file decoded for another size goes.
    func keep(picture: Picture, _ key: String) {
        let path = String(key.prefix { $0 != "@" })
        pictures = pictures.filter { !$0.key.hasPrefix(path + "@") }
        if pictures.count >= Self.kept, let oldest = pictures.min(by: { $0.value.1 < $1.value.1 })?.key { pictures.removeValue(forKey: oldest) }
        pictures[key] = (picture, Date())
    }

    func keep(logo: Logo, _ key: String) {
        if logos.count >= Self.kept, let oldest = logos.min(by: { $0.value.1 < $1.value.1 })?.key { logos.removeValue(forKey: oldest) }
        logos[key] = (logo, Date())
    }

    func clear() {
        pictures.removeAll()
        logos.removeAll()
    }
}

extension AppleArtRow {
    var toneHex: String? { toneRgb.flatMap(hexOf) }

    /// what shows under the video until its first frame, or the still.
    var picture: AppleArtImage? { still ?? frame }
}

extension AppleArtKnown {
    var toneHex: String? { toneRgb.flatMap(hexOf) }
}

extension ApplePortrait {
    var toneHex: String? { toneRgb.flatMap(hexOf) }
}

private func hexOf(_ rgb: Data) -> String? {
    guard rgb.count == 3 else { return nil }
    return rgb.map { String(format: "%02x", $0) }.joined()
}

extension AppleArtImage {
    var url: URL { URL(fileURLWithPath: path) }
}
