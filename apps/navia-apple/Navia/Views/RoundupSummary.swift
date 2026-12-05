import AppKit
import SwiftUI

// MARK: display text

struct FitText: View {
    let text: String
    let size: CGFloat
    let weight: Font.Weight
    let tracking: CGFloat
    let width: CGFloat
    var lines = 1
    var compressed = false
    @Environment(\.multilineTextAlignment) private var alignment

    private var nsWeight: NSFont.Weight {
        switch weight {
        case .heavy: .heavy
        case .bold: .bold
        case .semibold: .semibold
        default: .regular
        }
    }

    var body: some View {
        let shown = text + "\u{200A}"
        let font = compressed ? NSFont.systemFont(ofSize: size, weight: nsWeight, width: .compressed) : NSFont.systemFont(ofSize: size, weight: nsWeight)
        let w = (shown as NSString).size(withAttributes: [.font: font, .kern: tracking * size]).width
        let room = width * (lines > 1 ? CGFloat(lines) * 0.85 : 1)
        let scale = min(1, max(T.roundupFitMin, room / max(w, 1)))
        Text(shown)
            .font(compressed ? .system(size: size * scale, weight: weight).width(.compressed) : .system(size: size * scale, weight: weight))
            .tracking(tracking * size * scale)
            .lineLimit(lines)
            .fixedSize(horizontal: lines == 1, vertical: true)
            .frame(maxWidth: lines == 1 ? nil : min(width, w * scale), alignment: alignment == .center ? .center : .leading)
    }
}

// MARK: the laps card's art

struct LapsArt: View {
    let s: Double
    let reduced: Bool
    @Environment(\.roundupInks) private var given
    private var inks: RoundupInks { given ?? .plain }

    var body: some View {
        let side = T.roundupLapsArt
        ZStack {
            Image("RoundupGlobe").renderingMode(.template).resizable().interpolation(.high)
                .frame(width: side * T.roundupLapsGlobe, height: side * T.roundupLapsGlobe)
                .roundupGlow(s, T.roundupTeaserIn, reduced)
                .opacity(RoundupEase.clamp((s - T.roundupTeaserIn) / T.roundupReveal))
            Image("RoundupSatellite").renderingMode(.template).resizable().interpolation(.high)
                .frame(width: side * T.roundupLapsStation, height: side * T.roundupLapsStation)
                .roundupArrive(s, T.roundupTeaserIn + T.roundupStep, reduced)
                .offset(x: side * T.roundupLapsStationAt.x, y: side * T.roundupLapsStationAt.y)
        }
        .foregroundStyle(inks.display.color)
        .frame(width: side, height: side)
        .accessibilityHidden(true)
    }
}

// MARK: the summary picture

@MainActor struct SummaryLines {
    let first: (title: String, names: [String])
    let second: (title: String, names: [String])
    let genre: String
    let title: String
    let picture: URL?
    let caption: String
    let covers: [URL?]

    init(story: RoundupStory) {
        let r = story.roundup
        let artists = (L("Top Artists"), r.topArtists.prefix(5).map(\.item.name))
        let songs = (L("Top Songs"), r.topSongs.prefix(5).map(\.item.title))
        let albumList = (L("Top Albums"), r.topAlbums.prefix(5).map(\.item.name))
        let chosen: [(String, [String])] = switch story.lists {
        case .artistsSongs: [artists, songs]
        case .artistsAlbums: [artists, albumList]
        case .songsAlbums: [songs, albumList]
        }
        let filled = (chosen + [artists, songs, albumList]).filter { !$0.1.isEmpty }
        var pair: [(String, [String])] = []
        for list in filled where !pair.contains(where: { $0.0 == list.0 }) && pair.count < 2 { pair.append(list) }
        first = pair.first ?? artists
        second = pair.count > 1 ? pair[1] : (String(), [])
        genre = r.genres.first?.name ?? ""
        title = story.title
        let albums = r.topAlbums.map(\.item.artworkURL)
        let photos = r.topArtists.map { $0.item.photoURL ?? albums.first ?? nil }
        covers = Array((story.source == .artist && !photos.isEmpty ? photos : albums).prefix(4))
        picture = covers.first ?? nil
        caption = story.source == .artist && !photos.isEmpty ? (r.topArtists.first?.item.name ?? "") : (r.topAlbums.first?.item.name ?? "")
    }
}

