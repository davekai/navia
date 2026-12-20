import AppKit
import NaviaCoreFFI
import SwiftUI

/// what shows of Apple's art: the files once they're on disk, and what's known before them.
struct AppleArtShown: Equatable {
    /// nil until the files are on disk, the tone standing in meanwhile.
    let art: AppleArtRow?
    let toneHex: String?
    /// the logo's size at its source, for its box before its file is here.
    let logo: CGSize?
    /// `art` is the other motion choice's, shown while this one's is on its way.
    var pending = false
    /// the album has a 3:4 motion cover.
    var tall = false

    static func == (a: AppleArtShown, b: AppleArtShown) -> Bool {
        a.toneHex == b.toneHex && a.logo == b.logo && a.art?.picture?.path == b.art?.picture?.path && a.art?.video?.playlistUrl == b.art?.video?.playlistUrl
            && a.art?.logo?.path == b.art?.logo?.path && a.pending == b.pending && a.tall == b.tall
    }
}

/// asks the core for Apple's art at the size it's shown and hands what shows to `content`. nil shows no art: the
/// switch for its kind off, nothing known, or no art.
struct AppleArtRead<Content: View>: View {
    let shell: ShellModel
    let kind: AppleArtKind
    /// nil asks for nothing.
    let id: String?
    var logo: CGFloat = 0
    /// the album's 3:4 motion cover where there is one (the side player).
    var tall = false
    /// the art's box in points, from the page's sizes, so the first frame already asks at the right size.
    let box: (PageContext) -> CGSize
    /// the artist page's header, nil elsewhere (art shows once it's here).
    var head: ArtistHead? = nil
    /// a banner answering after the page is drawn may come in now: the page is at its top.
    var settles = true
    @ViewBuilder let content: (AppleArtShown?) -> Content
    @State private var choice = Choice()
    /// drawn again as the header moves on.
    @State private var turn = 0
    @Environment(\.pageContext) private var ctx
    @Environment(\.displayScale) private var scale

    /// the box prefetches keep banners on disk at.
    private func remember(_ ask: AppleArt.Ask) {
        if kind == .artist { AppleArt.shared.bannerBox = CGSize(width: ask.width, height: ask.height) }
    }

    private final class Choice {
        /// the last art shown, kept while the other motion choice is on its way, so the art never blanks.
        private var last: (id: String, art: AppleArtRow)?
        private var asked: AppleArt.Ask?

        /// the same art is asked for at another size.
        func resized(to ask: AppleArt.Ask) -> Bool {
            defer { asked = ask }
            return asked.map { $0 != ask && $0.id == ask.id && $0.motion == ask.motion } ?? false
        }

        /// keeps `fresh` as the last art shown, or without it gives the last art shown for `id`.
        func held(_ fresh: AppleArtRow?, id: String?) -> AppleArtRow? {
            if let fresh, let id {
                last = (id, fresh)
                return nil
            }
            return last.flatMap { $0.id == id ? $0.art : nil }
        }
    }

