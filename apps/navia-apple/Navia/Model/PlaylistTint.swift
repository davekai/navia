import AppKit
import CoreGraphics
import NaviaCoreFFI
import SwiftUI

/// when this changes, the page tint is read again.
nonisolated enum PlaylistCoverSource: Hashable, Sendable {
    case image(URL)
    /// an artist's photo, by the color of its field (`photoField`) instead of the cover tint.
    case photo(URL)
    case grid([URL])
    case cover(URL, grid: [URL])
    case bundled(BundledCover)
    case none

    /// a photo's color already suits a page, a cover's tint gives only its hue.
    var toneColor: PageToneColor { if case .photo = self { .own } else { .hue } }

    init(_ playlist: PlaylistRow) {
        self.init(cover: playlist.coverURL, collage: playlist.collage)
    }

    /// A server cover, else the album grid.
    init(cover: URL? = nil, collage: [URL]) {
        if let cover {
            self = .cover(cover, grid: collage)
        } else if collage.count == 1 {
            self = .image(collage[0])
        } else if !collage.isEmpty {
            self = .grid(collage)
        } else {
            self = .none
        }
    }
}

@MainActor final class PlaylistTints {
    static let shared = PlaylistTints()
    private var known: [PlaylistCoverSource: String] = [:]
    private var palettes: [URL: [RGBA]] = [:]
    private var peaks: [URL: RGBA] = [:]
    private var vivids: [URL: RGBA] = [:]
    private var fields: [URL: CGImage] = [:]
    private var fieldMeans: [URL: RGBA] = [:]
    private init() {}

    func reset() {
        known.removeAll()
        palettes.removeAll()
        peaks.removeAll()
        vivids.removeAll()
        fields.removeAll()
        fieldMeans.removeAll()
    }

    func cached(_ source: PlaylistCoverSource) -> String? { known[source] }

