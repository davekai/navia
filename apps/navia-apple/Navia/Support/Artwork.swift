import AppKit
import ImageIO
import SwiftUI

@Observable final class ArtworkLoader {
    static let shared = ArtworkLoader()

    private let cache = NSCache<NSString, NSImage>()
    private static let costLimit = 160 * 1024 * 1024
    private init() {
        cache.countLimit = 800
        cache.totalCostLimit = Self.costLimit
        displaySpace = NSScreen.main?.colorSpace?.cgColorSpace
    }

    @ObservationIgnored private(set) var displaySpace: CGColorSpace?
    private(set) var displayTurn = 0

    func setDisplaySpace(_ space: CGColorSpace?) {
        guard space != displaySpace else { return }
        displaySpace = space
        displayTurn += 1
    }

    @ObservationIgnored private var decoding: [NSString: Task<NSImage?, Never>] = [:]

    nonisolated private static func decodeSize(_ pixels: Int) -> Int { CoreArt.step(for: pixels) }

    private func key(_ url: URL, _ pixels: Int, screen: Bool) -> NSString {
        "\(screen ? "S\(displayTurn)-" : "")\(Self.decodeSize(pixels))-\(url.path)" as NSString
    }

    private func keep(_ image: NSImage, _ key: NSString) {
        let cost = image.cgImage(forProposedRect: nil, context: nil, hints: nil).map { $0.bytesPerRow * $0.height } ?? 0
        cache.setObject(image, forKey: key, cost: cost)
    }

    func cached(_ url: URL, pixels: Int, screen: Bool = false, row: Bool = false) -> NSImage? {
        let key = key(url, pixels, screen: screen)
        if row { rowUse.touch(key) }
        return cache.object(forKey: key)
    }

    func clear() {
        cache.removeAllObjects()
        rowUse.removeAll()
    }

    @ObservationIgnored private var rowUse = RecentUse<NSString>(limit: rowThumbsKept)
    private static let rowThumbsKept = 96

    @ObservationIgnored private var rowTrim: Task<Void, Never>?

    func trimRows() {
        rowTrim?.cancel()
        rowTrim = Task { [weak self] in
            try? await Task.sleep(for: MemoryRelief.settle)
            guard !Task.isCancelled, let self else { return }
            for key in rowUse.overflow() { cache.removeObject(forKey: key) }
        }
    }

    func load(_ url: URL, pixels: Int, screen: Bool = false, row: Bool = false, remember: Bool = true) async -> NSImage? {
        let key = key(url, pixels, screen: screen)
        if row { rowUse.touch(key) }
        if let hit = cache.object(forKey: key) { return hit }
        if let running = decoding[key] { return await running.value }
        var file = url
        var keep = true
        if url.scheme == CoreArt.scheme {
            guard let resolved = await CoreArt.shared.file(for: url, pixels: pixels) else { return nil }
            file = resolved
            keep = !CoreArt.shared.isPlaceholder(url, pixels: pixels)
        }
        if let hit = cache.object(forKey: key) { return hit }
        if let running = decoding[key] { return await running.value }
        guard !Task.isCancelled else { return nil }
        let size = Self.decodeSize(pixels)
        let space = screen ? displaySpace : nil
        let task: Task<NSImage?, Never>
        if url.scheme == "https" {
            guard let (data, response) = try? await URLSession.shared.data(from: url),
                  (response as? HTTPURLResponse)?.statusCode == 200 else { return nil }
            task = Task.detached(priority: .userInitiated) { Self.decode(data: data, pixels: size, space: space) }
        } else {
            task = Task.detached(priority: .userInitiated) { Self.decode(file, pixels: size, space: space) }
        }
        decoding[key] = task
        let image = await task.value
        decoding[key] = nil
        if let image, keep, remember { self.keep(image, key) }
        if image == nil, url.scheme == CoreArt.scheme { await CoreArt.shared.forget(url, pixels: pixels) }
        return image
    }

    func loadNow(_ url: URL, pixels: Int) -> NSImage? {
        let key = key(url, pixels, screen: false)
        if let hit = cache.object(forKey: key) { return hit }
        guard url.scheme != "https" else { return nil }
        let file = url.scheme == CoreArt.scheme ? CoreArt.shared.knownFile(for: url, pixels: pixels) : url
        guard let file else { return nil }
        let image = Self.decode(file, pixels: Self.decodeSize(pixels), space: nil)
        if let image { keep(image, key) }
        return image
    }

    nonisolated static func decode(_ url: URL, pixels: Int, space: CGColorSpace?) -> NSImage? {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
        return thumbnail(source, pixels: pixels, space: space)
    }

