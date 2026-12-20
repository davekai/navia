import AppKit
import SwiftUI

// MARK: timing

enum RoundupEase {
    static func clamp(_ x: Double) -> Double { min(1, max(0, x)) }
    static func smooth(_ x: Double) -> Double { let x = clamp(x); return x * x * (3 - 2 * x) }
    static func out(_ x: Double) -> Double { 1 - pow(1 - clamp(x), 4) }
}

enum RoundupBuild {
    static func at(_ step: Double) -> Double { T.roundupResult + step * T.roundupStep }
    static func rank(_ i: Int, _ n: Int) -> Double {
        i == 0 ? opens(n) + T.roundupStep / 2 : T.roundupRankFirst + Double(n - 1 - i) * T.roundupRankGap
    }
    static func opens(_ n: Int) -> Double { T.roundupRankFirst + Double(max(0, n - 1)) * T.roundupRankGap + T.roundupStep / 2 }
    static func rankLanded(_ n: Int) -> Double { rank(0, n) + T.roundupRankLand }
    static let pictureLanded = at(0) + T.roundupArrive

    static func count(_ value: Int, _ s: Double, _ at: Double, _ length: Double, _ reduced: Bool) -> Int {
        reduced ? value : Int((Double(value) * RoundupEase.out((s - at) / length)).rounded(.down))
    }
}

struct RoundupFly {
    var zoom: Float = 0
    var flash: Float = 0
    var mix: Double = 1

    init(_ x: Double?, reduced: Bool) {
        guard let x else { return }
        if reduced {
            mix = RoundupEase.smooth(x)
            return
        }
        let bell = Float(pow(sin(.pi * x), 2))
        zoom = Float(RoundupEase.smooth(x))
        flash = T.roundupFlyFlash * bell
        mix = RoundupEase.smooth((x - 0.25) / 0.5)
    }
}

// MARK: pieces

extension EnvironmentValues {
    @Entry var roundupInks: RoundupInks? = nil
}

extension RoundupInks {
    static let plain = RoundupInks(display: RGBA(1, 1, 1), body: RGBA(1, 1, 1), dim: RGBA(1, 1, 1))
}

struct RoundupDisplay: View {
    let text: String
    let size: CGFloat
    var width: CGFloat = T.roundupMaxW
    var align: TextAlignment = .center
    var fit = true
    var opacity = 1.0
    @Environment(\.roundupInks) private var given
    private var inks: RoundupInks { given ?? .plain }

    var body: some View {
        let s = fit ? Self.fitted(text, size, width) : size
        let wraps = fit && Self.widest(text, s) > width
        Text(verbatim: text.replacingOccurrences(of: "\n", with: "\u{200A}\n") + "\u{200A}")
            .font(Font(Brand.wordFont(size: s)))
            .tracking(T.roundupTracking * s)
            .lineSpacing(-s * T.roundupLineGap)
            .multilineTextAlignment(align)
            .foregroundStyle(inks.display.opacity(opacity).color)
            .fixedSize(horizontal: fit && !wraps, vertical: true)
            .frame(width: wraps ? width : nil, alignment: align == .leading ? .leading : align == .trailing ? .trailing : .center)
    }

    static func fitted(_ text: String, _ size: CGFloat, _ width: CGFloat) -> CGFloat {
        let widest = widest(text, size)
        return widest <= width ? size : max(size * T.roundupFitMin, (size * width / widest).rounded(.down))
    }

    private static func widest(_ text: String, _ size: CGFloat) -> CGFloat {
        let font = Brand.wordFont(size: size)
        return text.split(separator: "\n").map { (String($0) as NSString).size(withAttributes: [.font: font, .kern: T.roundupTracking * size]).width }.max() ?? 0
    }
}

struct RoundupFact: View {
    let text: String
    var dim = false
    var size = T.roundupFact
    @Environment(\.roundupInks) private var given
    private var inks: RoundupInks { given ?? .plain }
    var body: some View {
        Text(verbatim: text).font(.navia(size, T.roundupTextWeight)).foregroundStyle((dim ? inks.dim : inks.body).color)
    }
}

struct RoundupStat: View {
    let label: String
    let value: String
    @Environment(\.roundupInks) private var given
    private var inks: RoundupInks { given ?? .plain }
    var body: some View {
        VStack(alignment: .leading, spacing: T.px(6)) {
            Text(label).font(.system(size: T.roundupLabel, weight: T.roundupLabelWeight)).textCase(.uppercase).tracking(T.roundupLabelTracking)
                .foregroundStyle(inks.dim.color).fixedSize()
            RoundupDisplay(text: value, size: T.roundupStat, fit: false).monospacedDigit()
        }
    }
}

struct RoundupArt: View {
    let url: URL?
    let art: [URL: NSImage]
    var circle = false
    var radius: CGFloat = 0