    var body: some View {
        let on = kind == .artist ? shell.artistArt : shell.albumArt
        let core = (shell.library as? CoreLibraryModel)?.core
        let size = box(ctx)
        let ask = on && core != nil && size.width > 0 && size.height > 0 ? id.map { AppleArt.ask(kind, id: $0, size: size, logo: logo, tall: tall, scale: scale) } : nil
        let known = on ? id.flatMap { AppleArt.shared.known(kind, id: $0, tall: tall) } : nil
        let _ = ask.map(remember)
        let fresh = ask.flatMap { AppleArt.shared.shown($0) } ?? known?.art
        let held = choice.held(fresh, id: id)
        let answer = fresh ?? held
        let _ = turn
        let shows: Bool = {
            guard let head else { return on && answer != nil }
            head.choose(id: on ? id : nil, known: known, canAsk: core != nil)
            return head.phase == .banner
        }()
        // a banner that answers after the page is drawn, its files here.
        let late = head?.phase == .today && on && known?.shows == true && fresh != nil
        let logoSize = known.flatMap { $0.logoWidth > 0 ? CGSize(width: CGFloat($0.logoWidth), height: CGFloat($0.logoHeight)) : nil }
            ?? answer?.logo.map { CGSize(width: CGFloat($0.width), height: CGFloat($0.height)) }
        // the anchor keeps the lookup running while the content is empty, as an album page's cover is until its video.
        ZStack(alignment: .topLeading) {
            Color.clear.frame(width: 0, height: 0)
            content(shows ? AppleArtShown(art: answer, toneHex: held?.toneHex ?? known?.toneHex ?? answer?.toneHex, logo: logoSize,
                                          pending: held != nil && ask.map { !AppleArt.shared.answered($0) } == true, tall: known?.tall == true) : nil)
        }
        .task(id: ask) {
            guard let ask, let core else { return }
            // art of another size shows meanwhile, so a resize asks once, at the size it ends on.
            if choice.resized(to: ask), !AppleArt.shared.answered(ask) {
                try? await Task.sleep(for: .seconds(T.appleArtSettle))
                guard !Task.isCancelled else { return }
            }
            await AppleArt.shared.load(ask, core: core)
            // an artist's still is ready for when motion has to stop.
            if ask.motion, kind == .artist { await AppleArt.shared.load(ask.still, core: core) }
        }
        .task(id: head?.phase == .waiting ? id : nil) { await lookUp() }
        .task(id: head?.phase == .waiting ? id : nil) { await waitOut() }
        .onChange(of: late && settles) { _, now in
            guard now, let head, head.phase == .today else { return }
            withAnimation(T.easeOut(T.bannerArrive)) {
                head.phase = .banner
                turn += 1
            }
        }
    }

    /// the lookup of an artist nothing is known of, which lays the page out once it's done.
    private func lookUp() async {
        guard let head, head.phase == .waiting, let id, let core = (shell.library as? CoreLibraryModel)?.core else { return }
        _ = await core.appleArtLookUp(kind: kind, id: id, motion: AppleArt.motionAllowed, tall: tall)
        settle(head, id)
    }

    /// lays the page out after `bannerWait` without an answer.
    private func waitOut() async {
        guard let head, head.phase == .waiting, let id else { return }
        try? await Task.sleep(for: .seconds(max(0, T.bannerWait + head.since.timeIntervalSinceNow)))
        guard !Task.isCancelled else { return }
        settle(head, id)
    }

    private func settle(_ head: ArtistHead, _ id: String) {
        guard head.id == id, head.phase == .waiting else { return }
        head.phase = AppleArt.shared.known(kind, id: id, tall: tall)?.shows == true ? .banner : .today
        turn += 1
    }
}

/// an artist page's header for this visit: chosen on the first frame from what's known in memory. an artist nothing is
/// known of waits up to `bannerWait` while it's looked up, and a banner answering later comes in over `bannerArrive`.
@MainActor final class ArtistHead {
    enum Phase { case waiting, today, banner }
    fileprivate var id: String?
    fileprivate(set) var phase = Phase.today
    /// when the page was first drawn, where the wait counts from.
    fileprivate var since = Date()
    var waiting: Bool { phase == .waiting }

    /// a new artist, or the switch turned off (nil), chooses again.
    fileprivate func choose(id: String?, known: AppleArtKnown?, canAsk: Bool) {
        guard id != self.id || id == nil else { return }
        self.id = id
        since = Date()
        phase = id == nil ? .today : known.map { $0.shows ? .banner : .today } ?? (canAsk ? .waiting : .today)
    }
}

extension PageContext {
    /// the artist banner's width, the page under the dock too, so it holds still while the dock slides.
    var bannerWidth: CGFloat { widths.page + dockUnder }
    /// the header grows with the page, so its title and buttons keep their place over the art.
    var bannerHeight: CGFloat { (bannerWidth * T.appleBannerHeadShare + T.appleBannerHeadBase).rounded() }
    var bannerArtBox: CGSize { CGSize(width: bannerWidth, height: (bannerWidth * T.appleBannerAspect).rounded()) }
}

/// how far an artist page with a banner has scrolled, in the steps the banner needs.
@MainActor @Observable final class BannerScroll {
    /// the art's height, without its stretched foot.
    var height: CGFloat = 0
    /// the title's box in the banner's space, where art drawn as a band ends.
    var title: CGRect = .zero
    static let space = "bannerHead"
    /// 0 until `appleCollapseFrom` of the art has scrolled, 1 from `appleCollapseTo` on, where only the page color is left.
    private(set) var fade: Double = 0
    /// at rest at the page's top, where a late banner may come in.
    private(set) var atTop = true
    /// steps small enough to look smooth, so scrolling past the banner doesn't redraw it every frame.
    private static let steps = 64.0

