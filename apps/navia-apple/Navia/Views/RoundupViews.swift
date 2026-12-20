import AppKit
import SwiftUI
import UniformTypeIdentifiers

// MARK: Home's banner

struct RoundupBanner: View {
    let shell: ShellModel
    let roundup: Roundup
    @State private var field: RoundupFieldPipeline?
    @State private var width: CGFloat = 0

    var body: some View {
        let hue = RoundupCard.intro.hue(accent: shell.theme.accent)
        let colors = roundupRing(hue)
        ZStack(alignment: .leading) {
            Group {
                if let field {
                    RoundupField(pipeline: field, shown: .init(colors: colors, quiet: T.roundupBannerQuiet, zoom: T.roundupBannerRegion,
                                                               t: T.roundupFieldStill, depth: T.roundupBannerScanDepth),
                                 still: true, clock: { T.roundupFieldStill })
                } else {
                    T.roundupFieldBase.color
                }
            }
            .overlay(LinearGradient(stops: T.roundupBannerScrim.map { .init(color: T.roundupFieldBase.color.opacity($0.alpha), location: $0.at) },
                                    startPoint: .leading, endPoint: .trailing))
            .allowsHitTesting(false)
            let titleW = min(T.roundupBannerTitleW, max(1, width - 2 * T.roundupBannerPadX))
            let room = width - T.roundupBannerPadX - titleW - T.roundupBannerYearGap - T.roundupBannerYearPad
            if room >= T.roundupBannerYearMinW {
            RoundupDisplay(text: String(roundup.year), size: T.roundupBannerYear, width: room)
                .mask(LinearGradient(colors: [.white, .white.opacity(T.roundupBannerYearFade)], startPoint: .topLeading, endPoint: .bottomTrailing))
                .mask(RoundupDotGrid())
                .blendMode(.plusLighter)
                .opacity(T.roundupBannerYearAlpha)
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(.trailing, T.roundupBannerYearPad)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: T.roundupBannerGap) {
                RoundupDisplay(text: roundup.title, size: T.roundupBannerTitle, width: min(T.roundupBannerTitleW, max(1, width - 2 * T.roundupBannerPadX)), align: .leading)
                Text(L("Your year in music is ready.")).font(.navia(T.textLG, T.emphasisWeight)).foregroundStyle(T.t1.color).lineLimit(2)
                ActionButton(title: L("Play Your Story"), symbol: "play.fill", kind: .primary(fill: T.tOnArt, ink: T.roundupFaceInk)) {
                    shell.openRoundup(year: roundup.year)
                }
                .padding(.top, T.roundupBannerButtonGap)
            }
            .padding(.horizontal, T.roundupBannerPadX)
        }
        .environment(\.roundupInks, RoundupInks(hue: hue, field: colors))
        .frame(height: T.roundupBannerH)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .clipShape(RoundedRectangle(cornerRadius: T.rLG, style: .continuous))
        .padding(.horizontal, T.gutter)
        .task { if field == nil { field = await RoundupFieldPipeline.make() } }
        #if DEBUG
        .onAppear { checkOpen() }
        #endif
    }

    #if DEBUG
    private func checkOpen() { if UserDefaults.standard.bool(forKey: "roundupOpen") { shell.openRoundup(year: roundup.year) } }
    #endif
}

private struct RoundupDotGrid: View {
    var body: some View {
        Canvas { ctx, size in
            let p = CGFloat(T.roundupDotPitch), d = p * T.roundupBannerYearDot
            var dots = Path()
            var y = p / 2
            while y < size.height {
                var x = p / 2
                while x < size.width {
                    dots.addEllipse(in: CGRect(x: x - d / 2, y: y - d / 2, width: d, height: d))
                    x += p
                }
                y += p
            }
            ctx.fill(dots, with: .color(.white))
        }
    }
}

struct RoundupYearCard: View {
    let year: Int
    var width: CGFloat = T.cardW
    let shell: ShellModel
    let open: () -> Void

    var body: some View {
        HoverCard(action: open, menu: { RoundupMenu.entries(year, shell: shell) }) { _ in
            VStack(alignment: .leading, spacing: 0) {
                ZStack(alignment: .bottomLeading) {
                    StillField(colors: flowColors(hue: T.roundupHues[(year % T.roundupHues.count + T.roundupHues.count) % T.roundupHues.count]))
                    VStack(alignment: .leading, spacing: 0) {
                        Text(L("Roundup")).font(.navia(T.textMD, T.labelWeight)).opacity(0.85)
                        FitText(text: String(year), size: T.roundupYearTile, weight: T.displayWeight, tracking: T.roundupHugeTracking, width: width - 2 * T.mixTilePad * width)
                    }
                    .foregroundStyle(.white)
                    .padding(width * T.mixTilePad)
                }
                .frame(width: width, height: width)
                .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
                Text(L("Your {year} Roundup", ["year": String(year)])).font(.navia(T.cardText)).foregroundStyle(T.t2.color).lineLimit(1).padding(.top, T.cardTextGap)
            }
            .frame(width: width, alignment: .leading)
            .contentShape(Rectangle())
        }
        .accessibilityLabel(L("Your {year} Roundup", ["year": String(year)]))
    }
}