    var body: some View {
        Color.white.opacity(url.flatMap { art[$0] } == nil ? 0.15 : 0)
            .overlay { if let url, let image = art[url] { Image(nsImage: image).resizable().aspectRatio(contentMode: .fill) } }
            .clipShape(circle ? AnyShape(Circle()) : AnyShape(RoundedRectangle(cornerRadius: radius, style: .continuous)))
    }
}

private struct Reveal: ViewModifier {
    let s: Double
    let at: Double
    let length: Double
    let reduced: Bool
    func body(content: Content) -> some View {
        let a = reduced ? RoundupEase.clamp((s - at) / T.roundupRevealReduced) : RoundupEase.out((s - at) / length)
        content.opacity(a).offset(y: reduced ? 0 : (1 - a) * T.roundupRise)
    }
}

private struct Arrive: ViewModifier {
    let s: Double
    let at: Double
    let reduced: Bool
    func body(content: Content) -> some View {
        let a = reduced ? RoundupEase.clamp((s - at) / T.roundupRevealReduced) : RoundupEase.out((s - at) / T.roundupArrive)
        content
            .scaleEffect(reduced ? 1 : T.roundupArriveScale + (1 - T.roundupArriveScale) * a)
            .offset(y: reduced ? 0 : (1 - a) * T.roundupArriveRise)
            .opacity(a)
    }
}

private struct TitleGlow: ViewModifier {
    let s: Double
    let at: Double
    let reduced: Bool
    @Environment(\.roundupInks) private var given
    private var inks: RoundupInks { given ?? .plain }
    @Environment(\.motionLive) private var live
    @ViewBuilder func body(content: Content) -> some View {
        let d = s - at
        if reduced || !RoundupFlicker.warming(d) {
            content
        } else {
            TimelineView(.animation(minimumInterval: 1.0 / 30, paused: !live)) { ctx in
                let level = RoundupFlicker.warmUp(d, ctx.date.timeIntervalSinceReferenceDate + 1.7)
                let glow = T.roundupGlow
                content.compositingGroup()
                    .shadow(color: inks.display.opacity(glow[0].strength * level).color, radius: glow[0].radius)
                    .shadow(color: inks.display.opacity(glow[1].strength * level).color, radius: glow[1].radius)
            }
        }
    }
}

extension View {
    func roundupReveal(_ s: Double, _ at: Double, _ reduced: Bool, length: Double = T.roundupReveal) -> some View {
        modifier(Reveal(s: s, at: at, length: length, reduced: reduced))
    }
    func roundupArrive(_ s: Double, _ at: Double, _ reduced: Bool) -> some View { modifier(Arrive(s: s, at: at, reduced: reduced)) }
    func roundupGlow(_ s: Double, _ at: Double, _ reduced: Bool) -> some View { modifier(TitleGlow(s: s, at: at, reduced: reduced)) }
}

enum RoundupFlicker {
    private static func hash(_ x: Double) -> Double { let v = sin(x * 127.1 + 311.7) * 43758.5453; return v - v.rounded(.down) }

    static func at(_ t: Double) -> Double {
        var f = 1 - 0.03 * (0.5 + 0.5 * sin(t * 2.3)) * (0.5 + 0.5 * sin(t * 0.71 + 1.3))
        let r = hash((t / 0.11).rounded(.down))
        if r > 0.95 { f *= 0.62 } else if r > 0.88 { f *= 0.82 }
        let window = (t / 3.3).rounded(.down), into = t - window * 3.3
        if hash(window + 17) > 0.66 {
            let d = into - (0.4 + 2.0 * hash(window + 5))
            if (d >= 0 && d < 0.06) || (d >= 0.13 && d < 0.18) { f *= 0.45 }
        }
        return f
    }

    static func warming(_ d: Double) -> Bool { d >= 0 && d < T.roundupGlowWarm + T.roundupGlowFade }

    static func warmUp(_ d: Double, _ t: Double) -> Double {
        guard warming(d) else { return 0 }
        if d < T.roundupGlowWarm { return RoundupEase.clamp(d / 0.15) * at(t) }
        return 1 - RoundupEase.smooth((d - T.roundupGlowWarm) / T.roundupGlowFade)
    }
}

private struct ScanStripes: View {
    var body: some View {
        Canvas { ctx, size in
            var y: CGFloat = 0
            while y < size.height {
                ctx.fill(Path(CGRect(x: 0, y: y, width: size.width, height: 1.2)), with: .color(.white))
                ctx.fill(Path(CGRect(x: 0, y: y + 1.2, width: size.width, height: 1.2)), with: .color(.white.opacity(0.45)))
                y += 2.4
            }
        }
    }
}

struct RoundupTubeMark: View {
    let s: Double
    let reduced: Bool
    @Environment(\.roundupInks) private var given
    private var inks: RoundupInks { given ?? .plain }
    @Environment(\.motionLive) private var live

