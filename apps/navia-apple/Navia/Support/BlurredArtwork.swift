import AppKit
import CoreImage
import SwiftUI

/// art blurred once into a small half-float image and stretched over its box. it looks like `blur(radius:)` over the
/// art filling the box, for a few KB instead of a live blur's window-sized buffers.
struct BlurredArtwork: View {
    let url: URL?
    let radius: CGFloat
    var alignment: Alignment = .center
    /// the vertical focus, as `ArtworkView.focusY`.
    var focusY: CGFloat? = nil
    /// like `blur(opaque: true)`: only the art inside the box counts, so its edges don't fade out.
    var opaque = false
    /// the box is this many times the space offered, centered on it, as a `scaleEffect` before a blur.
    var oversize: CGFloat = 1
    @State private var shown: (key: PreBlur.Key, image: CGImage)?
    @Environment(\.motionLive) private var live

    var body: some View {
        GeometryReader { proxy in
            let box = CGSize(width: proxy.size.width * oversize, height: proxy.size.height * oversize)
            let key = PreBlur.Key(url: url, width: Int(box.width.rounded()), height: Int(box.height.rounded()), radius: radius, opaque: opaque,
                                  alignment: PreBlur.place(alignment), focusY: focusY, display: ArtworkLoader.shared.displayTurn)
            ZStack {
                if let shown { Image(decorative: shown.image, scale: 1).resizable().interpolation(.high).transition(.opacity) }
            }
            .frame(width: box.width, height: box.height)
            .position(x: proxy.size.width / 2, y: proxy.size.height / 2)
            .task(id: key) { await load(key, box: box) }
        }
        .allowsHitTesting(false)
    }

    private func load(_ key: PreBlur.Key, box: CGSize) async {
        if let hit = PreBlur.cached(key) { shown = (key, hit); return }
        // while the box changes, as in a live resize, the last image stretches until it settles.
        if shown != nil { try? await Task.sleep(for: .seconds(T.preBlurSettle)) }
        guard !Task.isCancelled, let url, box.width > 0, box.height > 0,
              let image = await ArtworkLoader.shared.load(url, pixels: CoreArt.glowPixels, remember: false),
              let source = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return }
        let space = ArtworkLoader.shared.displaySpace ?? CGColorSpace(name: CGColorSpace.sRGB)!
        let (radius, opaque, alignment, focusY) = (radius, opaque, alignment, focusY)
        let made = await Task.detached(priority: .userInitiated) {
            PreBlur.make(source, box: box, radius: radius, opaque: opaque, alignment: alignment, focusY: focusY, space: space)
        }.value
        guard !Task.isCancelled, let made else { return }
        PreBlur.keep(made, key)
        withAnimation(shown == nil && live ? T.ease(T.artFade) : nil) { shown = (key, made) }
    }
}

enum PreBlur {
    struct Key: Hashable {
        let url: URL?
        let width: Int
        let height: Int
        let radius: CGFloat
        let opaque: Bool
        let alignment: Int
        let focusY: CGFloat?
        let display: Int
    }

    private final class Box {
        let image: CGImage
        init(_ image: CGImage) { self.image = image }
    }

    @MainActor private static let cache: NSCache<NSString, Box> = {
        let cache = NSCache<NSString, Box>()
        cache.countLimit = T.preBlurKept
        return cache
    }()

    @MainActor static func cached(_ key: Key) -> CGImage? { cache.object(forKey: "\(key)" as NSString)?.image }
    @MainActor static func keep(_ image: CGImage, _ key: Key) { cache.setObject(Box(image), forKey: "\(key)" as NSString) }

    static func place(_ alignment: Alignment) -> Int {
        (alignment.horizontal == .leading ? 0 : alignment.horizontal == .trailing ? 2 : 1) * 3
            + (alignment.vertical == .top ? 0 : alignment.vertical == .bottom ? 2 : 1)
    }

    /// SwiftUI's blur radius is the Gaussian's standard deviation. the image keeps `T.preBlurPitch` samples per
    /// deviation, worked out `T.preBlurWork` times finer so an opaque edge clamps at the art's true edge.
    nonisolated static func make(_ source: CGImage, box: CGSize, radius: CGFloat, opaque: Bool, alignment: Alignment, focusY: CGFloat?,
                                 space: CGColorSpace) -> CGImage? {
        let pitch = radius / T.preBlurPitch
        let (w, h) = (max(2, Int((box.width / pitch).rounded(.up))), max(2, Int((box.height / pitch).rounded(.up))))
        let (fw, fh) = (w * T.preBlurWork, h * T.preBlurWork)
        let k = CGSize(width: CGFloat(fw) / box.width, height: CGFloat(fh) / box.height)
        guard let context = CGContext(data: nil, width: fw, height: fh, bitsPerComponent: 16, bytesPerRow: 0, space: space,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.floatComponents.rawValue
                                          | CGBitmapInfo.byteOrder16Little.rawValue)
        else { return nil }
        context.interpolationQuality = .high
        let art = placed(CGSize(width: source.width, height: source.height), in: box, alignment: alignment, focusY: focusY)
        // Core Graphics counts rows from the bottom.
        context.draw(source, in: CGRect(x: art.minX * k.width, y: (box.height - art.maxY) * k.height, width: art.width * k.width, height: art.height * k.height))
        guard let drawn = context.makeImage() else { return nil }
        let input = CIImage(cgImage: drawn)
        // opaque: blurred with nothing outside, then divided by its own coverage.
        let spread = input.applyingGaussianBlur(sigma: Double(radius * k.width)).cropped(to: input.extent)
        let blurred = opaque ? spread.unpremultiplyingAlpha().settingAlphaOne(in: input.extent) : spread
        let small = blurred.transformed(by: CGAffineTransform(scaleX: CGFloat(w) / CGFloat(fw), y: CGFloat(h) / CGFloat(fh)))
        let out = CGRect(x: 0, y: 0, width: w, height: h)
        let ci = CIContext(options: [.workingColorSpace: space, .workingFormat: CIFormat.RGBAh, .cacheIntermediates: false])
        return ci.createCGImage(small.cropped(to: out), from: out, format: .RGBAh, colorSpace: space)
    }

    /// where `ArtworkView` puts a filling picture in its box.
    nonisolated private static func placed(_ image: CGSize, in box: CGSize, alignment: Alignment, focusY: CGFloat?) -> CGRect {
        let scale = max(box.width / image.width, box.height / image.height)
        let size = CGSize(width: image.width * scale, height: image.height * scale)
        let x = alignment.horizontal == .leading ? 0 : alignment.horizontal == .trailing ? box.width - size.width : (box.width - size.width) / 2
        let y: CGFloat = if let focusY { (box.height - size.height) * focusY } else {
            alignment.vertical == .top ? 0 : alignment.vertical == .bottom ? box.height - size.height : (box.height - size.height) / 2
        }
        return CGRect(x: x, y: y, width: size.width, height: size.height)
    }
}