    nonisolated private static func decode(data: Data, pixels: Int, space: CGColorSpace?) -> NSImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        return thumbnail(source, pixels: pixels, space: space)
    }

    nonisolated private static func thumbnail(_ source: CGImageSource, pixels: Int, space: CGColorSpace?) -> NSImage? {
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: pixels,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard var cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        if let space { cg = forDisplay(cg, space: space) }
        return NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
    }

    nonisolated static func forDisplay(_ cg: CGImage, space: CGColorSpace) -> CGImage {
        guard cg.bitsPerComponent == 8, let source = cg.colorSpace, source.model == .rgb || source.model == .monochrome,
              let context = CGContext(data: nil, width: cg.width, height: cg.height, bitsPerComponent: 8, bytesPerRow: (cg.width * 4 + 63) / 64 * 64,
                                      space: space, bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return cg }
        context.setBlendMode(.copy)
        context.interpolationQuality = .none
        context.draw(cg, in: CGRect(x: 0, y: 0, width: cg.width, height: cg.height))
        return context.makeImage() ?? cg
    }
}

enum ArtworkKind {
    case album, artist, station

    fileprivate var glyph: String {
        switch self {
        case .album: "music.note"
        case .artist: "music.microphone"
        case .station: "dot.radiowaves.left.and.right"
        }
    }
}

extension CGSize {
    static func square(_ side: CGFloat) -> CGSize { CGSize(width: side, height: side) }
}