    func scrolled(to y: CGFloat) {
        #if DEBUG
        BannerProbe.last = self
        #endif
        let atTop = y < 1
        if atTop != self.atTop { self.atTop = atTop }
        guard height > 0 else { return }
        let share = min(1, max(0, (y / height - T.appleCollapseFrom) / (T.appleCollapseTo - T.appleCollapseFrom)))
        let fade = (Double(share) * Self.steps).rounded() / Self.steps
        if fade != self.fade { self.fade = fade }
    }
}

/// an artist page's banner: what shows, how far it has scrolled and the core that plays its video.
struct ArtistBanner: Equatable {
    let shown: AppleArtShown
    let scroll: BannerScroll
    let core: NaviaCore
    var artistID: String?

    static func == (a: ArtistBanner, b: ArtistBanner) -> Bool { a.scroll === b.scroll && a.shown == b.shown }
}

/// the banner behind the page: it scrolls slower than the page, and blurs and fades into the page color on its way. its
/// video holds still while none of it shows. the blur reaches only the art, never the title or the buttons over it. until
/// its picture is decoded the page tone behind it shows, and the picture fades in.
struct AppleBannerArt: View {
    let banner: ArtistBanner
    @State private var loaded: (key: String, picture: BannerImages.Picture?)?
    @State private var held = Held()
    @Environment(\.pageContext) private var ctx
    @Environment(\.pageTone) private var tone
    @Environment(\.pageCovered) private var covered
    @Environment(\.motionLive) private var live
    @Environment(\.displayScale) private var scale

    /// the picture decoded at the pixels it fills on this screen, so a resize or another screen decodes it again.
    private struct Decode: Hashable {
        let path: String
        let pixels: Int
        let display: Int
        var key: String { "\(path)@\(pixels)-\(display)" }
    }

    /// what was last on screen for the artist, kept while the next picture decodes, so the art never blanks and the
    /// video stays over it until its still is there.
    private final class Held {
        var artist: String?
        var picture: BannerImages.Picture?
        var video: AppleMotionVideo?

        func keep(artist: String?, picture: BannerImages.Picture?, video: AppleMotionVideo?, waiting: Bool) {
            if let picture {
                if self.artist != artist { self.video = nil }
                self.artist = artist
                self.picture = picture
            }
            if !waiting || video != nil { self.video = video }
        }
    }