// MARK: the story, over the whole window

struct RoundupStoryLayer: View {
    let shell: ShellModel
    let story: RoundupStory
    @State private var keys = KeyWatch()
    @State private var hovering = false

    var body: some View {
        ZStack {
            T.roundupFieldBase.color
            GeometryReader { g in stage(g.size) }
            HStack(spacing: 0) {
                Color.clear.contentShape(Rectangle()).onTapGesture { story.back() }
                Color.clear.contentShape(Rectangle()).onTapGesture { story.next() }
                Color.clear.contentShape(Rectangle()).onTapGesture { story.next() }
            }
            if story.card == .summary && story.change(Date()) == nil {
                SummaryCardView(shell: shell, story: story, top: shell.chromeRowH + T.px(14) + T.roundupBarH + T.px(24))
                    .transition(.opacity)
            }
            steps
            header
            footer
        }
        .onContinuousHover { phase in
            switch phase {
            case .active: if !hovering { hovering = true }
            case .ended: hovering = false
            }
        }
        .animation(T.easeInOut(T.roundupFade), value: story.card == .summary && story.change(Date()) == nil)
        .environment(\.colorScheme, .dark)
        .contentShape(Rectangle())
        .onAppear {
            story.accent = shell.theme.accent
            keys.start(story: story, shell: shell)
            #if DEBUG
            RoundupCheck.run(story)
            #endif
        }
        .onChange(of: shell.windowShown) { _, shown in story.setHidden(!shown) }
        .onDisappear {
            keys.stop()
            if shell.roundupStory === story { shell.closeRoundup() }
            story.sound?.stop()
        }
    }

    private func stage(_ size: CGSize) -> some View {
        let reduced = story.reduced
        let slide = T.roundupSlide
        let k = min(size.width / slide.width, size.height / slide.height)
        return TimelineView(.animation(minimumInterval: reduced ? 1.0 / 15 : nil, paused: story.settled || !shell.windowShown)) { ctx in
            let now = ctx.date
            let x = story.change(now)
            let s = story.elapsed(now)
            let fly = RoundupFly(x, reduced: reduced)
            let card = story.card, from = story.cards[story.from]
            #if DEBUG
            let _ = RoundupPerf.slide()
            #endif
            let leftAt = story.leftAt
            let colors = x == nil ? story.colors(card, s) : zip(story.colors(from, leftAt), story.colors(card, s)).map { $0.mixed(with: $1, amount: 1 - fly.mix) }
            ZStack {
                if let field = story.field {
                    RoundupField(pipeline: field,
                                 shown: .init(colors: colors, quiet: card == .intro || card == .landed ? T.roundupQuietTitle : T.roundupQuiet,
                                              zoom: reduced ? 0 : story.zoomBase + fly.zoom, flash: fly.flash, t: T.roundupFieldStill),
                                 still: reduced, clock: { [weak story = self.story] in story?.clock() ?? 0 })
                }
                ZStack {
                    if let x, from != .summary {
                        RoundupSlideView(card: from, story: story, s: leftAt, reduced: reduced)
                            .environment(\.roundupInks, story.inks(from, leftAt))
                            .modifier(RoundupLeaving(x: x, reduced: reduced))
                    }
                    if card != .summary {
                        RoundupSlideView(card: card, story: story, s: s, reduced: reduced)
                            .environment(\.roundupInks, story.inks(card, s))
                            .opacity(x == nil || s > 0 ? 1 : 0)
                    }
                }
                .frame(width: slide.width, height: slide.height)
                .scaleEffect(k)
                .frame(width: size.width, height: size.height)
                .allowsHitTesting(false)
            }
        }
    }

    private var header: some View {
        VStack(spacing: T.roundupHeadGap) {
            ZStack {
                Text(story.card.title(year: story.roundup.year)).font(.navia(T.textMD, T.headingWeight)).foregroundStyle(.white.opacity(0.9))
                    .lineLimit(1).padding(.horizontal, T.roundupTitleRoom)
                HStack { Spacer(minLength: 0); pill }
            }
            .frame(height: shell.chromeRowH)
            TimelineView(.animation(minimumInterval: 1.0 / 30, paused: story.paused || !shell.windowShown)) { ctx in
                let p = story.progress(ctx.date)
                HStack(spacing: T.roundupBarGap) {
                    ForEach(story.cards.indices, id: \.self) { i in
                        let fill: Double = i < story.index ? 1 : i > story.index ? 0 : p
                        Capsule().fill(.white.opacity(0.3))
                            .overlay(alignment: .leading) { GeometryReader { g in Capsule().fill(.white).frame(width: g.size.width * CGFloat(fill)) } }
                            .frame(height: T.roundupBarH)
                    }
                }
                .onChange(of: p >= 1) { _, done in if done && !story.paused && story.card != .summary { story.next() } }
            }
        }
        .padding(.horizontal, T.gutter)
        .frame(maxHeight: .infinity, alignment: .top)
    }