    var body: some View {
        let side = T.roundupMark
        let trim = reduced ? 1 : RoundupEase.out((s - T.roundupTeaserIn) / (T.roundupResult - T.roundupTeaserIn))
        let d = s - T.roundupTeaserIn
        TimelineView(.animation(minimumInterval: 1.0 / 30, paused: reduced || !live || !RoundupFlicker.warming(d))) { ctx in
            let f = reduced ? 0 : RoundupFlicker.warmUp(d, ctx.date.timeIntervalSinceReferenceDate)
            let color = inks.display.color
            let line = StrokeStyle(lineWidth: T.slide(4), lineJoin: .round)
            let mark = NaviaMarkShape().trim(from: 0, to: trim)
            ZStack {
                ZStack {
                    mark.stroke(color, style: StrokeStyle(lineWidth: T.slide(6), lineJoin: .round)).frame(width: side, height: side).blur(radius: side * 0.045).opacity(0.75)
                    mark.stroke(color, style: StrokeStyle(lineWidth: T.slide(8), lineJoin: .round)).frame(width: side, height: side).blur(radius: side * 0.16).opacity(0.3)
                    mark.stroke(Color(red: 1, green: 0.3, blue: 0.35), style: line).frame(width: side, height: side).blur(radius: 1.5).offset(x: -2).opacity(0.35)
                    mark.stroke(Color(red: 0.3, green: 0.5, blue: 1), style: line).frame(width: side, height: side).blur(radius: 1.5).offset(x: 2).opacity(0.35)
                }
                .frame(width: side * 3, height: side * 3)
                .mask(ScanStripes())
                .mask {
                    ZStack {
                        Rectangle()
                        mark.stroke(.black, style: StrokeStyle(lineWidth: T.slide(4) - 0.5, lineJoin: .round)).frame(width: side, height: side).blendMode(.destinationOut)
                    }
                    .compositingGroup()
                }
                .blendMode(.plusLighter)
                .opacity(f)
                mark.stroke(color, style: line).frame(width: side, height: side)
            }
            .frame(width: side * 3, height: side * 3)
            .frame(width: side, height: side)
        }
        .opacity(RoundupEase.clamp((s - T.roundupTeaserIn) / T.roundupRevealReduced))
        .accessibilityHidden(true)
    }
}

struct RoundupEqualizer: View {
    @Environment(\.motionLive) private var live
    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 12, paused: !live || Motion.shared.reduced)) { ctx in
            let x = ctx.date.timeIntervalSinceReferenceDate
            HStack(alignment: .bottom, spacing: T.px(2)) {
                ForEach(0..<3, id: \.self) { i in
                    Capsule().frame(width: T.px(3), height: T.px(5) + T.px(9) * abs(sin(x * (2.6 + Double(i) * 0.9) + Double(i))))
                }
            }
            .frame(height: T.px(14), alignment: .bottom)
        }
        .accessibilityHidden(true)
    }
}

private struct Teaser: View {
    let text: String
    let s: Double
    let reduced: Bool
    var body: some View {
        RoundupDisplay(text: text, size: T.roundupHead, width: T.roundupWide)
            .opacity(reduced ? 0 : RoundupEase.clamp((s - T.roundupTeaserIn) / 0.5) * (1 - RoundupEase.clamp((s - T.roundupTeaserOut) / 0.4)))
    }
}

struct RoundupRankedRow {
    let title: String
    let sub: String?
    let picture: URL?
    let plays: Int
    let round: Bool
}

private struct RankedList: View {
    let rows: [RoundupRankedRow]
    let art: [URL: NSImage]
    let s: Double
    let reduced: Bool
    @Environment(\.roundupInks) private var given
    private var inks: RoundupInks { given ?? .plain }

    var body: some View {
        let n = rows.count, rowH = T.roundupRow + T.px(6)
        let open = reduced ? 1 : RoundupEase.out((s - RoundupBuild.opens(n)) / T.roundupRankOpen)
        VStack(alignment: .leading, spacing: T.px(14)) {
            ForEach(Array(rows.enumerated()), id: \.offset) { i, x in
                let at = RoundupBuild.rank(i, n)
                HStack(spacing: T.px(22)) {
                    RoundupDisplay(text: fmtInt(i + 1), size: T.roundupRank, fit: false).frame(width: T.px(34))
                        .opacity(RoundupEase.clamp((s - at - (reduced ? 0 : T.roundupStep * 0.8)) / T.roundupRevealReduced))
                    RoundupArt(url: x.picture, art: art, circle: x.round, radius: T.rSM).frame(width: T.roundupRow, height: T.roundupRow)
                        .roundupArrive(s, at, reduced)
                    VStack(alignment: .leading, spacing: T.px(4)) {
                        RoundupDisplay(text: x.title, size: i == 0 ? T.roundupRankLead : T.roundupRowName, width: T.roundupListName, align: .leading)
                            .modifier(TitleGlow(s: i == 0 ? s : -1, at: RoundupBuild.rankLanded(n), reduced: reduced))
                        if let sub = x.sub { RoundupFact(text: sub, dim: true, size: T.roundupFact * 0.8).lineLimit(1) }
                    }
                    .roundupReveal(s, at + (reduced ? 0 : T.roundupStep), reduced, length: T.roundupReveal * 0.8)
                    Spacer(minLength: T.px(10))
                    RoundupFact(text: Ln("{count} play", "{count} plays", RoundupBuild.count(x.plays, s, at + T.roundupStep, T.roundupCount * 0.7, reduced)),
                                dim: true, size: T.roundupFact * 0.9)
                        .monospacedDigit().fixedSize()
                        .roundupReveal(s, at + T.roundupStep, reduced, length: T.roundupReveal * 0.8)
                }
                .frame(height: i == 0 ? rowH * open : rowH, alignment: .center)
                .zIndex(i == 0 ? 1 : 0)
            }
        }
        .frame(width: T.roundupMaxW)
    }
}