struct ArtworkView: View {
    let url: URL?
    var kind: ArtworkKind = .album
    var alignment: Alignment = .center
    /// The vertical focus, 0 to 1, like CSS `object-position`. Nil uses `alignment`.
    var focusY: CGFloat? = nil
    /// only where art is large.
    var animates = false
    var standIn: AnyView? = nil
    var size: CGSize? = nil
    @State private var loaded: Shown?
    @State private var frames: (url: URL, frames: AnimatedFrames)?
    @State private var far = false
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.onSystemMaterial) private var onMaterial
    @Environment(\.motionLive) private var live
    @Environment(\.displayScale) private var scale

    private struct Want: Hashable {
        let url: URL?
        let pixels: Int
        let far: Bool
        var display = 0
    }

    private final class Shown {
        let url: URL
        let standIn: Bool
        let aspect: CGFloat
        private(set) var image: NSImage?

        init(url: URL, image: NSImage, standIn: Bool) {
            self.url = url
            self.standIn = standIn
            aspect = image.size.height > 0 ? image.size.width / image.size.height : 1
            self.image = image
        }

        func letGo() { image = nil }
    }

    nonisolated private static let keptLengths: CGFloat = 2

    nonisolated private static func isFar(_ proxy: GeometryProxy) -> Bool {
        guard let visible = proxy.bounds(of: .scrollView), visible.width > 0, visible.height > 0 else { return false }
        let kept = visible.insetBy(dx: -keptLengths * visible.width, dy: -keptLengths * visible.height)
        return !kept.intersects(proxy.frame(in: .scrollView))
    }

    private func drawnPixels(_ size: CGSize) -> Int {
        var aspect: CGFloat = 1
        if let loaded, loaded.url == url { aspect = loaded.aspect }
        let side = aspect >= size.width / max(size.height, 1) ? max(size.height * aspect, size.height) : max(size.width, size.width / aspect)
        let pixels = Int((side * scale).rounded(.up))
        return CoreArt.step(for: pixels)
    }

    private var forScreen: Bool { !onMaterial }

    /// art already in memory shows from the first frame; art that arrives later fades in (`T.artFade`).
    private func shown(_ pixels: Int) -> NSImage? {
        guard let url else { return nil }
        if isSnapshot { return ArtworkLoader.shared.loadNow(url, pixels: pixels) }
        if let hit = ArtworkLoader.shared.cached(url, pixels: pixels, screen: forScreen) { return hit }
        if let loaded, loaded.url == url { return loaded.image }
        return nil
    }

    var body: some View {
        if let size { art(size) } else { GeometryReader { art($0.size) } }
    }

    @ViewBuilder private func art(_ size: CGSize) -> some View {
        let drawn = size.width > 0 && size.height > 0
        let pixels = drawn ? drawnPixels(size) : 0
        let plays = animates && !isSnapshot && pixels > 0 && !far && !HiddenMemory.shared.released && !LowPower.shared.on
        let standingIn = standIn != nil && loaded?.url == url && loaded?.standIn == true
        let snapshot = isSnapshot
        ZStack(alignment: alignment) {
            if far {
                Color.clear
            } else if standingIn, let standIn {
                standIn
            } else if drawn, let shown = shown(pixels) {
                picture(shown, in: size).transition(.opacity)
                if let frames, frames.url == url, focusY == nil, !Motion.shared.reduced {
                    AnimatedArtLayer(frames: frames.frames, alignment: alignment)
                        .frame(width: size.width, height: size.height)
                }
            } else {
                fallback(in: size)
            }
        }
        .frame(width: size.width, height: size.height, alignment: alignment)
        .clipped()
        .onGeometryChange(for: Bool.self) { proxy in !snapshot && Self.isFar(proxy) } action: { next in
            var still = Transaction(animation: nil)
            still.disablesAnimations = true
            withTransaction(still) { far = next }
            if next { loaded?.letGo() }
        }
        .task(id: Want(url: url, pixels: pixels, far: far, display: forScreen ? ArtworkLoader.shared.displayTurn : 0)) {
            guard let url else { loaded = nil; return }
            guard pixels > 0, !far else { return }
            let screen = forScreen
            let wasShown = ArtworkLoader.shared.cached(url, pixels: pixels, screen: screen) != nil || loaded?.url == url
            var retry = ArtRetry()
            while !Task.isCancelled {
                let image = await ArtworkLoader.shared.load(url, pixels: pixels, screen: screen)
                #if DEBUG
                ArtworkLog.note(url, pixels: pixels, screen: screen, image: image)
                #endif
                if let image {
                    let isStandIn = url.scheme == CoreArt.scheme && CoreArt.shared.isPlaceholder(url, pixels: pixels)
                    withAnimation(wasShown || !live ? nil : T.ease(T.artFade)) { loaded = Shown(url: url, image: image, standIn: isStandIn) }
                    guard isStandIn, standIn != nil else { return }
                    try? await Task.sleep(for: CoreArt.placeholderKeep)
                    continue
                }
                guard !Task.isCancelled else { return }
                // Nothing is remembered as missing: a request can be dropped, or the network can blip.
                if loaded?.url != url { loaded = nil }
                guard url.scheme == CoreArt.scheme else { return }
                await retry.wait()
            }
        }
        .task(id: plays ? Want(url: url, pixels: pixels, far: false) : nil) {
            guard plays, let url else { frames = nil; return }
            if frames?.url != url { frames = nil }
            frames = await CoreArt.shared.animatedFrames(for: url, pixels: pixels, screen: forScreen).map { (url, $0) }
        }
    }

    @ViewBuilder private func picture(_ image: NSImage, in size: CGSize) -> some View {
        let fill = Image(nsImage: image).resizable().interpolation(.high).aspectRatio(contentMode: .fill)
        if let focusY, image.size.height > 0 {
            let height = max(size.height, size.width * image.size.height / image.size.width)
            fill.frame(width: size.width, height: height)
                .offset(y: (size.height - height) * focusY)
                .frame(width: size.width, height: size.height, alignment: .top)
        } else {
            fill.frame(width: size.width, height: size.height, alignment: alignment)
        }
    }

    private func fallback(in size: CGSize) -> some View {
        T.panel2.color.overlay(
            Image(systemName: kind.glyph)
                .font(.system(size: max(10, size.width * T.artGlyph), weight: T.symbolWeight))
                .foregroundStyle(T.t3.color)
        )
    }
}

#if DEBUG
@MainActor enum ArtworkLog {
    static let on = UserDefaults.standard.bool(forKey: "naviaLogArtwork")
    static func note(_ url: URL, pixels: Int, screen: Bool, image: NSImage?) {
        guard on else { return }
        let standIn = url.scheme == CoreArt.scheme && CoreArt.shared.isPlaceholder(url, pixels: pixels)
        NSLog("art %@ %d%@: %@", url.lastPathComponent, pixels, screen ? " screen" : "", image == nil ? "none" : standIn ? "stand-in" : "image")
    }
}
#endif

/// the waits between tries at reading artwork that isn't there yet, doubling from `T.artRetryFirst` to `T.artRetryMax`.
struct ArtRetry {
    private var delay = T.artRetryFirst

    mutating func wait() async {
        try? await Task.sleep(for: .seconds(delay))
        delay = min(delay * 2, T.artRetryMax)
    }

    /// asks until there's an answer or the task is cancelled.
    static func until<Found>(_ read: () async -> Found?) async -> Found? {
        var retry = ArtRetry()
        while !Task.isCancelled {
            if let found = await read() { return found }
            await retry.wait()
        }
        return nil
    }
}