    private var pill: some View {
        GlassGroup {
            IconButton(symbol: story.paused ? "play.fill" : "pause.fill", label: story.paused ? L("Play") : L("Pause")) { story.setPaused(!story.paused) }
            if story.sound != nil {
                GlassDivider()
                IconButton(symbol: story.muted ? "speaker.slash.fill" : "speaker.wave.2.fill", label: story.muted ? L("Unmute") : L("Mute")) { story.setMuted(!story.muted) }
            }
            GlassDivider()
            IconButton(symbol: "xmark", label: L("Close")) { shell.closeRoundup() }
        }
        .foregroundStyle(.white)
    }

    @ViewBuilder private var footer: some View {
        if story.card != .summary {
            Text(L("Share")).font(.navia(T.textLG, T.primaryButtonWeight)).foregroundStyle(.black)
                .padding(.horizontal, T.roundupButtonPad)
                .frame(height: T.roundupButtonH)
                .background(Capsule().fill(.white))
                .overlay { MenuHitArea(entries: { exportEntries }) }
                .contentShape(Capsule())
                .accessibilityLabel(L("Share"))
                .accessibilityAddTraits(.isButton)
                .padding(.bottom, T.roundupBottom)
                .frame(maxHeight: .infinity, alignment: .bottom)
        }
    }

    private var steps: some View {
        HStack {
            if hovering && story.index > 0 {
                ScrollArrowButton(direction: -1, label: L("Previous"), key: "RoundupBack") { story.back() }.transition(.opacity)
            }
            Spacer(minLength: 0)
            if hovering {
                ScrollArrowButton(direction: 1, label: L("Next"), key: "RoundupNext") { story.next() }.transition(.opacity)
            }
        }
        .padding(.horizontal, T.gutter * 0.6)
        .animation(T.easeInOut(T.roundupBeat), value: hovering)
    }

    private var exportEntries: [MenuEntry] {
        let card = story.card
        let all = story.exportCards
        var entries: [MenuEntry] = []
        if all.contains(card) {
            entries += [
                MenuEntry(title: L("Share This Card…"), symbol: "square.and.arrow.up") { story.setPaused(true); RoundupExport.share(RoundupExport.temp([card], story: story)) },
                MenuEntry(title: L("Save This Card…"), symbol: "square.and.arrow.down") { story.setPaused(true); RoundupExport.save(card, story: story) },
                .divider,
            ]
        }
        return entries + [
            MenuEntry(title: L("Share All Cards…"), symbol: "square.and.arrow.up.on.square") { story.setPaused(true); RoundupExport.share(RoundupExport.temp(all, story: story)) },
            MenuEntry(title: L("Save All Cards…"), symbol: "folder") { story.setPaused(true); RoundupExport.saveAll(story: story) },
        ]
    }
}

private struct RoundupLeaving: ViewModifier {
    let x: Double
    let reduced: Bool
    func body(content: Content) -> some View {
        if reduced {
            content.opacity(1 - RoundupEase.smooth(x * 2))
        } else {
            let gone = RoundupEase.smooth(x / 0.4)
            content.scaleEffect(1 + T.roundupFlyGrow * RoundupEase.out(x / 0.5)).opacity(1 - gone)
        }
    }
}

@MainActor private final class KeyWatch {
    private var monitor: Any?

    func start(story: RoundupStory, shell: ShellModel) {
        stop()
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak story, weak shell] event in
            guard let story, let shell, NSApp.modalWindow == nil, let window = event.window, window.isKeyWindow, !(window is NSPanel),
                  window.attachedSheet == nil, event.modifierFlags.intersection([.command, .option, .control]).isEmpty else { return event }
            switch event.keyCode {
            case 53: shell.closeRoundup()
            case 123: story.back()
            case 124: story.next()
            case 49: story.setPaused(!story.paused)
            default: return event
            }
            return nil
        }
    }

    func stop() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
    }
}

