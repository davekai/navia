import Foundation

/// The colors derived from a piece of artwork, matching GPUI's.
struct Tint: Equatable, Sendable {
    let vivid: RGBA
    let fg: RGBA
    let fgDim: RGBA
    /// The bar's glow, at a fixed lightness so dark covers still glow.
    let barGlow: RGBA
    /// The player's background: `vivid` with its lightness capped at .47 instead of .6, so light covers keep 4.5:1 under
    /// the player's text.
    let playerVivid: RGBA
    /// The brightest ink: the transport glyphs and the progress and volume fills.
    let playerFg: RGBA
    /// The dimmer ink, fully opaque: the artist, the times and the volume row's icons.
    let playerFgDim: RGBA

    init(hex: String?) {
        let base = hex.flatMap(RGBA.init(hex:)) ?? T.tintFallback
        let (l, c, h) = OKLCH.from(base)
        vivid = OKLCH.rgb(l: min(0.6, max(0.27, l + 0.03)), c: min(0.15, c * 1.25), h: h)
        fg = OKLCH.rgb(l: 0.86, c: min(0.13, c * 1.5), h: h)
        fgDim = OKLCH.rgb(l: 0.88, c: 0.06, h: h)
        barGlow = Self.glow(c: c, h: h)
        playerVivid = OKLCH.rgb(l: min(T.tintTextSafeL, max(0.27, l + 0.03)), c: min(0.15, c * 1.25), h: h)
        playerFg = OKLCH.rgb(l: 0.90, c: min(0.13, c * 1.8), h: h)
        playerFgDim = OKLCH.rgb(l: 0.85, c: min(0.11, c * 1.6), h: h)
    }

    static func glow(c: Double, h: Double) -> RGBA { OKLCH.rgb(l: 0.62, c: min(0.15, max(0.05, c * 1.7)), h: h) }
}

struct PageInk: Equatable, Sendable {
    var t2: RGBA
    var t3: RGBA
    var line: RGBA
    var row: RGBA
    var glass: RGBA?

    static let neutral = PageInk(t2: T.t2, t3: T.t3, line: T.line, row: T.row, glass: nil)
}

struct PageLegibility: Equatable, Sendable {
    let inks: [RGBA]
    let glass: RGBA?
    /// the contrast the inks keep over glass.
    var pill = T.pageToneContrast

    static let neutral = PageLegibility(inks: [T.t3], glass: nil)

    func holds(over backdrop: RGBA) -> Bool {
        let tinted = glass.map { $0.opacity(1).mixed(with: backdrop, amount: $0.a) } ?? backdrop
        let over = RGBA(1, 1, 1).mixed(with: tinted, amount: T.pageGlassLight)
        return [(backdrop, T.pageToneContrast), (over, pill)].allSatisfy { bg, least in inks.allSatisfy { $0.contrast(against: bg) >= least } }
    }

    func glowBrightness(peak: RGBA, over page: RGBA) -> Double {
        let gray = 0.2126 * peak.r + 0.7152 * peak.g + 0.0722 * peak.b
        func saturated(_ c: Double) -> Double { min(1, max(0, gray + (c - gray) * T.pageGlowSaturation)) }
        let lit = RGBA(saturated(peak.r), saturated(peak.g), saturated(peak.b))
        var m = T.pageGlowBrightness
        while m > 0 && !holds(over: RGBA(lit.r * m, lit.g * m, lit.b * m).mixed(with: page, amount: T.pageGlowOpacity)) {
            m -= T.pageGlowStep
        }
        return max(0, m)
    }
}

struct PageTone: Equatable, Sendable {
    let hex: String
    let page: RGBA
    let lift: RGBA
    let ink: PageInk
    let header: RGBA
    let legibility: PageLegibility