// MARK: the slides

struct RoundupSlideView: View {
    let card: RoundupCard
    let story: RoundupStory
    let s: Double
    let reduced: Bool
    @Environment(\.roundupInks) private var given
    private var inks: RoundupInks { given ?? .plain }

    private var r: Roundup { story.roundup }
    private var art: [URL: NSImage] { story.art }

    var body: some View {
        Group {
            switch card {
            case .intro: intro
            case .minutes: minutes
            case .topArtist: topArtist
            case .topArtists: ranked(L("Your top artists"), r.topArtists.map { RoundupRankedRow(title: $0.item.name, sub: nil, picture: $0.item.photoURL, plays: $0.plays, round: true) })
            case .topSong: topSong
            case .topSongs: ranked(L("Your top songs"), r.topSongs.map { RoundupRankedRow(title: $0.item.title, sub: $0.item.artist, picture: $0.item.artworkURL, plays: $0.plays, round: false) })
            case .topAlbum: topAlbum
            case .topAlbums: ranked(L("Your top albums"), r.topAlbums.map { RoundupRankedRow(title: $0.item.name, sub: $0.item.artist, picture: $0.item.artworkURL, plays: $0.plays, round: false) })
            case .months: months
            case .biggestDay: biggestDay
            case .genres: genres
            case .newArtists: newArtists
            case .bookends: bookends
            case .streak: streak
            case .laps: laps
            case .summary: EmptyView()
            case .landed: landed
            }
        }
        .frame(width: T.roundupSlide.width, height: T.roundupSlide.height)
    }

    private func at(_ step: Double) -> Double { RoundupBuild.at(step) }

    private var intro: some View {
        let name = story.listener.flatMap { $0.isEmpty ? nil : $0 }
        return VStack(spacing: T.px(22)) {
            RoundupTubeMark(s: s, reduced: reduced)
            RoundupDisplay(text: name.map { L("Strap in, {name}", ["name": $0]) } ?? L("Strap in"), size: T.roundupHero, width: T.roundupWide)
                .roundupReveal(s, T.roundupTeaserIn + T.roundupStep * 1.7, reduced, length: T.roundupReveal * 1.5)
            RoundupDisplay(text: r.title, size: T.roundupLeadLine, opacity: 0.85).roundupReveal(s, at(-0.5), reduced)
        }
    }

    private var minutes: some View {
        ZStack {
            Teaser(text: L("Logging your flight time…"), s: s, reduced: reduced)
            VStack(spacing: T.px(10)) {
                RoundupDisplay(text: L("You kept the music going"), size: T.roundupLeadLine).roundupReveal(s, at(-0.3), reduced)
                RoundupDisplay(text: fmtInt(RoundupBuild.count(r.minutes, s, at(0), T.roundupCountLong, reduced)), size: T.roundupNumber, fit: false)
                    .monospacedDigit().opacity(RoundupEase.clamp((s - at(0)) / 0.2))
                RoundupDisplay(text: Ln("minute listened", "minutes listened", r.minutes), size: T.roundupNumberLabel).roundupReveal(s, at(4), reduced)
                if r.songs > 1 && r.artists > 1 {
                    RoundupFact(text: L("{plays} plays of {songs} songs by {artists} artists.", ["plays": fmtInt(RoundupBuild.count(r.plays, s, at(4.7), T.roundupCount, reduced)),
                                                                                              "songs": fmtInt(r.songs), "artists": fmtInt(r.artists)]))
                        .monospacedDigit().padding(.top, T.px(26)).roundupReveal(s, at(4.7), reduced)
                }
            }
        }
    }