#if DEBUG
enum RoundupCheck {
    static func run(_ story: RoundupStory) {
        let defaults = UserDefaults.standard
        if let dir = defaults.string(forKey: "roundupExport") {
            for card in story.cards {
                _ = RoundupExport.png(card, story: story, to: URL(fileURLWithPath: dir).appendingPathComponent(RoundupExport.name(card, story: story)))
            }
        }
        let at = defaults.integer(forKey: "roundupCard")
        if at > 1 { for _ in 1..<at { story.next() } }
        if at > 0 { story.setPaused(true) }
        let from = defaults.integer(forKey: "roundupFrom")
        if from > 1 { for _ in 1..<from { story.next() } }
        if defaults.bool(forKey: "roundupSoundLog") {
            Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak story] _ in
                MainActor.assumeIsolated {
                    guard let story, let sound = story.sound else { return }
                    print("roundup check card=\(story.card.rawValue) \(sound.report)")
                    fflush(stdout)
                }
            }
        }
    }
}
#endif

// MARK: cards as pictures

@MainActor enum RoundupExport {
    static func image(_ card: RoundupCard, story: RoundupStory) -> CGImage? {
        if card == .summary { return render(SummaryFace(story: story), size: T.roundupExportPoints, scale: T.roundupExportScale) }
        let size = T.roundupSlide
        let end = T.roundupBuildEnd
        let field = story.field?.still(.init(colors: story.colors(card, end), quiet: card == .intro || card == .landed ? T.roundupQuietTitle : T.roundupQuiet, t: T.roundupFieldStill),
                                       size: size, scale: T.roundupSlideExportScale)
        let view = ZStack {
            if let field { Image(decorative: field, scale: T.roundupSlideExportScale).resizable() } else { T.roundupFieldBase.color }
            RoundupSlideView(card: card, story: story, s: end, reduced: true)
            VStack {
                Text(story.title).font(.navia(T.textLG, T.headingWeight)).foregroundStyle(.white.opacity(0.9))
                Spacer()
                NaviaLockup(mark: T.roundupExportMark, color: story.inks(card, end).display)
            }
            .padding(.vertical, T.roundupExportEdge)
        }
        .environment(\.roundupInks, story.inks(card, end))
        return render(view, size: size, scale: T.roundupSlideExportScale)
    }

    private static func render(_ view: some View, size: CGSize, scale: CGFloat) -> CGImage? {
        let renderer = ImageRenderer(content: view.frame(width: size.width, height: size.height)
            .environment(\.colorScheme, .dark)
            .environment(\.isSnapshot, true)
            .environment(\.motionLive, false))
        renderer.scale = scale
        renderer.isOpaque = true
        return renderer.cgImage
    }

    static func png(_ card: RoundupCard, story: RoundupStory, to url: URL) -> Bool {
        // drawn into an 8-bit sRGB context, which converts from the renderer's own color space.
        guard let cg = image(card, story: story), let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: cg.width, height: cg.height, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return false }
        context.draw(cg, in: CGRect(x: 0, y: 0, width: cg.width, height: cg.height))
        guard let srgb = context.makeImage(), let data = NSBitmapImageRep(cgImage: srgb).representation(using: .png, properties: [:]) else { return false }
        return (try? data.write(to: url)) != nil
    }

    static func name(_ card: RoundupCard, story: RoundupStory) -> String {
        let place = (story.exportCards.firstIndex(of: card) ?? 0) + 1
        // the title carries the listener's name, which may hold a path separator.
        let title = String(story.title.map { "/:\\".contains($0) || $0.isNewline ? "-" : $0 }).trimmingCharacters(in: CharacterSet(charactersIn: ". "))
        return "\(title) \(String(format: "%02d", place)).png"
    }

    static func temp(_ cards: [RoundupCard], story: RoundupStory) -> [URL] {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("roundup-\(story.roundup.year)", isDirectory: true)
        try? FileManager.default.removeItem(at: dir)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return cards.compactMap { card in
            let url = dir.appendingPathComponent(name(card, story: story))
            return png(card, story: story, to: url) ? url : nil
        }
    }

    static func save(_ card: RoundupCard, story: RoundupStory) {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = name(card, story: story)
        panel.allowedContentTypes = [.png]
        if panel.runModal() == .OK, let url = panel.url { _ = png(card, story: story, to: url) }
    }

    static func saveAll(story: RoundupStory) {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = L("Save All Cards")
        if panel.runModal() == .OK, let dir = panel.url {
            for card in story.exportCards { _ = png(card, story: story, to: dir.appendingPathComponent(name(card, story: story))) }
        }
    }

    static func share(_ urls: [URL]) {
        guard !urls.isEmpty, let window = NSApp.keyWindow ?? NSApp.mainWindow, let view = window.contentView else { return }
        let picker = NSSharingServicePicker(items: urls)
        let at = view.convert(window.mouseLocationOutsideOfEventStream, from: nil)
        picker.show(relativeTo: NSRect(origin: at, size: CGSize(width: 1, height: 1)), of: view, preferredEdge: .minY)
    }
}
