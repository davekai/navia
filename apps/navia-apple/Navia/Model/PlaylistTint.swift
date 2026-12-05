import AppKit
import CoreGraphics
import SwiftUI

/// when this changes, the page tint is read again.
nonisolated enum PlaylistCoverSource: Hashable, Sendable {
    case image(URL)
    case grid([URL])
    case cover(URL, grid: [URL])
    case bundled(BundledCover)
    case none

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
    private init() {}

    func reset() {
        known.removeAll()
        palettes.removeAll()
        peaks.removeAll()
        vivids.removeAll()
    }

    func cached(_ source: PlaylistCoverSource) -> String? { known[source] }

    /// The tint for what the cover shows, or nil if there's no art or it couldn't be read yet.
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
        case .image(let url):
            if url.scheme == CoreArt.scheme {
                _ = await CoreArt.shared.file(for: url, pixels: CoreArt.tintPixels)
                hex = CoreArt.shared.tint(for: url)
            } else if let image = await ArtworkLoader.shared.load(url, pixels: 128) {
                hex = Self.tint { context, side in Self.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side), context) }
            }
        case .grid(let urls):
            var images: [NSImage] = []
            for url in urls {
                guard let image = await ArtworkLoader.shared.load(url, pixels: 128) else { return nil }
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

    func cachedPalette(_ cover: URL) -> [RGBA]? { palettes[cover] }

    func readPalette(_ cover: URL) async -> [RGBA]? {
        if let hit = palettes[cover] { return hit }
        guard let image = await ArtworkLoader.shared.load(cover, pixels: 128),
              let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        let side = Self.side
        let found = await Task.detached(priority: .utility) { coverPixels(cg, side: side).map { coverPalette(rgba: $0, side: side) } }.value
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
        guard let image = await ArtworkLoader.shared.load(picture, pixels: 128) else { return nil }
        if picture.scheme == CoreArt.scheme && CoreArt.shared.isPlaceholder(picture, pixels: 128) { return nil }
        guard let color = PictureColors.vivid(picture, image) else { return nil }
        vivids[picture] = color
        return color
    }

    func cachedGlowPeak(_ photo: URL) -> RGBA? { peaks[photo] }

    func readGlowPeak(_ photo: URL) async -> RGBA?? {
        if let hit = peaks[photo] { return hit }
        guard let image = await ArtworkLoader.shared.load(photo, pixels: 128) else { return nil }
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
        return dominantTintHex(rgba: bytes)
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

nonisolated struct HueBins {
    static let count = 24
    var weight = [Float](repeating: 0, count: count)
    var color = [[Float]](repeating: [0, 0, 0], count: count)
    var x = [Float](repeating: 0, count: count)
    var total: [Float] = [0, 0, 0]
    var pixels: Float = 0

    init(rgba: [UInt8], side: Int) {
        for at in stride(from: 0, to: rgba.count - 3, by: 4) where rgba[at + 3] >= 128 {
            let a = Float(rgba[at + 3]) / 255
            let (r, g, b) = (Float(rgba[at]) / a, Float(rgba[at + 1]) / a, Float(rgba[at + 2]) / a)
            total[0] += r; total[1] += g; total[2] += b
            pixels += 1
            let (top, low) = (max(r, g, b), min(r, g, b))
            let chroma = top - low
            if chroma < 16 { continue }
            var hue: Float
            if top == r {
                hue = ((g - b) / chroma).truncatingRemainder(dividingBy: 6)
                if hue < 0 { hue += 6 }
            } else if top == g {
                hue = (b - r) / chroma + 2
            } else {
                hue = (r - g) / chroma + 4
            }
            hue /= 6
            let bin = min(Int(hue * Float(Self.count)), Self.count - 1)
            let w = (chroma / max(top, 1)) * (top / 255)
            weight[bin] += w
            color[bin][0] += r * w; color[bin][1] += g * w; color[bin][2] += b * w
            x[bin] += Float((at / 4) % side) * w
        }
    }
}

nonisolated func dominantTintHex(rgba: [UInt8]) -> String {
    let bins = HueBins(rgba: rgba, side: max(1, Int(Double(rgba.count / 4).squareRoot())))
    var out: [Int]
    if let best = bins.weight.indices.max(by: { bins.weight[$0] < bins.weight[$1] }), bins.weight[best] > 0 {
        out = bins.color[best].map { Int($0 / bins.weight[best]) }
    } else if bins.pixels > 0 {
        out = bins.total.map { Int($0 / bins.pixels) }
    } else {
        out = [0, 0, 0]
    }
    out = out.map { min(255, max(0, $0)) }
    return String(format: "%02x%02x%02x", out[0], out[1], out[2])
}

nonisolated func coverPalette(rgba: [UInt8], side: Int) -> [[Double]] {
    let bins = HueBins(rgba: rgba, side: side)
    let gap = Int((T.barGlowHueGap * Double(HueBins.count) / 360).rounded())
    var picked: [Int] = []
    for bin in bins.weight.indices.sorted(by: { bins.weight[$0] > bins.weight[$1] }) where bins.weight[bin] > 0 {
        guard picked.count < T.barGlowColors else { break }
        if let first = picked.first, bins.weight[bin] < bins.weight[first] * T.barGlowMinShare { break }
        if picked.allSatisfy({ min(abs($0 - bin), HueBins.count - abs($0 - bin)) >= gap }) { picked.append(bin) }
    }
    return picked.sorted { bins.x[$0] / bins.weight[$0] < bins.x[$1] / bins.weight[$1] }
        .map { bin in bins.color[bin].map { Double($0 / bins.weight[bin]) / 255 } }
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
                var delay: Double = 2
                while !Task.isCancelled {
                    if source == .none {
                        hold(id, nil)
                        return
                    }
                    if let found = await PlaylistTints.shared.read(source) {
                        hold(id, found)
                        return
                    }
                    try? await Task.sleep(for: .seconds(delay))
                    delay = min(60, delay * 2)
                }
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
    func pageTone(hex: String?) -> some View { modifier(PageToneApply(hex: hex)) }

    func pageTone(id: String, cover: PlaylistCoverSource) -> some View {
        CoverTintRead(id: id, source: cover) { hex in self.pageTone(hex: hex) }
    }
}

private struct PageToneApply: ViewModifier {
    let hex: String?

    func body(content: Content) -> some View {
        let tone = hex.map(PageTone.of(hex:))
        content
            .environment(\.pageTone, tone)
            .transformPreference(PageBarKey.self) { $0?.tone = tone }
    }
}

struct PageBackdrop: View {
    enum Top: Equatable {
        case tint(String)
        case toneTint
        case glow(URL)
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
            case .glow(let url): PageGlow(url: url, windowHeight: windowHeight)
            }
        }
        .animation(T.easeOut(T.tintFade), value: tone?.hex)
        .allowsHitTesting(false)
        .ignoresSafeArea(.container, edges: .leading)
    }

    static func reach(windowHeight: CGFloat) -> CGFloat { max(T.pageToneReach, windowHeight * T.pageToneReachWindow) }
}

private struct PageToneFill: View {
    let tone: PageTone
    @Environment(\.pageContext.windowHeight) private var windowHeight

    var body: some View {
        LinearGradient(stops: [.init(color: tone.lift.color, location: 0),
                               .init(color: tone.page.color, location: T.pageToneSolid),
                               .init(color: tone.page.opacity(T.pageToneFadeOpacity).color, location: T.pageToneFade),
                               .init(color: tone.page.opacity(0).color, location: 1)], startPoint: .top, endPoint: .bottom)
            .frame(height: PageBackdrop.reach(windowHeight: windowHeight))
            .frame(maxWidth: .infinity)
    }
}