    @ViewBuilder private var topArtist: some View {
        if let a = r.topArtists.first {
            ZStack {
                Teaser(text: L("Scanning for your top artist…"), s: s, reduced: reduced)
                HStack(spacing: T.roundupGap) {
                    RoundupArt(url: a.item.photoURL, art: art, circle: true).frame(width: T.roundupArt, height: T.roundupArt).roundupArrive(s, at(0), reduced)
                    VStack(alignment: .leading, spacing: T.px(14)) {
                        RoundupDisplay(text: L("#1 artist"), size: T.roundupLeadLine, align: .leading).roundupReveal(s, at(1), reduced)
                        RoundupDisplay(text: a.item.name, size: T.roundupName, width: T.roundupColumn, align: .leading)
                            .roundupGlow(s, at(2), reduced).roundupReveal(s, at(2), reduced, length: T.roundupReveal * 1.3)
                        HStack(alignment: .top, spacing: T.px(44)) {
                            RoundupStat(label: L("Plays"), value: fmtInt(RoundupBuild.count(a.plays, s, at(3), T.roundupCount, reduced)))
                            if a.minutes > 0 { RoundupStat(label: L("Minutes"), value: fmtInt(RoundupBuild.count(a.minutes, s, at(3.3), T.roundupCount, reduced))) }
                            RoundupStat(label: L("Of All Your Plays"), value: L("{percent}%", ["percent": fmtInt(RoundupBuild.count(Int((Double(a.plays) / Double(max(1, r.plays)) * 100).rounded()), s, at(3.6), T.roundupCount, reduced))]))
                        }
                        .padding(.top, T.px(12)).roundupReveal(s, at(3), reduced)
                    }
                    .frame(width: T.roundupColumn, alignment: .leading)
                }
            }
        }
    }

    @ViewBuilder private var topSong: some View {
        if let x = r.topSongs.first {
            ZStack {
                Teaser(text: L("Tracing your song of the year…"), s: s, reduced: reduced)
                HStack(spacing: T.roundupGap) {
                    RoundupArt(url: x.item.artworkURL, art: art, radius: T.rMD).frame(width: T.roundupArt, height: T.roundupArt).roundupArrive(s, at(0), reduced)
                    VStack(alignment: .leading, spacing: T.px(6)) {
                        RoundupDisplay(text: L("#1 song"), size: T.roundupLeadLine, align: .leading).roundupReveal(s, at(1), reduced)
                        RoundupDisplay(text: x.item.title, size: T.roundupName, width: T.roundupColumn, align: .leading)
                            .roundupGlow(s, at(2), reduced).roundupReveal(s, at(2), reduced, length: T.roundupReveal * 1.3)
                        RoundupDisplay(text: x.item.artist, size: T.roundupLeadLine, width: T.roundupColumn, align: .leading, opacity: 0.85).roundupReveal(s, at(2.6), reduced)
                        RoundupFact(text: Ln("{count} play all year.", "{count} plays all year.", RoundupBuild.count(x.plays, s, at(3.5), T.roundupCount, reduced)))
                            .monospacedDigit().padding(.top, T.px(24)).roundupReveal(s, at(3.5), reduced)
                    }
                    .frame(width: T.roundupColumn, alignment: .leading)
                }
            }
        }
    }

    @ViewBuilder private var topAlbum: some View {
        if let a = r.topAlbums.first {
            let fan = RoundupBuild.pictureLanded + T.roundupStep
            let spread = reduced ? 1 : RoundupEase.out((s - fan) / T.roundupArrive)
            ZStack {
                Teaser(text: L("Locating the album you lived in…"), s: s, reduced: reduced)
                HStack(spacing: T.roundupGap) {
                    ZStack {
                        ForEach(Array(r.topAlbums.dropFirst().prefix(2).enumerated()), id: \.offset) { i, al in
                            let side: CGFloat = i == 0 ? -1 : 1
                            RoundupArt(url: al.item.artworkURL, art: art, radius: T.rMD).frame(width: T.roundupFanArt, height: T.roundupFanArt)
                                .rotationEffect(.degrees(10 * side))
                                .offset(x: side * T.roundupFanArt * 0.4 * spread)
                                .opacity(0.55 * RoundupEase.clamp((s - fan) / T.roundupRevealReduced))
                        }
                        RoundupArt(url: a.item.artworkURL, art: art, radius: T.rMD).frame(width: T.roundupArt, height: T.roundupArt).roundupArrive(s, at(0), reduced)
                    }
                    .frame(width: T.roundupArt + T.roundupFanArt * 0.5)
                    VStack(alignment: .leading, spacing: T.px(10)) {
                        RoundupDisplay(text: L("The album you lived in"), size: T.roundupLeadLine, align: .leading).roundupReveal(s, at(1), reduced)
                        RoundupDisplay(text: a.item.name, size: T.roundupHero, width: T.roundupColumn, align: .leading)
                            .roundupGlow(s, at(2), reduced).roundupReveal(s, at(2), reduced, length: T.roundupReveal * 1.3)
                        RoundupFact(text: L("{artist} · {plays} plays", ["artist": a.item.artist, "plays": fmtInt(RoundupBuild.count(a.plays, s, at(3), T.roundupCount, reduced))]))
                            .monospacedDigit().roundupReveal(s, at(3), reduced)
                    }
                    .frame(width: T.roundupColumn, alignment: .leading)
                }
            }
        }
    }