    /// The tint for what the cover shows, or nil if there's no art or it couldn't be read yet.
    @discardableResult
    func read(_ source: PlaylistCoverSource) async -> String? {
        if let hit = known[source] { return hit }
        var hex: String?
        switch source {
        case .none: return nil
        case .bundled(let cover):
            guard let image = NSImage(named: cover.asset) else { return nil }
            hex = Self.tint { context, side in Self.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side), context) }
        case .cover(let url, let grid):
            if url.scheme == CoreArt.scheme {
                _ = await CoreArt.shared.file(for: url, pixels: CoreArt.tintPixels)
                if CoreArt.shared.isPlaceholder(url, pixels: CoreArt.tintPixels) {
                    return await read(PlaylistCoverSource(collage: grid))
                }
            }
            return await read(.image(url)).map { hex in
                known[source] = hex
                return hex
            }
        case .photo(let url):
            guard url.scheme == CoreArt.scheme else { return await read(.image(url)) }
            guard let core = CoreArt.shared.core else { return nil }
            let key = CoreArt.key(of: url)
            let found = await Task.detached(priority: .userInitiated) { (try? await core.photoField(key: key)).map { ($0.colorHex, Self.picture(of: $0), $0.meanHex) } }.value
            fields[url] = found?.1
            fieldMeans[url] = found.flatMap { RGBA(hex: $0.2) }
            hex = found?.0
        case .image(let url):
            if url.scheme == CoreArt.scheme {
                _ = await CoreArt.shared.file(for: url, pixels: CoreArt.tintPixels)
                hex = CoreArt.shared.tint(for: url)
            } else if let image = await ArtworkLoader.shared.load(url, pixels: 128, remember: false) {
                hex = Self.tint { context, side in Self.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side), context) }
            }
        case .grid(let urls):
            var images: [NSImage] = []
            for url in urls {
                guard let image = await ArtworkLoader.shared.load(url, pixels: 128, remember: false) else { return nil }
                images.append(image)
            }
            let cells = PlaylistCover.gridCells(images)
            hex = Self.tint { context, side in
                let cell = side / 2
                for (index, image) in cells.enumerated() {
                    // Core Graphics counts from the bottom, so the first row of the grid is drawn at the top.
                    Self.draw(image, in: CGRect(x: CGFloat(index % 2) * cell, y: index < 2 ? cell : 0, width: cell, height: cell), context)
                }
            }
        }
        if let hex { known[source] = hex }
        return hex
    }

    /// an artist's photo as the soft field of its colors that fills the page, once `.photo` has been read.
    func photoField(_ photo: URL) -> CGImage? { fields[photo] }

    /// that field's mean color, for large lettering over it.
    func fieldMean(_ photo: URL) -> RGBA? { fieldMeans[photo] }

    nonisolated private static func picture(of field: PhotoFieldRow) -> CGImage? {
        guard let provider = CGDataProvider(data: field.rgba16 as CFData) else { return nil }
        let side = Int(field.side)
        return CGImage(width: side, height: side, bitsPerComponent: 16, bitsPerPixel: 64, bytesPerRow: side * 8, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder16Little.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
    }

    func cachedPalette(_ cover: URL) -> [RGBA]? { palettes[cover] }

    func readPalette(_ cover: URL) async -> [RGBA]? {
        if let hit = palettes[cover] { return hit }
        guard let image = await ArtworkLoader.shared.load(cover, pixels: 128, remember: false),
              let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        let side = Self.side
        let found = await Task.detached(priority: .utility) { coverPixels(cg, side: side).map { coverPaletteColors(premultipliedRgba: Data($0), side: UInt32(side)) } }.value
        guard let found else { return nil }
        let colors = found.map { rgb in
            let (_, c, h) = OKLCH.from(RGBA(rgb[0], rgb[1], rgb[2]))
            return Tint.glow(c: c, h: h)
        }
        palettes[cover] = colors
        return colors
    }

    func cachedVivid(_ picture: URL) -> RGBA? { vivids[picture] }

    func readVivid(_ picture: URL) async -> RGBA? {
        if let hit = vivids[picture] { return hit }
        guard let image = await ArtworkLoader.shared.load(picture, pixels: 128, remember: false) else { return nil }
        if picture.scheme == CoreArt.scheme && CoreArt.shared.isPlaceholder(picture, pixels: 128) { return nil }
        guard let color = PictureColors.vivid(picture, image) else { return nil }
        vivids[picture] = color
        return color
    }

    func cachedGlowPeak(_ photo: URL) -> RGBA? { peaks[photo] }

    func readGlowPeak(_ photo: URL) async -> RGBA?? {
        if let hit = peaks[photo] { return hit }
        guard let image = await ArtworkLoader.shared.load(photo, pixels: 128, remember: false) else { return nil }
        if photo.scheme == CoreArt.scheme && CoreArt.shared.isPlaceholder(photo, pixels: 128) { return .some(nil) }
        guard let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        let side = Self.side
        let patches = await Task.detached(priority: .utility) { coverPixels(cg, side: side).map { glowPatches(rgba: $0, side: side) } }.value
        guard let peak = patches?.map({ RGBA($0[0], $0[1], $0[2]) }).max(by: { $0.luminance < $1.luminance }) else { return nil }
        peaks[photo] = peak
        return peak
    }

    private static func draw(_ image: NSImage, in rect: CGRect, _ context: CGContext) {
        guard let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return }
        // Cover art is drawn filling its square, as `ArtworkView` does.
        let scale = max(rect.width / CGFloat(cg.width), rect.height / CGFloat(cg.height))
        let (w, h) = (CGFloat(cg.width) * scale, CGFloat(cg.height) * scale)
        context.saveGState()
        context.clip(to: rect)
        context.draw(cg, in: CGRect(x: rect.midX - w / 2, y: rect.midY - h / 2, width: w, height: h))
        context.restoreGState()
    }

    private static let side = 32

    /// Draws at the size the core's `dominant_tint` samples, then applies its rule.
    private static func tint(_ paint: (CGContext, CGFloat) -> Void) -> String? {
        guard let context = coverContext(side: side), let raw = context.data else { return nil }
        paint(context, CGFloat(side))
        let bytes = Array(UnsafeBufferPointer(start: raw.assumingMemoryBound(to: UInt8.self), count: side * side * 4))
        return coverTintHex(premultipliedRgba: Data(bytes), side: UInt32(side))
    }
}

nonisolated private func coverContext(side: Int) -> CGContext? {
    let context = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
                            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    context?.interpolationQuality = .medium
    return context
}

nonisolated func coverPixels(_ image: CGImage, side: Int) -> [UInt8]? {
    guard let context = coverContext(side: side), let raw = context.data else { return nil }
    context.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
    return Array(UnsafeBufferPointer(start: raw.assumingMemoryBound(to: UInt8.self), count: side * side * 4))
}

nonisolated func glowPatches(rgba: [UInt8], side: Int) -> [[Double]] {
    let cells = T.pageGlowCells, cell = side / cells
    var out: [[Double]] = []
    for cy in 0..<cells {
        for cx in 0..<cells {
            var sum = [0.0, 0.0, 0.0]
            for y in cy * cell..<(cy + 1) * cell {
                for x in cx * cell..<(cx + 1) * cell {
                    let i = (y * side + x) * 4
                    for k in 0..<3 { sum[k] += Double(rgba[i + k]) }
                }
            }
            out.append(sum.map { $0 / Double(cell * cell * 255) })
        }
    }
    return out
}

struct CoverTintRead<Content: View>: View {
    let id: String
    let source: PlaylistCoverSource
    @ViewBuilder let content: (String?) -> Content
    @State private var held: (id: String, hex: String?)?

    var body: some View {
        let hex = source == .none ? nil : PlaylistTints.shared.cached(source) ?? (held?.id == id ? held?.hex : nil)
        content(hex)
            .task(id: source) {
                let id = id
                if source == .none {
                    hold(id, nil)
                    return
                }
                if let found = await ArtRetry.until({ await PlaylistTints.shared.read(source) }) { hold(id, found) }
            }
    }