    var body: some View {
        let art = banner.shown.art
        let scroll = banner.scroll
        let source = art?.picture
        let decode = source.map { Decode(path: $0.path, pixels: AppleArtPixels.fill($0, width: ctx.bannerWidth, height: ctx.bannerArtBox.height, scale: scale),
                                         display: ArtworkLoader.shared.displayTurn) }
        let cached = decode.flatMap { BannerImages.shared.picture($0.key) }
        let decoded = cached ?? (loaded?.key == decode?.key ? loaded?.picture : nil)
        let sameArtist = held.artist == banner.artistID
        let picture = decoded ?? (sameArtist ? held.picture : nil)
        // the video is placed as its picture is, so it waits until the picture has been read. meanwhile the one on screen
        // stays: through a resize, and once motion stops, until the still under it can take its place.
        let waiting = banner.shown.pending || !(source == nil || cached != nil || loaded?.key == decode?.key)
        let video: AppleMotionVideo? = waiting ? (sameArtist ? held.video : nil) : AppleArt.motionAllowed ? art?.video : nil
        let _ = held.keep(artist: banner.artistID, picture: decoded, video: video, waiting: waiting)
        let aspect = source.map { CGFloat($0.width) / max(1, CGFloat($0.height)) } ?? 0
        // a band keeps its own edges, so it isn't faded or blurred at the foot.
        let band = picture?.band.flatMap { aspect > 0 && scroll.title.height > 0 ? $0 : nil }
        // a band is placed by the title.
        let artHeight = band != nil ? ctx.bannerHeight : ctx.bannerArtBox.height
        let foot = band == nil ? AppleArtFoot.height(under: artHeight) : 0
        ZStack {
            BannerArtPlace(band: band, aspect: aspect, width: ctx.bannerWidth, title: scroll.title) {
                layers(picture: picture, video: video, height: artHeight, foot: foot)
            }
            // mounted only while it blurs.
            if scroll.fade > 0, scroll.fade < 1 { EdgeBlurView(radius: T.appleCollapseBlur * scroll.fade, band: (0, 0)) }
            if band == nil { AppleArtFoot.Blur(height: artHeight) }
            (tone?.page ?? T.bg).opacity(scroll.fade).color
        }
        .mask {
            if band == nil { AppleArtFoot.Fade() } else { Color.black }
        }
        .frame(width: ctx.bannerWidth, height: artHeight + foot)
        .clipped()
        // it goes on under the sidebar, flipped at its edge. the glass there blurs it, so it needs no blur of its own.
        .background {
            if band == nil {
                ZStack {
                    layers(picture: picture, video: video, height: artHeight, foot: foot)
                    (tone?.page ?? T.bg).opacity(scroll.fade).color
                }
                .mask { AppleArtFoot.Fade() }
                .scaleEffect(x: -1)
                .offset(x: -ctx.bannerWidth)
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
        .visualEffect { content, proxy in
            content.offset(y: max(0, -proxy.frame(in: .scrollView).minY) * T.appleBannerParallax)
        }
        .onChange(of: ctx.bannerArtBox.height, initial: true) { _, height in if scroll.height != height { scroll.height = height } }
        .allowsHitTesting(false)
        .task(id: decode) { await decodePicture(source, decode, framed: art?.still == nil) }
    }

    /// the picture with its stretched foot, and the video over it.
    private func layers(picture: BannerImages.Picture?, video: AppleMotionVideo?, height: CGFloat, foot: CGFloat) -> some View {
        ZStack {
            StretchedFoot(height: height, foot: foot) {
                Color.clear.overlay {
                    if let image = picture?.image {
                        Image(nsImage: image).resizable().interpolation(.high).aspectRatio(contentMode: .fill).transition(.opacity).id(ObjectIdentifier(image))
                    }
                }
                .clipped()
            }
            if let video, let id = banner.artistID {
                MotionVideo(key: "artist:\(id)", video: video, core: banner.core, foot: foot, playing: banner.scroll.fade < 1 && !covered)
            }
        }
    }

    /// decoded off the main thread into `BannerImages` in the screen's color space, with where its art sits inside black
    /// bars when it's a motion frame. the picture on screen stays through a hidden release, so it's there the moment the
    /// window is back.
    private func decodePicture(_ source: AppleArtImage?, _ decode: Decode?, framed: Bool) async {
        guard let source, let decode else { return }
        guard BannerImages.shared.picture(decode.key) == nil, loaded?.key != decode.key else { return }
        // the same picture at another size: the one on screen stays until the size has settled.
        if let loaded, loaded.key.hasPrefix(decode.path + "@") {
            try? await Task.sleep(for: .seconds(T.appleArtSettle))
            guard !Task.isCancelled else { return }
        }
        let (url, pixels, space) = (source.url, decode.pixels, ArtworkLoader.shared.displaySpace)
        let picture = await Task.detached(priority: .userInitiated) { () -> BannerImages.Picture? in
            guard let image = ArtworkLoader.decode(url, pixels: pixels, space: space) else { return nil }
            // only a motion frame is letterboxed. a still is a photo, and a dark backdrop in it is part of the photo.
            return BannerImages.Picture(image: image, band: framed ? BarBand.of(image) : nil)
        }.value
        guard !Task.isCancelled else { return }
        if let picture { BannerImages.shared.keep(picture: picture, decode.key) }
        // the same picture decoded again for another size swaps in at once.
        let again = loaded?.key.hasPrefix(decode.path + "@") == true
        // a still taking the video's place fades as the video does.
        let fade = !AppleArt.motionAllowed && held.video != nil ? T.motionReveal : T.artFade
        withAnimation(live && !again ? T.ease(fade) : nil) { loaded = (decode.key, picture) }
    }
}

/// the pixels Apple's art is decoded at: the long edge of the picture where it fills its box on this screen, a little
/// over, never past the file.
enum AppleArtPixels {
    static func fill(_ source: AppleArtImage, width: CGFloat, height: CGFloat, scale: CGFloat) -> Int {
        let aspect = CGFloat(source.width) / max(1, CGFloat(source.height))
        let fillWidth = max(width, height * aspect) * scale * T.appleDecodeSlack
        let long = aspect >= 1 ? fillWidth : fillWidth / aspect
        return min(Int(long.rounded(.up)), Int(max(source.width, source.height)))
    }

    static func box(_ source: AppleArtImage, size: CGSize, scale: CGFloat) -> Int {
        min(Int((max(size.width, size.height) * scale * T.appleDecodeSlack).rounded(.up)), Int(max(source.width, source.height)))
    }
}

/// how Apple's art meets the color under it: whole to `appleBannerFadeFrom` of its height, then fading evenly to nothing
/// at `appleBannerFadeTo`, its last row stretched down past its foot to there and blurred toward it.
enum AppleArtFoot {
    static func height(under height: CGFloat) -> CGFloat { height * (T.appleBannerFadeTo - 1) }

    struct Fade: View {
        var body: some View {
            LinearGradient(stops: [.init(color: .black, location: 0), .init(color: .black, location: T.appleBannerFadeFrom / T.appleBannerFadeTo),
                                   .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom)
        }
    }

    /// the blur toward the foot of art `height` tall, over the art and its foot. a blur fades in by mixing with what's
    /// under it, which would let the stretched columns show through, so the radius grows instead: blurs stacked over
    /// the ramp, each fading in over its own part and reading the one before.
    struct Blur: View {
        let height: CGFloat

        var body: some View {
            let steps = T.appleBannerFootBlurSteps
            let ramp = (T.appleBannerFootBlurFull - T.appleBannerFootBlurFrom) / Double(steps)
            ForEach(0..<steps, id: \.self) { step in
                let reach = T.appleBannerFadeTo - T.appleBannerFootBlurFrom - ramp * Double(step)
                // equal steps whose variances add up to the full radius's.
                EdgeBlurView(radius: T.appleBannerFootBlur / CGFloat(steps).squareRoot(), band: (0, ramp / reach))
                    .frame(height: height * reach)
                    .frame(maxHeight: .infinity, alignment: .bottom)
            }
        }
    }
}

/// `content` filling `height`, its last row stretched `foot` further down: a copy flipped about its foot and scaled so
/// only its last pixel reaches past it.
struct StretchedFoot<Content: View>: View {
    let height: CGFloat
    let foot: CGFloat
    @ViewBuilder let content: Content
    @Environment(\.displayScale) private var scale

    var body: some View {
        VStack(spacing: 0) {
            content.frame(height: height)
            if foot > 0 {
                Color.clear
                    .frame(height: foot)
                    .overlay(alignment: .top) {
                        content.frame(height: height)
                            .scaleEffect(x: 1, y: -foot * scale, anchor: .bottom)
                            .offset(y: -height)
                    }
                    .clipped()
            }
        }
    }
}

/// art filling the banner, or art drawn as a band inside black bars: shown whole at `width` from the page's leading
/// edge, only its band seen, the band's foot reaching into the title.
private struct BannerArtPlace<Content: View>: View {
    let band: CGRect?
    let aspect: CGFloat
    let width: CGFloat
    let title: CGRect
    @ViewBuilder let content: Content

    var body: some View {
        if let band {
            GeometryReader { proxy in
                let size = CGSize(width: width, height: width / aspect)
                let foot = title.minY + title.height * T.appleBandTitleReach
                content
                    .frame(width: size.width, height: size.height)
                    .mask(alignment: .topLeading) {
                        Rectangle()
                            .frame(width: band.width * size.width, height: band.height * size.height)
                            .offset(x: band.minX * size.width, y: band.minY * size.height)
                    }
                    .offset(x: max(0, proxy.size.width - width), y: foot - band.maxY * size.height)
            }
        } else {
            content
        }
    }
}

/// where a picture's art sits inside black bars, as shares of the picture, or nil when it fills the picture.
enum BarBand {
    nonisolated static func of(_ image: NSImage) -> CGRect? {
        let side = T.appleBarSample
        guard let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil), let pixels = coverPixels(cg, side: side) else { return nil }
        let least = Int((Double(side) * T.appleBarShare).rounded(.up))
        func dark(_ x: Int, _ y: Int) -> Bool {
            let i = (y * side + x) * 4
            return max(pixels[i], pixels[i + 1], pixels[i + 2]) <= T.appleBarInk
        }
        func row(_ y: Int) -> Bool { (0..<side).count { dark($0, y) } >= least }
        var top = 0, bottom = 0
        while top < side, row(top) { top += 1 }
        guard top < side else { return nil }
        while row(side - 1 - bottom) { bottom += 1 }
        let rows = top..<(side - bottom)
        let rowLeast = Int((Double(rows.count) * T.appleBarShare).rounded(.up))
        func column(_ x: Int) -> Bool { rows.count { dark(x, $0) } >= rowLeast }
        var left = 0, right = 0
        while left < side, column(left) { left += 1 }
        guard left < side else { return nil }
        while column(side - 1 - right) { right += 1 }
        let unit = 1 / CGFloat(side)
        guard CGFloat(max(top, bottom, left, right)) * unit >= T.appleBarLeast else { return nil }
        // a letterbox's widest bar faces another one, where a photo's dark backdrop runs off one edge.
        guard max(top, bottom) >= max(left, right) ? min(top, bottom) > 0 : min(left, right) > 0 else { return nil }
        // one sample in from each bar, so the bar's soft edge never shows as a rim.
        (top, bottom, left, right) = (top + top.signum(), bottom + bottom.signum(), left + left.signum(), right + right.signum())
        return CGRect(x: CGFloat(left) * unit, y: CGFloat(top) * unit, width: CGFloat(side - left - right) * unit, height: CGFloat(side - top - bottom) * unit)
    }
}

/// Apple's logo for the artist, in its own color where that reads over what's under it, else white. the name where
/// there's no logo. the logo's box is known before its file, so nothing moves when it fades in.
struct AppleTitle: View {
    let name: String
    /// the logo's size at its source, nil for the name.
    let size: CGSize?
    let logo: AppleArtImage?
    /// the banner's picture, nil on a page without one.
    var under: AppleArtImage? = nil
    /// the artist's photo whose colors fill the page behind it, else the page's tone counts.
    var photo: URL? = nil
    var alignment: TextAlignment = .center
    @Environment(\.pageTone) private var tone
    @Environment(\.motionLive) private var live
    @State private var loaded: (key: String, path: String, logo: BannerImages.Logo)?
    @Environment(\.displayScale) private var scale

    var body: some View {
        if let size {
            let fit = min(T.appleLogoMaxW / max(1, size.width), T.appleLogoMaxH / max(1, size.height))
            let page = photo.flatMap { PlaylistTints.shared.fieldMean($0) } ?? tone?.page ?? T.bg
            let drawn = CGSize(width: size.width * fit, height: size.height * fit)
            let key = logoKey(page, drawn: drawn)
            let drawing = key.flatMap { BannerImages.shared.logo($0) } ?? loaded.flatMap { $0.path == logo?.path ? $0.logo : nil }
            ZStack {
                Color.clear
                if let drawing {
                    Group {
                        if drawing.own { Image(nsImage: drawing.image).interpolation(.high).resizable() }
                        else { Image(nsImage: drawing.image).renderingMode(.template).interpolation(.high).resizable().foregroundStyle(T.tEm.color) }
                    }
                    .transition(.opacity)
                }
            }
            .aspectRatio(size.width / max(1, size.height), contentMode: .fit)
            .frame(maxWidth: drawn.width)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityElement()
            .accessibilityLabel(name)
            .help(name)
            .task(id: key) { await load(key, page: page, drawn: drawn) }
        } else {
            Text(name)
                .font(.navia(T.textHero, T.titleWeight))
                .foregroundStyle(T.tEm.color)
                .multilineTextAlignment(alignment)
                .lineLimit(2).truncationMode(.tail)
                .fullTextHelp(name)
        }
    }

    private func logoKey(_ page: RGBA, drawn: CGSize) -> String? {
        guard let logo else { return nil }
        let pixels = AppleArtPixels.box(logo, size: drawn, scale: scale)
        return "\(logo.path)@\(pixels)-\(ArtworkLoader.shared.displayTurn)|\(under?.path ?? "")|\(page.r),\(page.g),\(page.b)"
    }

    private func load(_ key: String?, page: RGBA, drawn: CGSize) async {
        guard let key, BannerImages.shared.logo(key) == nil, loaded?.key != key, let source = logo else { return }
        let (logoURL, under, space) = (source.url, under?.url, ArtworkLoader.shared.displaySpace)
        let (edge, sample, from, least) = (AppleArtPixels.box(source, size: drawn, scale: scale), LogoInk.samplePixels, T.appleLogoSampleFrom, T.appleLogoContrastMin)
        let decoded = await Task.detached(priority: .userInitiated) { () -> BannerImages.Logo? in
            guard let image = ArtworkLoader.decode(logoURL, pixels: edge, space: space) else { return nil }
            let below = under.flatMap { ArtworkLoader.decode($0, pixels: sample, space: nil) }
            return BannerImages.Logo(image: image, own: LogoInk.keepsColor(logo: image, under: below, page: page, sampleFrom: from, least: least))
        }.value
        guard let decoded else { return }
        BannerImages.shared.keep(logo: decoded, key)
        withAnimation(live ? T.ease(T.artFade) : nil) { loaded = (key, source.path, decoded) }
    }
}

enum LogoInk {
    nonisolated static let samplePixels = 64

    /// whether the logo's own color reads over the banner's lower part and over the page.
    nonisolated static func keepsColor(logo: NSImage, under: NSImage?, page: RGBA, sampleFrom: Double, least: Double) -> Bool {
        guard let ink = average(logo) else { return false }
        let below = under.flatMap { average($0, from: sampleFrom) } ?? page
        return ink.contrast(against: below) >= least && ink.contrast(against: page) >= least
    }

    /// the alpha-weighted average color from `from` (a share of the height, top down) to the bottom.
    nonisolated private static func average(_ image: NSImage, from: Double = 0) -> RGBA? {
        guard let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        let top = Int(Double(cg.height) * from)
        guard let crop = cg.cropping(to: CGRect(x: 0, y: top, width: cg.width, height: cg.height - top)),
              let pixels = coverPixels(crop, side: samplePixels) else { return nil }
        var sum = [0.0, 0.0, 0.0], weight = 0.0
        for i in stride(from: 0, to: pixels.count, by: 4) {
            let a = Double(pixels[i + 3]) / 255
            guard a > 0 else { continue }
            // premultiplied, so the color channels already carry the alpha.
            for k in 0..<3 { sum[k] += Double(pixels[i + k]) / 255 }
            weight += a
        }
        guard weight > 0 else { return nil }
        return RGBA(sum[0] / weight, sum[1] / weight, sum[2] / weight)
    }
}

#if DEBUG
@MainActor enum BannerProbe {
    static weak var last: BannerScroll?

    static func report() -> [String: Any] {
        guard let last else { return [:] }
        return ["height": Double(last.height), "fade": last.fade]
    }
}
#endif

/// Apple's picture of the artist at the top of the About sheet, as Apple's sheet shows it: square across the sheet from
/// its top, its last row stretched past its foot, blurred toward it. the sheet fades it into its color.
struct SheetPortrait: View {
    let image: AppleArtImage?
    @State private var loaded: (key: String, image: NSImage?)?
    @Environment(\.displayScale) private var scale
    @Environment(\.motionLive) private var live

    var body: some View {
        let side = T.sheetW
        let key = image.map { "\($0.path)@\(Int((side * scale * T.appleDecodeSlack).rounded(.up)))" }
        let shown = loaded?.key == key ? loaded?.image : nil
        ZStack {
            StretchedFoot(height: side, foot: AppleArtFoot.height(under: side)) {
                Color.clear.overlay {
                    if let shown { Image(nsImage: shown).resizable().interpolation(.high).aspectRatio(contentMode: .fill).transition(.opacity) }
                }
                .clipped()
            }
            AppleArtFoot.Blur(height: side)
        }
        .task(id: key) { await read(key) }
    }

    private func read(_ key: String?) async {
        guard let key, let image, loaded?.key != key else { return }
        let pixels = min(Int((T.sheetW * scale * T.appleDecodeSlack).rounded(.up)), Int(max(image.width, image.height)))
        let (url, space) = (image.url, ArtworkLoader.shared.displaySpace)
        let decoded = await Task.detached(priority: .userInitiated) { ArtworkLoader.decode(url, pixels: pixels, space: space) }.value
        guard !Task.isCancelled else { return }
        withAnimation(live ? T.ease(T.artFade) : nil) { loaded = (key, decoded) }
    }
}