    private func ranked(_ title: String, _ rows: [RoundupRankedRow]) -> some View {
        VStack(spacing: T.px(26)) {
            RoundupDisplay(text: title, size: T.roundupHead).roundupReveal(s, T.roundupTeaserIn, reduced)
            RankedList(rows: rows, art: art, s: s, reduced: reduced)
        }
    }

    private var months: some View {
        let tile = T.roundupMonthArt, gap = T.slide(22)
        return VStack(alignment: .leading, spacing: T.px(22)) {
            RoundupDisplay(text: L("Month by month"), size: T.roundupHead, align: .leading).roundupReveal(s, T.roundupTeaserIn, reduced)
            // a plain grid: a lazy one draws nothing in a picture.
            Grid(alignment: .leading, horizontalSpacing: gap, verticalSpacing: T.slide(18)) {
                ForEach(Array(stride(from: 0, to: r.months.count, by: 4)), id: \.self) { start in
                    GridRow {
                        ForEach(start..<min(start + 4, r.months.count), id: \.self) { i in
                            let m = r.months[i], t = T.roundupMonthFirst + Double(i) * T.roundupMonthGap
                            VStack(alignment: .leading, spacing: T.px(6)) {
                                RoundupArt(url: m.artist.photoURL, art: art, radius: T.rSM).frame(width: tile.width, height: tile.height).roundupArrive(s, t, reduced)
                                Group {
                                    RoundupFact(text: monthName(m.month), dim: true, size: T.textSM)
                                    RoundupDisplay(text: m.artist.name, size: T.roundupSmallName, width: tile.width, align: .leading)
                                }
                                .roundupReveal(s, t + T.roundupStep, reduced, length: T.roundupReveal * 0.7)
                            }
                        }
                    }
                }
            }
        }
        .frame(width: 4 * tile.width + 3 * gap, alignment: .leading)
    }

    @ViewBuilder private var biggestDay: some View {
        if let d = r.biggestDay {
            VStack(alignment: .leading, spacing: T.px(10)) {
                RoundupDisplay(text: L("Your biggest day"), size: T.roundupLeadLine, align: .leading).roundupReveal(s, T.roundupTeaserIn, reduced)
                RoundupDisplay(text: dayAndMonth(day: d.day), size: T.roundupNumber, width: T.roundupWide * 0.9, align: .leading)
                    .roundupGlow(s, at(-1.8), reduced).roundupReveal(s, at(-1.8), reduced, length: T.roundupReveal * 1.5)
                RoundupFact(text: d.minutes > 0
                                ? L("{plays} plays, {minutes} minutes of music.", ["plays": fmtInt(RoundupBuild.count(d.plays, s, at(-0.5), T.roundupCount, reduced)),
                                                                                   "minutes": fmtInt(RoundupBuild.count(d.minutes, s, at(-0.5), T.roundupCount, reduced))])
                                : Ln("{count} play", "{count} plays", RoundupBuild.count(d.plays, s, at(-0.5), T.roundupCount, reduced)))
                    .monospacedDigit().roundupReveal(s, at(-0.5), reduced)
                HStack(spacing: T.px(22)) {
                    RoundupArt(url: d.song.artworkURL, art: art, radius: T.rSM).frame(width: T.roundupDayArt, height: T.roundupDayArt).roundupArrive(s, at(1.2), reduced)
                    VStack(alignment: .leading, spacing: T.px(4)) {
                        RoundupFact(text: L("On repeat that day"), dim: true, size: T.textMD)
                        RoundupDisplay(text: d.song.title, size: T.roundupRank, width: T.roundupColumn, align: .leading)
                        RoundupFact(text: Ln("{artist} · {count} time", "{artist} · {count} times", d.songPlays, ["artist": d.song.artist]), dim: true, size: T.roundupFact * 0.8).lineLimit(1)
                    }
                    .roundupReveal(s, at(2.2), reduced)
                }
                .padding(.top, T.px(26))
            }
            .frame(width: T.roundupMaxW + T.slide(160), alignment: .leading)
        }
    }