    private init(hex: String, color: PageToneColor) {
        self.hex = hex
        let tint = Tint(hex: hex)
        let art = RGBA(hex: hex) ?? T.tintFallback
        let base = OKLCH.from(art)
        let (c, h) = (base.c, base.h)
        let cc = min(T.pageToneChromaMax, c * T.pageToneChromaGain)
        let own = color == .own
        func ink(_ ink: (l: Double, share: Double, cap: Double), _ least: Double) -> RGBA {
            OKLCH.rgb(l: max(ink.l, least), c: min(ink.cap, cc * ink.share), h: h)
        }
        func lift(of page: RGBA) -> RGBA {
            let top = OKLCH.from(page)
            return own ? page : OKLCH.rgb(l: top.l + T.pageLiftL, c: top.c * T.pageLiftC, h: top.h)
        }
        func glass(_ l: Double) -> RGBA { OKLCH.rgb(l: l + T.pageGlassL, c: cc, h: h).opacity(T.pageGlassTint) }
        func reading(_ l: Double, _ least: Double) -> PageLegibility {
            let t3 = ink(T.pageInkT3, least)
            return own ? PageLegibility(inks: [t3], glass: glass(l), pill: T.pagePillContrast) : PageLegibility(inks: [t3, tint.fgDim, tint.fg], glass: glass(l))
        }
        var l = own ? base.l : T.pageToneL
        var least = own ? T.pageInkT3.l : 0
        var page = own ? art : OKLCH.rgb(l: l, c: cc, h: h)
        while !reading(l, least).holds(over: lift(of: page)) {
            if own, least < T.pageInkBrightest {
                least += T.pageToneStep
                continue
            }
            if l <= (own ? 0 : T.pageToneFloorL) { break }
            l -= T.pageToneStep
            page = own ? OKLCH.fit(l: max(0, l), c: c, h: h) : OKLCH.rgb(l: l, c: cc, h: h)
        }
        self.page = page
        self.lift = lift(of: page)
        legibility = reading(l, least)
        let t3 = ink(T.pageInkT3, least)
        self.ink = PageInk(t2: ink(T.pageInkT2, least), t3: t3,
                      line: OKLCH.rgb(l: T.pageInkLine.l, c: cc * T.pageInkLine.share, h: h).opacity(T.pageInkLine.alpha),
                      row: OKLCH.rgb(l: T.pageInkRow.l, c: cc * T.pageInkRow.share, h: h).opacity(T.pageInkRow.alpha),
                      glass: glass(l))
        var hl = base.l
        var header = art
        while hl > 0 && !legibility.holds(over: header.mixed(with: self.lift, amount: T.pageTintTop)) {
            hl -= T.pageToneStep
            header = OKLCH.rgb(l: max(0, hl), c: base.c, h: base.h)
        }
        self.header = header
    }

    private static var known: [String: PageTone] = [:]

    static func of(hex: String, color: PageToneColor = .hue) -> PageTone {
        let key = color == .own ? hex + "/own" : hex
        if let hit = known[key] { return hit }
        let tone = PageTone(hex: hex, color: color)
        known[key] = tone
        return tone
    }
}

/// how the page takes the art's color: `hue` is the art's hue at the page's own lightness, darkened until the inks
/// read. `own` is the art's color itself, flat, its dim inks brightened until they read.
enum PageToneColor: Sendable { case hue, own }

enum OKLCH {
    private static func linear(_ c: Double) -> Double { c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4) }
    private static func gamma(_ c: Double) -> Double { c <= 0.0031308 ? 12.92 * c : 1.055 * pow(c, 1 / 2.4) - 0.055 }

    static func from(_ color: RGBA) -> (l: Double, c: Double, h: Double) {
        let (r, g, b) = (linear(color.r), linear(color.g), linear(color.b))
        let l1 = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
        let m1 = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
        let s1 = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
        let L = 0.2104542553 * l1 + 0.7936177850 * m1 - 0.0040720468 * s1
        let A = 1.9779984951 * l1 - 2.4285922050 * m1 + 0.4505937099 * s1
        let B = 0.0259040371 * l1 + 0.7827717662 * m1 - 0.8086757660 * s1
        return (L, hypot(A, B), atan2(B, A))
    }

    static func rgb(l: Double, c: Double, h: Double) -> RGBA {
        let A = c * Foundation.cos(h), B = c * Foundation.sin(h)
        let l1 = l + 0.3963377774 * A + 0.2158037573 * B
        let m1 = l - 0.1055613458 * A - 0.0638541728 * B
        let s1 = l - 0.0894841775 * A - 1.2914855480 * B
        let (l3, m3, s3) = (l1 * l1 * l1, m1 * m1 * m1, s1 * s1 * s1)
        let r = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3
        let g = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3
        let b = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3
        func clip(_ v: Double) -> Double { min(1, max(0, gamma(max(0, v)))) }
        return RGBA(clip(r), clip(g), clip(b))
    }

    static func fit(l: Double, c: Double, h: Double) -> RGBA {
        var c = c
        while c > T.gamutFitMinC && !inSRGB(l: l, c: c, h: h) { c -= T.gamutFitStep }
        return rgb(l: l, c: c, h: h)
    }

    static func inSRGB(l: Double, c: Double, h: Double) -> Bool {
        let A = c * Foundation.cos(h), B = c * Foundation.sin(h)
        let l1 = l + 0.3963377774 * A + 0.2158037573 * B
        let m1 = l - 0.1055613458 * A - 0.0638541728 * B
        let s1 = l - 0.0894841775 * A - 1.2914855480 * B
        let (l3, m3, s3) = (l1 * l1 * l1, m1 * m1 * m1, s1 * s1 * s1)
        let rgb = [4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
                   -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
                   -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3]
        return rgb.allSatisfy { $0 >= -1e-4 && $0 <= 1 + 1e-4 }
    }
}