struct SummaryFace: View {
    let story: RoundupStory

    private var lines: SummaryLines { SummaryLines(story: story) }
    private var style: RoundupStyle { story.style }
    private var light: Bool { style == .light }
    private var ink: Color { light ? T.roundupFaceInk.color : .white }
    private var size: CGSize { T.roundupExportPoints }

    private var colors: [RGBA] {
        if style == .color, let own = PictureColors.field(lines.picture, story.art) { return own }
        let hue = lines.picture.flatMap { url in story.art[url].flatMap { PictureColors.clusters(url, $0).max { OKLCH.from($0.color).c < OKLCH.from($1.color).c } } }
        return flowColors(hue: hue.map { warmed(OKLCH.from($0.color).h * 180 / .pi) } ?? RoundupCard.summary.hue(accent: story.accent))
    }

    private var rankInk: Color {
        switch style {
        case .light: colors[4].color
        case .color: (PictureColors.accent(lines.picture, story.art, l: 0.84) ?? RGBA(1, 1, 1, 0.6)).color
        case .dark: .white.opacity(0.6)
        }
    }

    var body: some View {
        Group {
            if story.look == .poster { poster } else {
                ZStack(alignment: .top) {
                    switch style {
                    case .color: StillField(colors: colors, shaded: false)
                    case .light, .dark:
                        (light ? T.roundupFaceLight : T.roundupFaceDark).color
                        StillField(colors: colors)
                            .frame(height: T.roundupFaceHeroTop + T.roundupFaceHeroH + T.roundupFaceEdge)
                            .mask(LinearGradient(stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.62), .init(color: .clear, location: 1)],
                                                 startPoint: .top, endPoint: .bottom))
                            .opacity(story.look == .fade ? 0 : 1)
                    }
                    column
                }
            }
        }
        .frame(width: size.width, height: size.height)
        .clipped()
        .environment(\.colorScheme, light || story.look == .poster && style != .dark ? .light : .dark)
    }

    private var ground: Color {
        switch style {
        case .color: colors[0].color
        case .light: T.roundupFaceLight.color
        case .dark: T.roundupFaceDark.color
        }
    }

    private var column: some View {
        let edge = T.roundupFaceEdge
        return VStack(spacing: 0) {
            SummaryHero(look: story.look, lines: lines, art: story.art, ground: ground, light: light,
                        w: size.width - edge * 2, h: T.roundupFaceHeroH, out: (edge, T.roundupFaceHeroTop))
                .padding(.top, T.roundupFaceHeroTop)
            numbers.padding(.top, 60)
            Spacer(minLength: 0)
            foot
        }
        .padding(.horizontal, edge)
        .padding(.bottom, edge - 8)
    }

    private var numbers: some View {
        VStack(alignment: .leading, spacing: 44) {
            HStack(alignment: .top, spacing: 36) {
                list(lines.first.title, lines.first.names)
                if !lines.second.names.isEmpty { list(lines.second.title, lines.second.names) }
            }
            HStack(alignment: .top, spacing: 36) {
                if story.roundup.minutes > 0 { stat(L("Minutes Listened"), fmtInt(story.roundup.minutes)) }
                if !lines.genre.isEmpty { stat(L("Top Genre"), lines.genre) }
            }
        }
        .foregroundStyle(ink)
    }

    private func label(_ s: String) -> some View {
        Text(s).font(.navia(T.roundupFaceLabel, .semibold)).opacity(light ? 0.6 : style == .color ? 0.85 : 0.72).lineLimit(1)
    }

    private func list(_ title: String, _ names: [String]) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            label(title).padding(.bottom, 4)
            ForEach(Array(names.enumerated()), id: \.offset) { i, name in
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text(fmtInt(i + 1)).font(.navia(T.roundupFaceRow, .heavy).monospacedDigit()).foregroundStyle(rankInk).fixedSize()
                    Text(name).font(.navia(T.roundupFaceRow, .bold)).lineLimit(1).truncationMode(.tail)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func stat(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            label(title)
            FitText(text: value, size: T.roundupFaceStat, weight: .heavy, tracking: 0, width: (size.width - T.roundupFaceEdge * 2 - 36) / 2)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var foot: some View {
        HStack(spacing: 24) {
            NaviaLockup(mark: T.roundupFaceMark, color: light ? T.roundupFaceInk : RGBA(1, 1, 1))
            Spacer(minLength: 0)
            Text(lines.title).font(.navia(T.roundupFaceFoot, .semibold)).foregroundStyle(ink.opacity(0.9)).lineLimit(1).truncationMode(.tail)
        }
    }

    private var poster: some View {
        let dark = style == .dark
        let paper = dark ? T.roundupPosterNight : style == .color ? colors[0].mixed(with: RGBA(1, 1, 1), amount: 0.7) : T.roundupPosterPaper
        let posterInk = dark ? RGBA(1, 1, 1) : T.roundupFaceInk
        let edge = T.roundupPosterEdge
        let side = size.width - edge * 2
        let heading = story.posterHead == .roundup ? lines.title : lines.caption
        let tall = { (s: CGFloat, w: Font.Weight) in Font.system(size: s, weight: w).width(.compressed) }
        let set = Self.posterLines(heading.uppercased(), width: side - (story.posterHead == .picture ? 70 : 0))
        return VStack(alignment: .leading, spacing: 0) {
            RoundupArt(url: lines.picture, art: story.art).frame(width: side, height: side)
            // set line by line: the condensed face's own line gap is too loose for a poster head.
            VStack(alignment: .leading, spacing: -T.roundupPosterTitle * 0.2) {
                ForEach(Array(set.enumerated()), id: \.offset) { i, line in
                    HStack(alignment: .lastTextBaseline, spacing: 14) {
                        FitText(text: line, size: T.roundupPosterTitle, weight: .bold, tracking: 0, width: side, compressed: true)
                        if story.posterHead == .picture && i == set.count - 1 {
                            Text(String(story.roundup.year)).font(.navia(T.roundupPosterSmall, .medium)).opacity(0.75).fixedSize()
                        }
                    }
                }
            }
            .padding(.top, 30)
            HStack(alignment: .top, spacing: 36) {
                posterList(lines.first.title, lines.first.names, tall)
                if !lines.second.names.isEmpty { posterList(lines.second.title, lines.second.names, tall) }
            }
            .padding(.top, 26)
            HStack(alignment: .top, spacing: 36) {
                if story.roundup.minutes > 0 { posterLine(L("Minutes Listened"), fmtInt(story.roundup.minutes), tall) }
                if !lines.genre.isEmpty { posterLine(L("Top Genre"), lines.genre, tall) }
            }
            .padding(.top, 22)
            Spacer(minLength: 0)
            HStack(spacing: 20) {
                NaviaLockup(mark: T.roundupPosterMark, color: posterInk)
                Spacer(minLength: 0)
                if story.posterHead == .picture { Text(lines.title.uppercased()).font(tall(T.roundupPosterSmall, .semibold)).lineLimit(1).opacity(0.8) }
            }
        }
        .foregroundStyle(posterInk.color)
        .padding(edge)
        .frame(width: size.width, height: size.height, alignment: .topLeading)
        .background(paper.color)
    }

    private static func posterLines(_ text: String, width: CGFloat) -> [String] {
        let font = NSFont.systemFont(ofSize: T.roundupPosterTitle, weight: .bold, width: .compressed)
        let fits = { (t: String) in (t as NSString).size(withAttributes: [.font: font]).width <= width }
        var out: [String] = []
        var line = ""
        for word in text.split(separator: " ").map(String.init) {
            let next = line.isEmpty ? word : line + " " + word
            if fits(next) || line.isEmpty || out.count == 1 { line = next } else { out.append(line); line = word }
        }
        if !line.isEmpty { out.append(line) }
        return out
    }

    private func posterList(_ title: String, _ names: [String], _ tall: @escaping (CGFloat, Font.Weight) -> Font) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title.uppercased()).font(tall(T.roundupPosterSmall, .semibold)).opacity(0.55).padding(.bottom, 4)
            ForEach(Array(names.enumerated()), id: \.offset) { _, name in
                Text(name.uppercased()).font(tall(T.roundupPosterRow, .semibold)).lineLimit(1).truncationMode(.tail)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func posterLine(_ title: String, _ value: String, _ tall: @escaping (CGFloat, Font.Weight) -> Font) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(title.uppercased()).font(tall(T.roundupPosterSmall, .semibold)).opacity(0.55).fixedSize()
            Text(value.uppercased()).font(tall(T.roundupPosterRow, .bold)).lineLimit(1).truncationMode(.tail)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct SummaryHero: View {
    let look: RoundupLook
    let lines: SummaryLines
    let art: [URL: NSImage]
    let ground: Color
    let light: Bool
    let w: CGFloat
    let h: CGFloat
    let out: (x: CGFloat, top: CGFloat)

    private var side: CGFloat { min(w, h) }
    private var shadow: T.Shadow { light ? T.roundupLightShadow : T.roundupArtShadow }

    var body: some View {
        Group {
            switch look {
            case .square:
                RoundupArt(url: lines.picture, art: art, radius: T.roundupFaceArtR).frame(width: side, height: side).shadow(shadow)
            case .tilted:
                RoundupArt(url: lines.picture, art: art, radius: T.roundupFaceArtR).frame(width: side * 0.9, height: side * 0.9).shadow(shadow).rotationEffect(.degrees(-3))
            case .fade:
                let fw = w + out.x * 2
                RoundupArt(url: lines.picture, art: art).frame(width: fw, height: fw)
                    .mask(LinearGradient(stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.5), .init(color: .clear, location: 0.92)],
                                         startPoint: .top, endPoint: .bottom))
                    .frame(width: w, height: h, alignment: .top)
                    .offset(y: -out.top)
            case .disc: disc
            case .mosaic: mosaic
            case .poster: EmptyView()
            }
        }
        .frame(width: w, height: h)
    }

    private var disc: some View {
        let s = side * 0.94
        return ZStack {
            RoundupArt(url: lines.picture, art: art, circle: true)
            ForEach(1...16, id: \.self) { i in
                Circle().stroke(.white.opacity(0.07), lineWidth: 1).frame(width: s * (0.3 + 0.68 * CGFloat(i) / 16))
            }
            Circle().fill(AngularGradient(colors: [.white.opacity(0), .white.opacity(0.16), .white.opacity(0), .white.opacity(0.12), .white.opacity(0)], center: .center))
                .blendMode(.screen)
            Circle().fill(ground).frame(width: s * 0.07).overlay(Circle().stroke(.white.opacity(0.35), lineWidth: 2).frame(width: s * 0.16))
        }
        .frame(width: s, height: s)
        .shadow(shadow)
    }

    private var mosaic: some View {
        let g: CGFloat = 12
        let t = (side - g) / 2
        let cover = { (i: Int) in lines.covers.indices.contains(i) ? lines.covers[i] : lines.picture }
        return VStack(spacing: g) {
            HStack(spacing: g) { tile(cover(0), t); tile(cover(1), t) }
            HStack(spacing: g) { tile(cover(2), t); tile(cover(3), t) }
        }
        .shadow(shadow)
    }

    private func tile(_ url: URL?, _ t: CGFloat) -> some View {
        RoundupArt(url: url, art: art, radius: T.roundupFaceArtR * 0.7).frame(width: t, height: t)
    }
}