    @ViewBuilder private var genres: some View {
        if let top = r.genres.first {
            let list = Array(r.genres.prefix(T.roundupRunnersUp + 1))
            let n = list.count
            let at = { (i: Int) in T.roundupRankFirst + Double(n - 1 - i) * T.roundupRankGap + (i == 0 ? T.roundupStep : 0) }
            let line = { (i: Int) -> Double in RoundupEase.clamp((s - (i < 0 ? T.roundupTeaserIn : at(i))) / T.roundupRevealReduced) }
            HStack(alignment: .center, spacing: T.slide(80)) {
                VStack(alignment: .leading, spacing: T.px(16)) {
                    RoundupDisplay(text: L("Your top\ngenres"), size: T.roundupGenreTitle, width: T.slide(380), align: .leading).roundupReveal(s, T.roundupTeaserIn, reduced)
                    RoundupFact(text: L("{genre} made up {percent}% of your plays.", ["genre": top.name, "percent": fmtInt(RoundupBuild.count(Int((top.share * 100).rounded()), s, at(0) + T.roundupStep, T.roundupCount, reduced))]))
                        .monospacedDigit().roundupReveal(s, at(0) + T.roundupStep, reduced)
                }
                .frame(width: T.slide(400), alignment: .leading)
                VStack(spacing: 0) {
                    ForEach(Array(list.enumerated()), id: \.offset) { i, g in
                        VStack(spacing: 0) {
                            Rectangle().fill(inks.dim.opacity(T.roundupRule).color).frame(height: 1)
                            HStack(alignment: .center, spacing: T.px(22)) {
                                RoundupFact(text: fmtInt(i + 1), dim: true, size: T.roundupLead).frame(width: T.px(26))
                                RoundupDisplay(text: g.name, size: i == 0 ? T.roundupHead : T.roundupRank, width: T.roundupListName, align: .leading)
                                    .modifier(TitleGlow(s: i == 0 ? s : -1, at: at(0) + T.roundupStep / 2, reduced: reduced))
                                Spacer()
                                if i == 0 {
                                    RoundupEqualizer().scaleEffect(T.roundupGenreBars).foregroundStyle(inks.display.color)
                                } else {
                                    RoundupFact(text: L("{percent}%", ["percent": fmtInt(RoundupBuild.count(Int((g.share * 100).rounded()), s, at(i), T.roundupCount * 0.7, reduced))]), dim: true)
                                        .monospacedDigit()
                                }
                            }
                            .padding(.vertical, T.px(i == 0 ? 22 : 16))
                        }
                        .roundupReveal(s, at(i), reduced, length: i == 0 ? T.roundupReveal * 1.5 : T.roundupReveal * 0.8)
                    }
                    Rectangle().fill(inks.dim.opacity(T.roundupRule).color).frame(height: 1).opacity(line(-1))
                }
                .frame(width: T.slide(560))
            }
        }
    }

    private var newArtists: some View {
        VStack(spacing: T.px(10)) {
            RoundupDisplay(text: L("New to you this year"), size: T.roundupLeadLine).roundupReveal(s, T.roundupTeaserIn, reduced)
            RoundupDisplay(text: fmtInt(RoundupBuild.count(r.newArtists, s, at(-1.4), T.roundupCountLong * 0.75, reduced)), size: T.roundupNumber, fit: false)
                .monospacedDigit().opacity(RoundupEase.clamp((s - at(-1.4)) / 0.2))
            RoundupDisplay(text: Ln("artist you played for the first time", "artists you played for the first time", r.newArtists), size: T.roundupLeadLine).roundupReveal(s, at(0.5), reduced)
            HStack(alignment: .top, spacing: T.slide(60)) {
                ForEach(Array(r.topNewArtists.prefix(3).enumerated()), id: \.offset) { i, a in
                    let t = at(1.5) + Double(i) * T.roundupStep * 0.75
                    VStack(spacing: T.px(8)) {
                        RoundupArt(url: a.item.photoURL, art: art, circle: true).frame(width: T.roundupFaceArt, height: T.roundupFaceArt).roundupArrive(s, t, reduced)
                        Group {
                            RoundupDisplay(text: a.item.name, size: T.roundupSmallName, width: T.roundupFaceArt * 1.6)
                            RoundupFact(text: Ln("{count} play", "{count} plays", a.plays), dim: true, size: T.textSM)
                        }
                        .roundupReveal(s, t + T.roundupStep, reduced, length: T.roundupReveal * 0.7)
                    }
                }
            }
            .padding(.top, T.px(24))
        }
    }

    private var bookends: some View {
        VStack(alignment: .leading, spacing: T.px(40)) {
            if let first = r.first { play(L("You started the year with"), first, at: T.roundupTeaserIn) }
            if let last = r.last { play(r.complete ? L("And ended it with") : L("And most recently"), last, at: at(0)) }
        }
        .frame(width: T.roundupMaxW + T.slide(200), alignment: .leading)
    }

