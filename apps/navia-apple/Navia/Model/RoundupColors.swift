import AppKit
import simd

@MainActor enum PictureColors {
    private static var known: [URL: [Cluster]] = [:]

    struct Cluster {
        let color: RGBA
        let share: Double
    }

    static func clusters(_ url: URL, _ image: NSImage) -> [Cluster] {
        if let done = known[url] { return done }
        let found = measure(image)
        known[url] = found
        return found
    }

    private static func measure(_ image: NSImage) -> [Cluster] {
        kmeans(oklab(image)).map { p, share in
            Cluster(color: OKLCH.rgb(l: p.x, c: (p.y * p.y + p.z * p.z).squareRoot(), h: atan2(p.z, p.y)), share: share)
        }
    }

    private static func oklab(_ image: NSImage) -> [SIMD3<Double>] {
        let side = T.roundupColorSide
        guard let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
              let ctx = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
              let raw = ctx.data else { return [] }
        ctx.interpolationQuality = .medium
        ctx.draw(cg, in: CGRect(x: 0, y: 0, width: side, height: side))
        let bytes = UnsafeBufferPointer(start: raw.assumingMemoryBound(to: UInt8.self), count: side * side * 4)
        var px: [SIMD3<Double>] = []
        px.reserveCapacity(side * side)
        for i in stride(from: 0, to: bytes.count, by: 4) {
            let c = OKLCH.from(RGBA(Double(bytes[i]) / 255, Double(bytes[i + 1]) / 255, Double(bytes[i + 2]) / 255))
            px.append(SIMD3(c.l, c.c * cos(c.h), c.c * sin(c.h)))
        }
        return px
    }

    private static func kmeans(_ px: [SIMD3<Double>]) -> [(center: SIMD3<Double>, share: Double)] {
        let k = T.roundupColorK
        guard px.count >= k else { return [] }
        let sorted = px.sorted { $0.x < $1.x }
        var centers = (0..<k).map { sorted[(2 * $0 + 1) * sorted.count / (2 * k)] }
        var members = [Int](repeating: 0, count: px.count)
        for _ in 0..<12 {
            for (i, p) in px.enumerated() {
                members[i] = centers.indices.min { a, b in simd_length_squared(p - centers[a]) < simd_length_squared(p - centers[b]) }!
            }
            var sums = [SIMD3<Double>](repeating: .zero, count: k)
            var counts = [Int](repeating: 0, count: k)
            for (i, m) in members.enumerated() {
                sums[m] += px[i]
                counts[m] += 1
            }
            for c in 0..<k where counts[c] > 0 { centers[c] = sums[c] / Double(counts[c]) }
        }
        var counts = [Int](repeating: 0, count: k)
        for m in members { counts[m] += 1 }
        return (0..<k).map { (centers[$0], Double(counts[$0]) / Double(px.count)) }.sorted { $0.share > $1.share }
    }

    static func vivid(_ url: URL, _ image: NSImage) -> RGBA? {
        func score(_ cluster: Cluster) -> Double { OKLCH.from(cluster.color).c * cluster.share.squareRoot() }
        guard let lead = clusters(url, image).max(by: { score($0) < score($1) }) else { return nil }
        let o = OKLCH.from(lead.color)
        let l = min(max(o.l, T.vividBottomL.lowerBound), T.vividBottomL.upperBound)
        let c = min(max(o.c * T.vividBoost, T.vividChroma.lowerBound), T.vividChroma.upperBound)
        return fitOKLCH(l: l, c: c, hue: o.h * 180 / .pi)
    }

    static func vividTop(_ bottom: RGBA) -> RGBA {
        let o = OKLCH.from(bottom)
        return OKLCH.rgb(l: o.l * T.vividTopL, c: o.c * T.vividTopC, h: o.h)
    }

    static func vividInk(_ bottom: RGBA?) -> RGBA {
        guard let bottom else { return T.t2 }
        let o = OKLCH.from(bottom)
        return OKLCH.rgb(l: T.tileInkL, c: min(T.tileInkChroma, o.c * T.tileInkBoost), h: o.h)
    }