// MARK: the summary card in the story

struct SummaryCardView: View {
    let shell: ShellModel
    let story: RoundupStory
    let top: CGFloat

    var body: some View {
        GeometryReader { g in
            let s = max(0.2, (g.size.height - top - T.roundupSummaryBelow) / T.roundupExportPoints.height)
            VStack(spacing: T.px(18)) {
                SummaryFace(story: story)
                    .scaleEffect(s, anchor: .topLeading)
                    .frame(width: T.roundupExportPoints.width * s, height: T.roundupExportPoints.height * s, alignment: .topLeading)
                    .clipShape(RoundedRectangle(cornerRadius: T.rLG, style: .continuous))
                    .shadow(T.roundupArtShadow)
                RoundupToolbar(shell: shell, story: story)
            }
            .frame(maxWidth: .infinity)
            .padding(.top, top)
        }
    }
}

private struct RoundupToolbar: View {
    let shell: ShellModel
    let story: RoundupStory
    @State private var open: Int?

    var body: some View {
        let accent = shell.theme.accent
        GlassGroup {
            tool(0, "circle.lefthalf.filled", L("Style: {name}", ["name": Self.name(story.style)])) {
                SegmentedChoice(look: .glass, value: story.style, options: RoundupStyle.allCases.map { .init(value: $0, label: Self.name($0)) },
                                accent: accent, label: L("Style")) { story.style = $0 }
            }
            tool(1, story.source == .artist ? "person.crop.circle" : "square.stack", story.source == .artist ? L("Top Artist") : L("Top Album")) {
                SegmentedChoice(look: .glass, value: story.source, options: [.init(value: .artist, label: L("Top Artist")), .init(value: .album, label: L("Top Album"))],
                                accent: accent, label: L("Picture")) { story.source = $0 }
            }
            tool(2, "square.grid.2x2", L("Look: {name}", ["name": Self.name(story.look)])) {
                VStack(spacing: T.roundupToolPopGap) {
                    SegmentedChoice(look: .glass, value: story.look, options: RoundupLook.allCases.map { .init(value: $0, label: Self.name($0)) },
                                    accent: accent, label: L("Look")) { story.look = $0 }
                    if story.look == .poster {
                        SegmentedChoice(look: .glass, value: story.posterHead,
                                        options: [.init(value: .roundup, label: L("Roundup Title")), .init(value: .picture, label: L("Picture Name"))],
                                        accent: accent, label: L("Poster Title")) { story.posterHead = $0 }
                    }
                }
            }
            tool(3, "list.bullet", Self.name(story.lists)) {
                SegmentedChoice(look: .glass, value: story.lists, options: RoundupLists.allCases.map { .init(value: $0, label: Self.name($0)) },
                                accent: accent, label: L("Lists")) { story.lists = $0 }
            }
            GlassDivider()
            IconButton(symbol: "square.and.arrow.down", label: L("Save Image…")) { story.setPaused(true); RoundupExport.save(.summary, story: story) }
            IconButton(symbol: "arrow.counterclockwise", label: L("Watch Again")) { story.restart() }
            ActionButton(title: L("Share"), symbol: "square.and.arrow.up", kind: .prominent(tint: accent), small: true) {
                story.setPaused(true)
                RoundupExport.share(RoundupExport.temp([.summary], story: story))
            }
            .padding(.leading, T.roundupToolLead)
        }
        .foregroundStyle(.white)
    }