    private func play(_ heading: String, _ p: Roundup.Play, at: Double) -> some View {
        VStack(alignment: .leading, spacing: T.px(12)) {
            RoundupDisplay(text: heading, size: T.roundupLeadLine, align: .leading).roundupReveal(s, at, reduced)
            HStack(spacing: T.px(28)) {
                RoundupArt(url: p.song.artworkURL, art: art, radius: T.rSM).frame(width: T.roundupPlayArt, height: T.roundupPlayArt).roundupArrive(s, at + T.roundupStep * 0.7, reduced)
                VStack(alignment: .leading, spacing: T.px(6)) {
                    RoundupDisplay(text: p.song.title, size: T.roundupHead, width: T.slide(720), align: .leading)
                    RoundupFact(text: p.song.artist).lineLimit(1)
                    RoundupFact(text: roundupMoment(p.at), dim: true, size: T.textMD)
                }
                .roundupReveal(s, at + T.roundupStep * 1.8, reduced)
            }
        }
    }

    private var streak: some View {
        let st = r.streak
        let start = at(-1.3)
        return VStack(alignment: .leading, spacing: T.px(10)) {
            RoundupDisplay(text: L("Your longest streak"), size: T.roundupLeadLine, align: .leading).roundupReveal(s, T.roundupTeaserIn, reduced)
            RoundupDisplay(text: Ln("{count} day", "{count} days", RoundupBuild.count(st.days, s, start, T.roundupCountLong * 0.8, reduced)), size: T.roundupNumber, align: .leading, fit: false)
                .monospacedDigit().roundupGlow(s, at(0.7), reduced).opacity(RoundupEase.clamp((s - start) / 0.2))
            RoundupFact(text: L("You listened every day from {from} to {to}.", ["from": dayAndMonth(day: st.from), "to": dayAndMonth(day: st.to)])).roundupReveal(s, at(1.5), reduced)
            RoundupFact(text: Ln("{count} play along the way.", "{count} plays along the way.", RoundupBuild.count(st.plays, s, at(2), T.roundupCount, reduced)))
                .monospacedDigit().roundupReveal(s, at(2), reduced)
            RoundupFact(text: Ln("In all, you played music on {count} day this year.", "In all, you played music on {count} days this year.", r.activeDays))
                .padding(.top, T.px(10)).roundupReveal(s, at(3.5), reduced)
        }
        .frame(width: T.roundupMaxW + T.slide(160), alignment: .leading)
    }

    private var laps: some View {
        VStack(spacing: T.px(12)) {
            LapsArt(s: s, reduced: reduced).frame(height: T.roundupLapsArt * 0.7)
            RoundupDisplay(text: L("While you listened, the ISS circled Earth"), size: T.roundupLeadLine, width: T.roundupWide).roundupReveal(s, at(-0.8), reduced)
            RoundupDisplay(text: Ln("{count} time", "{count} times", RoundupBuild.count(r.laps, s, at(0), T.roundupCountLong * 0.8, reduced)), size: T.roundupNumber, fit: false)
                .monospacedDigit().opacity(RoundupEase.clamp((s - at(0)) / 0.2))
            RoundupFact(text: L("{minutes} minutes, about {orbit} minutes a lap.", ["minutes": fmtInt(r.minutes),
                                                                                    "orbit": T.roundupIssOrbit.formatted(.number.precision(.fractionLength(1)).locale(Locale(identifier: currentLanguage())))]))
                .roundupReveal(s, at(3.5), reduced)
        }
    }

    private var landed: some View {
        VStack(spacing: T.px(22)) {
            RoundupTubeMark(s: s, reduced: reduced)
            RoundupDisplay(text: L("See you next orbit"), size: T.roundupHero, width: T.roundupWide)
                .roundupReveal(s, T.roundupTeaserIn + T.roundupStep * 1.4, reduced, length: T.roundupReveal * 1.5)
            RoundupFact(text: r.minutes > 0
                            ? L("{minutes} minutes, {plays} plays, {artists} artists.", ["minutes": fmtInt(r.minutes), "plays": fmtInt(r.plays), "artists": fmtInt(r.artists)])
                            : L("{plays} plays of {songs} songs by {artists} artists.", ["plays": fmtInt(r.plays), "songs": fmtInt(r.songs), "artists": fmtInt(r.artists)]))
                .roundupReveal(s, at(-0.5), reduced)
        }
    }
}

@MainActor private enum RoundupDates {
    private static var language = ""
    private static var moment = DateFormatter()
    private static var months: [String] = []

    static func formatter() -> DateFormatter {
        let now = currentLanguage()
        if now != language {
            language = now
            moment = DateFormatter()
            moment.locale = Locale(identifier: now)
            moment.setLocalizedDateFormatFromTemplate("MMMMdjmm")
            months = moment.standaloneMonthSymbols ?? []
        }
        return moment
    }

    static func month(_ month: Int) -> String {
        _ = formatter()
        return months.indices.contains(month - 1) ? months[month - 1] : String(month)
    }
}

@MainActor func roundupMoment(_ date: Date) -> String {
    RoundupDates.formatter().string(from: date)
}

@MainActor private func monthName(_ month: Int) -> String {
    RoundupDates.month(month)
}