    static func field(_ url: URL?, _ art: [URL: NSImage]) -> [RGBA]? {
        guard let url, let image = art[url] else { return nil }
        let cs = clusters(url, image)
        guard cs.count == T.roundupColorK, cs.contains(where: { OKLCH.from($0.color).c > T.roundupColorChroma.lowerBound / T.roundupColorBoost }) else { return nil }
        return cs.enumerated().map { i, cluster in
            let o = OKLCH.from(cluster.color)
            let c = min(max(o.c * T.roundupColorBoost, T.roundupColorChroma.lowerBound), T.roundupColorChroma.upperBound)
            return fitOKLCH(l: T.roundupColorL[i], c: c, hue: warmed(o.h * 180 / .pi))
        }
    }

    static func accent(_ url: URL?, _ art: [URL: NSImage], l: Double) -> RGBA? {
        guard let url, let image = art[url], let best = clusters(url, image).max(by: { OKLCH.from($0.color).c < OKLCH.from($1.color).c }) else { return nil }
        let o = OKLCH.from(best.color)
        return fitOKLCH(l: l, c: max(o.c, T.roundupColorChroma.lowerBound), hue: warmed(o.h * 180 / .pi))
    }
}

// MARK: the story's palettes and inks

func roundupRing(_ hue: Double) -> [RGBA] { T.roundupRing.map { fitOKLCH(l: $0.l, c: $0.c, hue: warmed(hue + $0.step)) } }

struct RoundupInks: Equatable {
    var display: RGBA
    var body: RGBA
    var dim: RGBA

    init(hue: Double, field: [RGBA]) {
        let under = Self.underText(field)
        display = Self.lightest(hue, from: T.roundupInkFrom, chroma: T.roundupInkChroma, contrast: T.roundupInkContrast, under: under)
            ?? fitOKLCH(l: 0.97, c: 0.05, hue: hue)
        body = Self.lightest(hue, from: T.roundupBodyInk.l, chroma: T.roundupBodyInk.c, contrast: T.roundupBodyInk.contrast, under: under) ?? RGBA(1, 1, 1)
        dim = Self.lightest(hue, from: T.roundupDimInk.l, chroma: T.roundupDimInk.c, contrast: T.roundupDimInk.contrast, under: under) ?? RGBA(1, 1, 1)
    }

    init(display: RGBA, body: RGBA, dim: RGBA) {
        self.display = display
        self.body = body
        self.dim = dim
    }

    func toward(_ other: RoundupInks, _ m: Double) -> RoundupInks {
        RoundupInks(display: display.mixed(with: other.display, amount: 1 - m), body: body.mixed(with: other.body, amount: 1 - m), dim: dim.mixed(with: other.dim, amount: 1 - m))
    }

    private static func underText(_ field: [RGBA]) -> [RGBA] {
        let b = T.roundupFieldBase, k = T.roundupUnderText
        return [b] + field.map { RGBA(1 - (1 - b.r) * (1 - $0.r * k), 1 - (1 - b.g) * (1 - $0.g * k), 1 - (1 - b.b) * (1 - $0.b * k)) }
    }

    private static func lightest(_ hue: Double, from: Double, chroma: Double, contrast: Double, under: [RGBA]) -> RGBA? {
        var l = from
        while l < 0.99 {
            let c = fitOKLCH(l: l, c: chroma, hue: hue)
            if under.allSatisfy({ c.contrast(against: $0) >= contrast }) { return c }
            l += 0.01
        }
        return nil
    }
}

extension PictureColors {
    static func ring(_ url: URL?, _ art: [URL: NSImage]) -> (field: [RGBA], hue: Double)? {
        guard let url, let image = art[url] else { return nil }
        let ranked = clusters(url, image)
            .map { (o: OKLCH.from($0.color), score: OKLCH.from($0.color).c * $0.share.squareRoot()) }
            .filter { $0.o.c >= T.roundupPictureChroma }
            .sorted { $0.score > $1.score }
        var hues: [Double] = []
        for x in ranked {
            let h = (x.o.h * 180 / .pi + 360).truncatingRemainder(dividingBy: 360)
            if hues.allSatisfy({ abs(((h - $0 + 540).truncatingRemainder(dividingBy: 360)) - 180) >= T.roundupPictureHueGap }) { hues.append(h) }
            if hues.count == 2 { break }
        }
        guard let lead = hues.first else { return nil }
        let ring = T.roundupRing
        let h = [lead, lead, hues.count > 1 ? hues[1] : lead + ring[2].step, lead + ring[3].step]
        return ((0..<4).map { fitOKLCH(l: ring[$0].l, c: ring[$0].c, hue: warmed(h[$0])) }, warmed(lead))
    }
}