    private func tool(_ i: Int, _ symbol: String, _ title: String, @ViewBuilder _ content: @escaping () -> some View) -> some View {
        Button { open = open == i ? nil : i } label: {
            HStack(spacing: T.roundupToolGap) {
                Image(systemName: symbol)
                Text(title).font(.navia(T.textSM, .medium)).lineLimit(1)
                Image(systemName: "chevron.down").font(.system(size: T.roundupToolCaret, weight: .semibold)).opacity(0.6)
            }
            .padding(.horizontal, T.roundupToolPad)
            .frame(height: T.iconButtonH)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .popover(isPresented: Binding(get: { open == i }, set: { if !$0 { open = nil } }), arrowEdge: .bottom) {
            content().padding(T.roundupToolPopPad)
        }
    }

    static func name(_ s: RoundupStyle) -> String {
        switch s {
        case .color: L("Color")
        case .light: L("Light")
        case .dark: L("Dark")
        }
    }

    static func name(_ l: RoundupLists) -> String {
        switch l {
        case .artistsSongs: L("Artists & Songs")
        case .artistsAlbums: L("Artists & Albums")
        case .songsAlbums: L("Songs & Albums")
        }
    }

    static func name(_ l: RoundupLook) -> String {
        switch l {
        case .fade: L("Fade")
        case .square: L("Square")
        case .tilted: L("Tilted")
        case .disc: L("Disc")
        case .mosaic: L("Mosaic")
        case .poster: L("Poster")
        }
    }
}