    private func hold(_ id: String, _ hex: String?) {
        if held?.id != id || held?.hex != hex { held = (id, hex) }
    }
}

struct PlaylistPageTint: View {
    let id: String
    let source: PlaylistCoverSource

    var body: some View {
        CoverTintRead(id: id, source: source) { hex in
            ZStack(alignment: .top) {
                if let hex { PageTint(hex: hex).id(hex).transition(.opacity) }
            }
            .animation(T.easeOut(T.tintFade), value: hex)
        }
    }
}

extension View {
    func pageTone(hex: String?, reach: PageToneReach = .fade, color: PageToneColor = .hue) -> some View {
        modifier(PageToneApply(hex: hex, reach: reach, color: color))
    }

    /// `over` takes the place of the cover's tint, such as a banner's tone, and `overColor` says how the page takes it.
    func pageTone(id: String, cover: PlaylistCoverSource, over: String? = nil, overColor: PageToneColor = .hue, reach: PageToneReach = .fade) -> some View {
        CoverTintRead(id: id, source: cover) { hex in self.pageTone(hex: over ?? hex, reach: reach, color: over != nil ? overColor : cover.toneColor) }
    }
}

/// how far down the page its tone goes: `fade` gives way to the plain page, `whole` keeps it to the page's end.
enum PageToneReach { case fade, whole }

private struct PageToneApply: ViewModifier {
    let hex: String?
    let reach: PageToneReach
    let color: PageToneColor

    func body(content: Content) -> some View {
        let tone = hex.map { PageTone.of(hex: $0, color: color) }
        content
            .environment(\.pageTone, tone)
            .environment(\.pageToneReach, reach)
            .transformPreference(PageBarKey.self) { bars in for i in bars.indices { bars[i].tone = tone } }
    }
}

struct PageBackdrop: View {
    enum Top: Equatable {
        case tint(String)
        case toneTint
        case photo(URL)
        case banner(ArtistBanner)
    }

    let top: Top
    @Environment(\.pageTone) private var tone
    @Environment(\.pageContext.windowHeight) private var windowHeight

    var body: some View {
        ZStack(alignment: .top) {
            if let tone { PageToneFill(tone: tone).id(tone.hex).transition(.opacity) }
            switch top {
            case .tint(let hex): if let tone, tone.hex == hex { PageTint(color: tone.header) } else { PageTint(hex: hex) }
            case .toneTint: if let tone { PageTint(color: tone.header).id(tone.hex).transition(.opacity) }
            case .photo(let url): PhotoField(photo: url)
            case .banner(let banner): AppleBannerArt(banner: banner)
            }
            ScrollEdgeCapture(page: true).frame(height: ScrollEdge.height)
        }
        .animation(T.easeOut(T.tintFade), value: tone?.hex)
        .allowsHitTesting(false)
        .ignoresSafeArea(.container, edges: .leading)
    }

    static func reach(windowHeight: CGFloat) -> CGFloat { max(T.pageToneReach, windowHeight * T.pageToneReachWindow) }
}

/// an artist's photo as a soft field of its colors over the whole page, held still while the page scrolls.
private struct PhotoField: View {
    let photo: URL
    @Environment(\.pageTone) private var tone
    @Environment(\.pageContext.windowHeight) private var windowHeight

    var body: some View {
        ZStack {
            // read with the tone, so it's here once the page has one.
            if tone != nil, let field = PlaylistTints.shared.photoField(photo) {
                Image(decorative: field, scale: 1).resizable().interpolation(.high).transition(.opacity)
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: windowHeight)
        .visualEffect { content, proxy in content.offset(y: max(0, -proxy.frame(in: .scrollView).minY)) }
        .frame(maxHeight: .infinity, alignment: .top)
    }
}

private struct PageToneFill: View {
    let tone: PageTone
    @Environment(\.pageContext.windowHeight) private var windowHeight
    @Environment(\.pageToneReach) private var reach

    var body: some View {
        let height = PageBackdrop.reach(windowHeight: windowHeight)
        switch reach {
        case .fade:
            LinearGradient(stops: [.init(color: tone.lift.color, location: 0),
                                   .init(color: tone.page.color, location: T.pageToneSolid),
                                   .init(color: tone.page.opacity(T.pageToneFadeOpacity).color, location: T.pageToneFade),
                                   .init(color: tone.page.opacity(0).color, location: 1)], startPoint: .top, endPoint: .bottom)
                .frame(height: height)
                .frame(maxWidth: .infinity)
        case .whole:
            // at least a window tall, so a short page is toned under its last row too.
            VStack(spacing: 0) {
                LinearGradient(colors: [tone.lift.color, tone.page.color], startPoint: .top, endPoint: .bottom)
                    .frame(height: height * T.pageToneSolid)
                tone.page.color
            }
            .frame(maxWidth: .infinity, minHeight: windowHeight, maxHeight: .infinity, alignment: .top)
        }
    }
}
