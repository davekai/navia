import AppKit
import NaviaCoreFFI
import QuartzCore
import SwiftUI

/// the dock's left edge, a `dockGrabW` strip; double-click resets to the default width.
struct DockResizeHandle: NSViewRepresentable {
    let shell: ShellModel
    let pageWidth: CGFloat

    func makeNSView(context: Context) -> EdgeResizeView {
        let view = EdgeResizeView()
        view.toolTip = L("Drag to resize. Double-click to reset.")
        view.setAccessibilityLabel(L("Resize player dock"))
        return view
    }

    func updateNSView(_ view: EdgeResizeView, context: Context) {
        view.onDrag = { delta in shell.dockDragWidth = clamped(shell.dockWidthSaved + delta) }
        view.onEnd = {
            if let drag = shell.dockDragWidth { shell.dockWidthSaved = drag }
            shell.dockDragWidth = nil
        }
        view.onReset = { shell.dockWidthSaved = T.dockW }
    }

    private func clamped(_ tokens: CGFloat) -> CGFloat {
        let room = (pageWidth - T.panelGap - T.pageMinW) / T.scale
        return min(max(T.dockMinW, min(tokens, T.dockMaxW)), max(T.dockMinW, room))
    }
}

final class EdgeResizeView: NSView {
    var onDrag: (CGFloat) -> Void = { _ in }
    var onEnd: () -> Void = {}
    var onReset: () -> Void = {}
    private var startX: CGFloat?

    override var mouseDownCanMoveWindow: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func resetCursorRects() { addCursorRect(bounds, cursor: .resizeLeftRight) }

    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 { onReset(); return }
        startX = event.locationInWindow.x
    }

    override func mouseDragged(with event: NSEvent) {
        guard let startX else { return }
        let moved = event.locationInWindow.x - startX
        onDrag(-moved / T.scale)
    }

    override func mouseUp(with event: NSEvent) {
        if startX != nil { onEnd() }
        startX = nil
    }
}

struct PlayerDock: View {
    let shell: ShellModel
    let width: CGFloat
    /// The dock's width ignoring a drag in progress, so the blurred reflection only recomputes when a drag ends.
    let settledWidth: CGFloat
    let windowHeight: CGFloat
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var artScrolled: CGFloat = 0
    @State private var coverPixels: [UInt8]?
    /// the song whose motion video has dissolved in over its cover. it stays across Lyrics and Queue, so coming back to
    /// Artwork continues the video rather than showing the cover first again.
    @State private var motionShown: String?
    /// the largest box the video was asked at for this song: a smaller dock keeps the larger variant until the next song.
    @State private var motionBox: (song: String, box: CGSize)?
    @State private var motionSize: CGSize = .zero
    private var player: any PlayerViewModel { shell.player }
    private var artHeight: CGFloat { min(T.px(502), windowHeight * 0.56 * T.scale) } // 56vh inside the mockup's root zoom.

    var body: some View {
        let tint = Tint(hex: player.current?.tintHex)
        let shape = ConcentricRectangle.windowPanel(fullScreen: shell.inFullScreen)
        VStack(spacing: 0) {
            ZStack(alignment: .top) {
                bodyView(tint: tint)
                header
            }
            .frame(maxHeight: .infinity)
            footer(tint: tint)
        }
        .frame(width: width)
        .playerInks(tint)
        .environment(\.springPress, true)
        .background {
            LinearGradient(stops: [.init(color: tint.playerVivid.color, location: 0.35),
                                   .init(color: tint.playerVivid.mixed(with: T.dockShade, amount: T.playerShadeMix).color, location: 1)],
                           startPoint: .top, endPoint: .bottom)
            DuetWash(light: shell.duetLight, dock: true)
        }
        .clipShape(shape)
        .glassEdge(shape)
        .shadow(T.shadowDock)
        .task(id: player.current?.artworkURL) {
            coverPixels = nil
            let pixels = await GlowScrim.loadPixels(player.current?.artworkURL)
            if !Task.isCancelled { coverPixels = pixels }
        }
    }

    private var headExtra: Double {
        guard shell.shownPlayerView == .artwork, let coverPixels else { return 0 }
        let peak = GlowScrim.coverPeak(cover: coverPixels, fill: CGSize(width: width, height: artHeight),
                                       rect: CGRect(x: 0, y: artScrolled, width: width, height: T.topbarH))
        return GlowScrim.headAlpha(peak: peak, under: T.dockHeadShade.a * (1 - T.headShadeHold))
    }

    private func bodyView(tint: Tint) -> some View {
        Swap(key: shell.shownPlayerView, kind: .view) {
            switch shell.shownPlayerView {
            case .artwork: artworkScroll(tint: tint)
            // covered by the full screen player, the dock's lyrics stop rather than run unseen.
            case .lyrics: if shell.expanded { Color.clear } else { LyricsView(shell: shell).padding(.top, T.px(76)) }
            case .queue: QueueListView(shell: shell).padding(.top, T.px(76))
            }
        }
    }

    private var header: some View {
        ZStack {
            HeadShade(base: T.dockHeadShade, extra: headExtra)
            TopBand().frame(height: T.topbarH).frame(maxHeight: .infinity, alignment: .top)
            ZStack {
                HStack {
                    FullScreenButton(shell: shell, size: T.dockHeadGlyph)
                    MiniPlayerButton(shell: shell, size: T.dockHeadGlyph)
                    Spacer()
                    if LyricLayerButton.shows(shell) { LyricLayerButton(shell: shell).transition(.opacity) }
                    IconButton(symbol: "rectangle.bottomthird.inset.filled", label: L("Move player to the bottom"), size: T.dockHeadGlyph) { shell.playerMode = .bar }
                }
                ViewSwitcher(shell: shell)
            }
            .padding(.horizontal, T.px(12))
            .frame(height: T.topbarH)
            .frame(maxHeight: .infinity, alignment: .top)
            .foregroundStyle(T.tOnArt.color)
        }
    }

    /// the cover view, then the album's motion video dissolving in behind it, taking the cover and Featured Artists
    /// with it, on every song change and every return to Artwork.
    private func artworkScroll(tint: Tint) -> some View {
        let song = player.current
        // the video's own box once laid out, the dock's height until then.
        let own = motionSize.width > 0 ? motionSize : CGSize(width: width, height: windowHeight - 2 * T.panelGap)
        let kept = motionBox.flatMap { $0.song == song?.id ? $0.box : nil }
        let box = kept.map { CGSize(width: max($0.width, own.width), height: max($0.height, own.height)) } ?? own
        return AppleArtRead(shell: shell, kind: .album, id: shell.expanded || !AppleArt.motionAllowed ? nil : song?.albumID, tall: true, box: { _ in box }) { shown in
            let video = shown?.art?.video
            let moved = video != nil && song != nil && motionShown == song?.id
            ZStack(alignment: .top) {
                if let video, let song, let core = (shell.library as? CoreLibraryModel)?.core {
                    // one player per album, so it carries on across the album's songs, each new song showing its cover first.
                    MotionVideo(key: "dock:\(song.albumID)", video: video, core: core, still: shown?.art?.picture?.url, wait: T.motionHandoffWait,
                                fade: T.motionHandoffFade, reveal: motionShown != song.id, playing: player.isPlaying) {
                        withAnimation(T.ease(T.motionHandoffFade)) { motionShown = song.id }
                    }
                    .id(song.id)
                    .overlay(LinearGradient(stops: [.init(color: .black.opacity(T.motionShadeTop), location: 0), .init(color: .black.opacity(T.motionShade), location: 1)],
                                            startPoint: .top, endPoint: .bottom))
                    .mask(LinearGradient(stops: [.init(color: .black, location: T.motionFadeFrom), .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom))
                }
                artworkPane(tint: tint, moved: moved)
            }
            .onGeometryChange(for: CGSize.self) { $0.size } action: { motionSize = $0 }
        }
        .onChange(of: [box.width, box.height], initial: true) { if let id = song?.id, kept != box { motionBox = (id, box) } }
        // stopped and allowed again, the video comes back as on a new song: cover first, then dissolving in.
        .onChange(of: AppleArt.motionAllowed) { _, allowed in if !allowed { motionShown = nil } }
    }

    private func artworkPane(tint: Tint, moved: Bool) -> some View {
        let kind: ArtworkKind = player.station == nil ? .album : .station
        let content = VStack(alignment: .leading, spacing: 0) {
            Swap(key: player.current?.id, kind: .song) {
            ZStack(alignment: .top) {
                BlurredArtwork(url: player.current?.artworkURL, radius: T.reflectBlur, alignment: .bottom)
                    .frame(width: settledWidth, height: T.px(240))
                    .scaleEffect(x: width / max(1, settledWidth), y: -1)
                    .frame(width: width)
                    .saturation(T.reflectSaturation)
                    .opacity(T.reflectOpacity)
                    // The mask flips with the image, so it runs from the top: strongest at the cover, gone at the bottom edge.
                    .mask(LinearGradient(stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.2), .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom))
                    .offset(y: artHeight - T.px(95))
                    .allowsHitTesting(false)
                ArtworkView(url: player.current?.artworkURL, kind: kind, alignment: .top, animates: !shell.expanded)
                    .frame(height: artHeight)
                    .mask(LinearGradient(stops: [.init(color: .black, location: 0.8), .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom))
            }
            }
            .frame(height: artHeight, alignment: .top)
            .opacity(moved ? 0 : 1)

            if !player.featuredArtists.isEmpty { featured.padding(.top, T.px(-8)).opacity(moved ? 0 : 1).allowsHitTesting(!moved) }
        }
        // On short windows Featured Artists scrolls, fading out above the title and at the top once scrolled.
        let topFade = min(1, max(0, artScrolled / T.px(28)))
        return Group {
            if isSnapshot { content.frame(minHeight: 0, maxHeight: .infinity, alignment: .top).clipped() } else {
                ScrollView(.vertical) { content }
                    .scrollIndicators(.never)
                    .onScrollGeometryChange(for: CGFloat.self, of: { $0.contentOffset.y + $0.contentInsets.top }) { _, y in artScrolled = y }
            }
        }
        .mask(
            VStack(spacing: 0) {
                LinearGradient(colors: [.black.opacity(1 - topFade), .black], startPoint: .top, endPoint: .bottom).frame(height: T.px(28))
                Color.black
                LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: T.px(28))
            }
        )
    }

    private var featured: some View {
        VStack(alignment: .leading, spacing: T.px(14)) {
            Text(L("Featured Artists"))
                .font(.navia(T.textSection, T.sectionWeight))
                .tracking(-0.012 * T.textSection)
                .foregroundStyle(T.tOnArt.color)
            HScrollRow(leading: T.px(32), trailing: T.px(32), spacing: T.px(20), arrowMid: T.px(60), edgeFade: T.px(40)) {
                ForEach(player.featuredArtists) { artist in
                    FeaturedArtistCell(artist: artist, shell: shell) {
                        if let id = artist.artistID { shell.go(.artist(id)) }
                    }
                }
            }
            .padding(.bottom, T.px(4))
            .padding(.horizontal, T.px(-32))
        }
        .padding(.horizontal, T.px(32))
        .padding(.bottom, T.px(44))
    }

    private func footer(tint: Tint) -> some View {
        PlayerControls(shell: shell, skipSize: T.px(32), playSize: T.px(44), swapsSong: true)
            .padding(.top, T.px(12))
            .padding(.horizontal, T.px(32))
            .padding(.bottom, T.px(28))
    }
}

private struct FeaturedArtistCell: View {
    let artist: FeaturedArtist
    let shell: ShellModel
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            VStack(spacing: T.px(8)) {
                ArtworkView(url: artist.photoURL, kind: .artist, size: .square(T.px(116)))
                    .clipShape(Circle())
                Text(artist.name)
                    .font(.navia(T.textMD))
                    .foregroundStyle(T.tOnArt.color)
                    .multilineTextAlignment(.center)
                    .lineLimit(2)
                    .frame(width: T.px(116))
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(artist.artistID == nil)
        .rightClickMenu { artist.artistID.flatMap { shell.library.artist(id: $0) }.map { ArtistMenu.entries($0, shell: shell) } ?? [] }
    }
}

struct PlayerControls: View {
    let shell: ShellModel
    let skipSize: CGFloat
    let playSize: CGFloat
    /// the title cross-fades on a song change (the side player); full screen it just changes.
    var swapsSong = false
    @Environment(\.playerDim) private var dim
    private var player: any PlayerViewModel { shell.player }

    var body: some View {
        VStack(spacing: 0) {
            if PlayerChipSlot.shows(player) {
                PlayerChipSlot(player: player).padding(.bottom, T.px(12))
            }
            HStack(spacing: 0) {
                Swap(key: swapsSong ? player.current?.id : nil, kind: .song, alignment: .leading) {
                VStack(alignment: .leading, spacing: T.px(2)) {
                    // The title links to its album and each artist to theirs.
                    if let song = player.current {
                        MarqueeText {
                            HStack(spacing: T.textLG * ExplicitMark.gap) {
                                LinkedText(pieces: [LinkPiece.title(song)], shell: shell).font(.navia(T.textLG, T.playerTitleWeight)).foregroundStyle(T.tOnArt.color)
                                if song.isExplicit { ExplicitMark(size: T.textLG) }
                            }
                        }
                        MarqueeText {
                            HStack(spacing: 0) {
                                if player.currentRecommended != nil { RecommendedMark(accent: shell.theme.accentSoft) }
                                LinkedText(pieces: LinkPiece.artist(song), shell: shell)
                            }
                            .font(.navia(T.textMD)).playerDim(dim)
                        }
                        OutputBadge(shell: shell).playerDim(dim).padding(.top, T.px(2))
                    }
                }
                }
                .lineLimit(1)
                .rightClickMenu { playerMenu(shell) }
                Spacer(minLength: T.px(8))
                FavoriteButton(player: player)
                TrackMenuButton(shell: shell)
            }
            .padding(.bottom, T.playerMetaGap)

            ScrubberStacked(shell: shell)

            HStack {
                ShuffleButton(shell: shell, size: T.playerModeGlyph)
                Spacer()
                SkipButton(symbol: "backward.fill", size: skipSize, label: L("Previous"), disabled: player.station != nil) { player.previous() }
                Spacer()
                PlayPauseButton(player: player, size: playSize)
                Spacer()
                SkipButton(symbol: "forward.fill", size: skipSize, label: L("Next"), disabled: player.station != nil) { player.next() }
                Spacer()
                RepeatButton(shell: shell, size: T.playerModeGlyph)
            }
            .padding(.top, T.playerTransportGap)
            .padding(.horizontal, T.px(-8))

            HStack(spacing: T.px(6)) {
                VolumeRow(player: player)
                OutputButton(shell: shell, size: T.playerOutputGlyph).playerDim(dim)
            }
            .padding(.top, T.playerVolumeGap)
            .padding(.horizontal, T.px(-8))
        }
    }
}

struct ViewSwitcher: View {
    let shell: ShellModel
    var layerButton = false
    @State private var pressed = false
    @State private var lead = GlideLead()
    private var hasLyrics: Bool { shell.player.mayHaveLyrics && shell.player.station == nil }
    private static let views: [PlayerView] = [.lyrics, .artwork, .queue]

    var body: some View {
        HStack(spacing: 0) {
            tab("quote.bubble", label: L("Lyrics"), view: .lyrics, disabled: !hasLyrics)
            tab("music.note", label: L("Artwork"), view: .artwork, disabled: false)
            tab("list.bullet", label: L("Queue"), view: .queue, disabled: false)
        }
        .modifier(GlideCapsule(lit: Self.views.firstIndex(of: shell.shownPlayerView), cell: T.switcherCellW, height: T.switcherCellH, fill: T.switcherOn, pressed: pressed, lead: lead, dips: true))
        .padding(T.switcherInset)
        .plainGlass(Capsule(), flat: T.glassOn)
        .overlay(alignment: .trailing) {
            let layers = layerButton && LyricLayerButton.shows(shell)
            ZStack {
                if layers {
                    LyricLayerButton(shell: shell, round: true)
                        .offset(x: T.switcherH + T.switcherSideGap)
                        .transition(.opacity)
                }
            }
            .animation(T.ease(T.viewFade), value: layers)
        }
    }

    private func tab(_ symbol: String, label: String, view: PlayerView, disabled: Bool) -> some View {
        let on = shell.shownPlayerView == view
        return Button {
            guard !on else { return }
            if let index = Self.views.firstIndex(of: view) { lead.go(to: index) }
            shell.playerView = view
        } label: {
            Image(systemName: symbol)
                .font(.system(size: T.playerViewGlyph))
                .symbolVariant(on && view == .artwork ? .fill : .none)
                // The selected segment's icon is pure white. The others keep the player's ink.
                .foregroundStyle(on ? AnyShapeStyle(T.tEm.color) : AnyShapeStyle(.controlInk))
                .frame(width: T.switcherCellW, height: T.switcherCellH)
                .animation(T.toggle, value: on)
                .contentShape(Capsule())
                .opacity(disabled ? T.iconDisabled : on ? 1 : T.switcherRest)
        }
        .buttonStyle(HoverBrightenStyle(selected: on, key: label, pressing: on ? { pressed = $0 } : nil))
        .modifier(QueueTabDrop(view: view, shell: shell))
        .disabled(disabled)
        .help(disabled ? L("No lyrics for this song") : label)
        .accessibilityLabel(label)
    }
}

struct LyricLayerButton: View {
    let shell: ShellModel
    var round = false
    @State private var hovering = false
    @Environment(\.isSnapshot) private var isSnapshot

    static func shows(_ shell: ShellModel) -> Bool { shell.shownPlayerView == .lyrics && !shell.player.lyrics.layers.isEmpty }

    var body: some View {
        let layers = shell.player.lyrics.layers
        let shown = shell.shownLyricLayer(in: layers)
        let on = shown != nil
        let next = shell.lyricLayerLast.flatMap { layers.contains($0) ? $0 : nil } ?? shell.defaultLyricLayer(in: layers)
        let label = switch (shown ?? next)?.kind {
        case .translation: on ? L("Hide Translation") : L("Show Translation")
        case .pronunciation: on ? L("Hide Pronunciation") : L("Show Pronunciation")
        case nil: L("Translation")
        }
        let glyph = Image(systemName: "translate")
            .font(.system(size: round ? T.px(17) : T.px(18)))
            .foregroundStyle(on ? AnyShapeStyle(shell.theme.accentSoft.color) : AnyShapeStyle(.controlInk))
            .frame(width: round ? T.switcherH : T.iconW, height: round ? T.switcherH : T.iconButtonH)
            .background { if on { (round ? AnyShape(Circle()) : AnyShape(Capsule())).fill(T.glassOn.color) } }
            .animation(T.toggle, value: on)
            .modifier(HoverBrighten(on: hovering || HoverDebug.forced(label)))
        Group {
            if round {
                glyph.plainGlass(Circle(), flat: T.glassOn)
            } else {
                glyph.opacity(on || hovering ? 1 : T.iconRest)
            }
        }
        .overlay { if !isSnapshot { MenuHitArea(entries: { entries(layers, shown: shown) }, click: { shell.toggleLyricLayer(layers) }) } }
        .contentShape(round ? AnyShape(Circle()) : AnyShape(Capsule()))
        .onHover { hovering = $0 }
        .help(label)
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton)
    }

    private func entries(_ layers: [LyricLayer], shown: LyricLayer?) -> [MenuEntry] {
        let pronunciations = layers.filter { $0.kind == .pronunciation }.count
        return [MenuEntry(title: L("Off"), checked: shown == nil) { shell.chooseLyricLayer(nil) }]
            + layers.map { layer in
                let title = switch layer.kind {
                case .translation: layer.nativeName ?? L("Translation")
                case .pronunciation: pronunciations > 1 ? layer.nativeName.map { "\(L("Pronunciation")) (\($0))" } ?? L("Pronunciation") : L("Pronunciation")
                }
                return MenuEntry(title: title, checked: shown == layer) { shell.chooseLyricLayer(layer) }
            }
    }
}

private struct QueueTabDrop: ViewModifier {
    let view: PlayerView
    let shell: ShellModel
    func body(content: Content) -> some View {
        if view == .queue {
            content.songDropTarget(.queueEnd("tab"), shell: shell)
        } else {
            content
        }
    }
}

private struct ScrubberStacked: View {
    let shell: ShellModel
    private var player: any PlayerViewModel { shell.player }
    /// In the player the times take the dimmer ink. Elsewhere they're the foreground at 78%.
    @Environment(\.playerDim) private var dim
    var body: some View {
        #if DEBUG
        let _ = VisualStats.barBodies += 1
        #endif
        VStack(spacing: T.px(4)) {
            if player.station != nil {
                Capsule().fill(.foreground).opacity(T.liveLine).frame(height: T.scrubLine).padding(.vertical, (T.scrubSlot - T.scrubLine) / 2)
                HStack {
                    LiveTag()
                    PrivateBadge(player: player)
                    SleepBadge(player: player).padding(.leading, T.px(8))
                    Spacer()
                    PlayheadReader(playhead: player.playhead, key: clock) { Text(clock($0)) }
                }
                .font(.navia(T.textSM).monospacedDigit())
                .playerDim(dim)
                .opacity(dim == nil ? 0.78 : 1)
            } else {
                TrackSlider(playhead: player.playhead, total: Double(player.current?.duration ?? 0), rest: T.playerTrack) { player.seek(to: $0) }
                HStack(spacing: 0) {
                    ScrubTime(shell: shell, side: .elapsed)
                    Spacer(minLength: T.px(8))
                    HStack(spacing: T.px(10)) {
                        PrivateBadge(player: player)
                        WaitingBadge(player: player)
                        SleepBadge(player: player)
                        QualityBadge(shell: shell)
                    }
                    Spacer(minLength: T.px(8))
                    ScrubTime(shell: shell, side: .end)
                }
                .font(.navia(T.textSM).monospacedDigit())
                .playerDim(dim)
                .opacity(dim == nil ? 0.78 : 1)
            }
        }
    }
}

/// A time beside a scrubber: elapsed, or at the end the length or what's left (`timeShowsRemaining`); a click switches it.
struct ScrubTime: View {
    enum Side { case elapsed, end }
    let shell: ShellModel
    let side: Side

    var body: some View {
        let remaining = shell.timeShowsRemaining
        Button { shell.timeShowsRemaining.toggle() } label: {
            PlayheadReader(playhead: shell.player.playhead, key: text) { Text(text($0)).contentShape(Rectangle()) }
        }
        .buttonStyle(PressStyle(pill: true, key: side == .elapsed ? "time-elapsed" : "time-end"))
        .help(remaining ? L("Show song length") : L("Show remaining time"))
    }

    private func text(_ seconds: Double) -> String { side == .elapsed ? clock(seconds) : Self.endText(shell, at: seconds) }

    static func endText(_ shell: ShellModel, at seconds: Double) -> String {
        let total = Double(shell.player.current?.duration ?? 0)
        return shell.timeShowsRemaining ? "\u{2212}" + clock(max(0, total - seconds)) : clock(total)
    }
}

struct PrivateBadge: View {
    let player: any PlayerViewModel
    var body: some View {
        if player.privateMode {
            HStack(spacing: T.px(4)) {
                Image(systemName: "eye.slash").font(.system(size: T.playerStateGlyph))
                Text(L("Private"))
            }
            .font(.navia(T.textXS))
            .opacity(0.8)
            .padding(.leading, T.px(8))
            .help(L("Private mode is on. Plays aren't counted or scrobbled."))
        }
    }
}

/// Beside the time while playback has run out of audio and is holding its place for the server.
struct WaitingBadge: View {
    let player: any PlayerViewModel
    var body: some View {
        if player.isWaitingForServer {
            Text(L("Waiting for server"))
                .font(.navia(T.textXS))
                .opacity(0.8)
                .padding(.leading, T.px(8))
                .help(L("The server can't be reached. Playback picks up when it's back."))
        }
    }
}

struct VolumeRow: View {
    let player: any PlayerViewModel
    @Environment(\.playerDim) private var dim
    var body: some View {
        HStack(spacing: T.px(6)) {
            // The icon takes the dimmer step; the level keeps the bright one.
            IconButton(symbol: volumeSymbol(player), label: player.isMuted ? L("Unmute") : L("Mute"), size: T.playerVolumeGlyph, level: volumeLevel(player)) { player.isMuted.toggle() }.playerDim(dim)
            // on AirPlay the slider drives the receiver's own volume.
            let receiver = AirPlayModel.shared.active
            TrackSlider(value: player.isMuted ? 0 : player.volume, total: 100, rest: T.playerTrack, onWheel: { player.stepVolume($0) }) { player.setVolumeFromSlider($0) }
                .accessibilityLabel(receiver.map { L("Volume on {device}", ["device": $0.name]) } ?? L("Volume"))
                .help(receiver.map { L("Volume on {device}", ["device": $0.name]) } ?? "")
        }
    }
}

private let volumeWheelStep: Double = 5

extension PlayerViewModel {
    func setVolumeFromSlider(_ value: Double) {
        volume = value
        if value > 0 { isMuted = false }
    }

    /// One wheel step is 5 of 100.
    func stepVolume(_ steps: Int) { setVolumeFromSlider(min(100, max(0, volume + Double(steps) * volumeWheelStep))) }
}

private func volumeSymbol(_ player: any PlayerViewModel) -> String {
    player.isMuted || player.volume == 0 ? "speaker.slash.fill" : "speaker.wave.3.fill"
}

/// the waves light up one by one as the volume rises.
private func volumeLevel(_ player: any PlayerViewModel) -> Double { player.isMuted ? 0 : player.volume / 100 }

struct FavoriteButton: View {
    let player: any PlayerViewModel
    var body: some View {
        if player.favoritesOn {
            IconButton(symbol: "heart", label: L("Favorite"), active: player.current?.isFavorite ?? false, disabled: player.station != nil, pop: true) { player.toggleFavorite() }
        }
    }
}

struct TrackMenuButton: View {
    let shell: ShellModel
    var body: some View {
        MenuIconButton(symbol: "ellipsis", label: L("More")) { playerMenu(shell) }
    }
}

/// The player's menu, from More or a right-click on the song: the song's actions, then the player's.
@MainActor func playerMenu(_ shell: ShellModel) -> [MenuEntry] {
    let player = shell.player
    var entries: [MenuEntry]
    if player.station != nil {
        entries = [MenuEntry(title: L("Stop Station")) { player.stopStation() }]
    } else if let song = player.current {
        entries = SongMenu.single(song, shell: shell)
    } else {
        entries = []
    }
    if player.station == nil, let entry = player.currentRecommended, let home = shell.recommendationHome {
        entries.insert(contentsOf: [MenuEntry(title: L("Add to {name}", ["name": home]), symbol: "plus") { shell.keepRecommended(entry) }, .divider], at: 0)
    }
    entries.append(.divider)
    entries.append(MenuEntry(title: L("Mini Player"), shortcut: MiniPlayer.shortcutKey, shortcutModifiers: MiniPlayer.shortcutModifiers) { MiniPlayer.shared.open(shell: shell) })
    entries.append(MenuEntry(title: L("Sleep Timer"), submenu: sleepTimerEntries(player), symbol: "moon.zzz"))
    entries.append(MenuEntry(title: L("Private Mode"), checked: player.privateMode) { player.privateMode.toggle() })
    return entries
}

private let noStationModes = "Stations can't be shuffled or repeated"

/// The player's plain icon button. Dim when off, the accent with a dot under the glyph when on. `badge` is repeat
/// one's "1". `help` replaces the label as the tooltip, to say why it's disabled.
struct ModeButton: View {
    let symbol: String
    let label: String
    let size: CGFloat
    let on: Bool
    var lit = false
    var badge = false
    var sparkle = false
    let accent: RGBA
    let onAccent: RGBA
    let disabled: Bool
    var help: String? = nil
    /// the button's square when it differs from the glyph plus margin (the bottom bar).
    var box: CGFloat? = nil
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        let box = box ?? size + T.px(12)
        Button(action: action) {
            ZStack {
                if sparkle {
                    ShuffleGlyph(smart: true, size: size * 0.78, weight: T.glyphWeight)
                } else {
                    Image(systemName: symbol).font(.system(size: size * 0.78, weight: T.glyphWeight))
                }
                if on {
                    Circle().frame(width: T.modeDot, height: T.modeDot).frame(maxHeight: .infinity, alignment: .bottom)
                }
                if badge {
                    Text("1")
                        .font(.navia(T.modeBadgeText, T.glyphWeight).monospacedDigit())
                        .foregroundStyle(onAccent.color)
                        .frame(minWidth: T.px(13), minHeight: T.px(13))
                        .padding(.horizontal, T.px(2))
                        .background(Capsule().fill(accent.color))
                        .fixedSize()
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                        .padding(.top, T.px(1))
                }
            }
            .frame(width: box, height: box)
            .foregroundStyle(on || lit ? AnyShapeStyle(accent.color) : AnyShapeStyle(.controlInk))
            .animation(T.toggle, value: on)
            .animation(T.toggle, value: lit)
            .animation(T.toggle, value: badge)
            .contentShape(Rectangle())
        }
        .buttonStyle(HoverBrightenStyle(key: label, glyph: size * 0.78))
        .opacity(disabled ? T.modeDisabled : on || lit || hovering ? 1 : T.modeRest)
        .animation(T.toggle, value: on)
        .animation(T.toggle, value: lit)
        .disabled(disabled)
        .onHover { hovering = $0 }
        .help(help ?? label)
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

struct SmartSparkle: View {
    let size: CGFloat
    var body: some View {
        Image(systemName: "sparkle")
            .font(.system(size: size * T.smartSparkle, weight: T.glyphWeight))
            .offset(x: size * T.smartSparkleOut, y: -size * T.smartSparkleOut)
    }
}

struct ShuffleGlyph: View {
    let smart: Bool
    let size: CGFloat
    var weight: Font.Weight = T.symbolWeight
    var body: some View {
        Image(systemName: "shuffle").font(.system(size: size, weight: weight))
            .overlay(alignment: .topTrailing) { if smart { SmartSparkle(size: size) } }
    }
}

struct RecommendedMark: View {
    let accent: RGBA

    var body: some View {
        Image(systemName: "sparkle").font(.system(size: T.recommendedGlyph, weight: T.inlineGlyphWeight))
            .foregroundStyle(accent.color)
            .padding(.trailing, T.recommendedGap)
            .fixedSize()
            .help(L("Recommended"))
            .accessibilityLabel(L("Recommended"))
    }
}

@MainActor func sleepTimerEntries(_ player: any PlayerViewModel) -> [MenuEntry] {
    let now = player.sleepTimer
    var entries = [(15, N_("15 Minutes")), (30, N_("30 Minutes")), (45, N_("45 Minutes")), (60, N_("1 Hour"))].map { minutes, title in
        let timer = SleepTimerChoice.after(ms: UInt64(minutes) * 60_000)
        return MenuEntry(title: L(title), checked: now == timer) { player.setSleepTimer(timer) }
    }
    if player.station == nil {
        entries.append(MenuEntry(title: L("End of Song"), checked: now == .endOfSong) { player.setSleepTimer(.endOfSong) })
        entries.append(MenuEntry(title: L("End of Album"), checked: now == .endOfAlbum) { player.setSleepTimer(.endOfAlbum) })
    }
    if now != nil {
        entries.append(.divider)
        entries.append(MenuEntry(title: L("Off")) { player.setSleepTimer(nil) })
    }
    return entries
}

struct SleepBadge: View {
    let player: any PlayerViewModel
    @State private var hovering = false
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.motionLive) private var live

    var body: some View {
        if player.sleepTimer != nil {
            TimelineView(.seconds(live: live)) { _ in
                HStack(spacing: T.px(4)) {
                    Image(systemName: "moon.zzz").font(.system(size: T.playerStateGlyph))
                    if let ms = player.sleepRemainingMs() { Text(clock(Double((ms + 999) / 1000))).monospacedDigit() }
                }
            }
            .font(.navia(T.textXS))
            .padding(.horizontal, T.sleepBadgePad)
            .frame(height: T.sleepBadgeH)
            .background(HoverFillBackground(on: hovering))
            .padding(.horizontal, -T.sleepBadgePad)
            .opacity(hovering ? 1 : 0.8)
            .contentShape(Capsule())
            .overlay { if !isSnapshot { MenuHitArea(entries: { sleepTimerEntries(player) }) } }
            .onHover { hovering = $0 }
            .help(L("Sleep Timer"))
            .accessibilityLabel(L("Sleep Timer"))
            .accessibilityAddTraits(.isButton)
        }
    }
}


struct ShuffleButton: View {
    let shell: ShellModel
    let size: CGFloat
    var box: CGFloat? = nil
    /// the queue's Next from heading: it orders the waiting list, so it stays live during a station.
    var list = false
    var body: some View {
        let player = shell.player
        let mode = player.shuffleMode
        let locked = player.station != nil && !list
        ModeButton(symbol: "shuffle", label: mode.title, size: size, on: mode != .off, sparkle: mode == .smart, accent: shell.theme.accentSoft, onAccent: shell.theme.onAccent,
                   disabled: locked, help: locked ? L(noStationModes) : nil, box: box) { player.cycleShuffle() }
    }
}

struct RepeatButton: View {
    let shell: ShellModel
    let size: CGFloat
    var box: CGFloat? = nil
    var body: some View {
        let player = shell.player
        ModeButton(symbol: "repeat", label: player.repeatMode.title, size: size, on: player.repeatMode != .off, badge: player.repeatMode == .one,
                   accent: shell.theme.accentSoft, onAccent: shell.theme.onAccent, disabled: player.station != nil,
                   help: player.station != nil ? L(noStationModes) : nil, box: box) { player.repeatMode = player.repeatMode.next }
    }
}

/// Previous or next. `box` sets the button's square when it differs from the glyph plus margin (the mini player).
struct SkipButton: View {
    let symbol: String
    let size: CGFloat
    let label: String
    var disabled = false
    var box: CGFloat? = nil
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: symbol).font(.system(size: size * 0.8)).frame(width: box ?? size + 8, height: box ?? size + 8).contentShape(Rectangle())
        }
        .buttonStyle(HoverGrowStyle(key: label, glyph: size * 0.8))
        .disabled(disabled)
        .opacity(disabled ? T.modeDisabled : 1)
        .help(disabled ? L("Stations can't be skipped") : label)
        .accessibilityLabel(label)
    }
}

struct PlayPauseButton: View {
    let player: any PlayerViewModel
    let size: CGFloat
    var box: CGFloat? = nil
    var body: some View {
        Button { player.togglePlayPause() } label: {
            Image(systemName: player.isPlaying ? "pause.fill" : "play.fill")
                .font(.system(size: size * 0.8))
                .contentTransition(.opacity)
                .animation(T.easeOut(T.pressSwap), value: player.isPlaying)
                .frame(width: box ?? size + 6, height: box ?? size + 6)
                .contentShape(Rectangle())
        }
        .buttonStyle(HoverGrowStyle(key: "PlayPause", glyph: size * 0.8))
        .help(player.isPlaying ? L("Pause") : L("Play"))
        .accessibilityLabel(player.isPlaying ? L("Pause") : L("Play"))
    }
}

/// the strip between the bar and the window's bottom edge, blurred, shaped as the bar carried down to the edge.
struct BarUnderBlur: View {
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        if !isSnapshot {
            EdgeBlurView(edge: .bottom, radius: T.barUnderBlur, fade: T.barUnderBlurFade, corner: T.barR)
                .frame(height: T.barUnderBlurH)
                .frame(maxWidth: T.barW)
                .padding(.horizontal, T.panelGap)
                .allowsHitTesting(false)
        }
    }
}

struct BarGlow: View {
    let cover: URL?
    let tintHex: String?
    @State private var held: [RGBA]?

    var body: some View {
        let single = [Tint(hex: tintHex).barGlow]
        let known = cover.flatMap { PlaylistTints.shared.cachedPalette($0) }
        BarGlowLayer(colors: known.map { $0.isEmpty ? single : $0 } ?? held ?? single, still: Motion.shared.reduced)
            .frame(height: T.barInset + T.barH + T.barGlowRise)
            .padding(.horizontal, -T.barGlowSpill)
            .frame(maxWidth: T.barW)
            .padding(.horizontal, T.panelGap)
            .allowsHitTesting(false)
            .task(id: cover) {
                guard let cover else { held = nil; return }
                if let found = await PlaylistTints.shared.readPalette(cover) { held = found.isEmpty ? single : found }
            }
    }
}

private struct BarGlowLayer: NSViewRepresentable {
    let colors: [RGBA]
    let still: Bool

    func makeNSView(context: Context) -> BarGlowView { BarGlowView() }

    func updateNSView(_ view: BarGlowView, context: Context) { view.show(colors, still: still) }
}

final class BarGlowView: NSView {
    private let blend = CAGradientLayer()
    private let dome = CALayer()
    private var domeSize: CGSize = .zero
    private var colors: [RGBA] = []
    private var still = false

    init() {
        super.init(frame: .zero)
        wantsLayer = true
        blend.startPoint = CGPoint(x: 0, y: 0.5)
        blend.endPoint = CGPoint(x: 1, y: 0.5)
        blend.opacity = Float(T.barGlowStrength)
        dome.contentsGravity = .resize
        blend.mask = dome
        layer?.addSublayer(blend)
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        blend.frame = bounds
        dome.frame = blend.bounds
        if bounds.size != domeSize {
            domeSize = bounds.size
            dome.contents = Self.domeMask(bounds.size)
        }
        CATransaction.commit()
    }

    static func strength(x: CGFloat, y: CGFloat, size: CGSize) -> CGFloat {
        let half = size.width / 2, side = min(T.barGlowSide, half)
        let u = max(0, abs(x - half) - (half - side)) / max(side, 1)
        let v = y / max(size.height, 1)
        return pow(max(0, 1 - (u * u + v * v).squareRoot()), T.barGlowFalloff)
    }

    private static func domeMask(_ size: CGSize) -> CGImage? {
        let w = max(1, Int((size.width / T.barGlowMaskStep).rounded(.up))), h = max(1, Int((size.height / T.barGlowMaskStep).rounded(.up)))
        guard let context = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.alphaOnly.rawValue),
              let data = context.data?.bindMemory(to: UInt8.self, capacity: w * h) else { return nil }
        for row in 0..<h {
            let y = (CGFloat(h - row) - 0.5) / CGFloat(h) * size.height
            for col in 0..<w {
                let x = (CGFloat(col) + 0.5) / CGFloat(w) * size.width
                data[row * w + col] = UInt8((strength(x: x, y: y, size: size) * 255).rounded())
            }
        }
        return context.makeImage()
    }

    func show(_ next: [RGBA], still: Bool) {
        guard next != colors || still != self.still || blend.colors == nil else { return }
        let fades = blend.colors != nil && next != colors && !Motion.isReduced
        let restart = next.count != colors.count || still != self.still
        colors = next
        self.still = still
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if fades {
            let fade = CATransition()
            fade.type = .fade
            fade.duration = T.tintFade
            fade.timingFunction = CAMediaTimingFunction(name: .easeOut)
            blend.add(fade, forKey: "swap")
        }
        blend.colors = (next.count == 1 ? next + next : next).map(\.ns.cgColor)
        blend.locations = next.count == 1 ? nil : Self.stops(next.count, at: nil)
        if restart { drift() }
        CATransaction.commit()
    }

    private func drift() {
        blend.removeAnimation(forKey: "drift")
        guard !still, colors.count > 1 else { return }
        let period = T.barGlowDriftPeriod, steps = T.barGlowDriftSteps
        let move = CAKeyframeAnimation(keyPath: "locations")
        move.values = (0...steps).map { Self.stops(colors.count, at: period * Double($0) / Double(steps)) }
        move.duration = period
        move.repeatCount = .infinity
        move.calculationMode = .linear
        move.timeOffset = CACurrentMediaTime().truncatingRemainder(dividingBy: period)
        move.preferredFrameRateRange = CAFrameRateRange(minimum: T.barGlowDriftRate, maximum: T.barGlowDriftRate, preferred: T.barGlowDriftRate)
        move.isRemovedOnCompletion = false
        blend.add(move, forKey: "drift")
    }

    static func stops(_ count: Int, at time: Double?) -> [NSNumber] {
        (0..<count).map { i in
            let rest = T.barGlowSpreadStart + T.barGlowSpread * Double(i) / Double(count - 1)
            let swing = time.map { T.barGlowDriftReach * sin($0 * 2 * .pi / T.barGlowDriftPeriod + Double(i) * T.barGlowDriftPhase) } ?? 0
            return NSNumber(value: min(1, max(0, rest + swing)))
        }
    }
}

struct PlayerBar: View {
    let shell: ShellModel
    let canDock: Bool
    /// how far it's in as it slides up from below the window, 0 to 1.
    var shown: CGFloat = 1
    @State private var volumeHover = BarVolumeHover()
    @State private var barScrubHover = false
    @State private var barScrubWait: Task<Void, Never>?
    @State private var barArtHover = false
    private var player: any PlayerViewModel { shell.player }

    var body: some View {
        ZStack(alignment: .bottom) {
            BarUnderBlur()
                .opacity(shown)
            BarGlow(cover: player.current?.artworkURL, tintHex: player.current?.tintHex)
                .opacity(shown)

            GeometryReader { geo in
                let fit = BarFit(width: geo.size.width / T.scale, canDock: canDock, heart: player.favoritesOn)
                bar(drop: !fit.modes ? 3 : !fit.optional ? 2 : !fit.extras ? 1 : 0, compact: !fit.side)
                    // Centered above the play controls, outside the bar's glass so it stays clickable.
                    .overlayPreferenceValue(BarTransportAnchor.self) { anchor in
                        GeometryReader { geo in
                            if let anchor {
                                PlayerChipSlot(player: player, overBar: true)
                                    .fixedSize()
                                    .frame(maxWidth: T.chipAboveMaxW)
                                    // A zero-size frame the chip hangs above, centered on it.
                                    .frame(width: 0, height: 0, alignment: .bottom)
                                    .position(x: geo[anchor].midX, y: -T.chipAboveGap)
                            }
                        }
                    }
            }
            .frame(height: T.barH)
            .frame(maxWidth: T.barW)
            .padding(.horizontal, T.panelGap)
            .padding(.bottom, T.barInset)
            .offset(y: (T.barH + T.barInset) * (1 - shown))
        }
        .frame(maxWidth: .infinity)
        .environment(\.activeFills, true)
        .environment(\.springPress, true)
        // the first click on an inactive window presses the control at once.
        .allowsWindowActivationEvents(true)
        .overlayPreferenceValue(BarVolumeAnchor.self) { anchor in
            GeometryReader { geo in
                if let anchor, volumeHover.open {
                    let frame = geo[anchor]
                    BarVolumePanel(player: player, hover: volumeHover)
                        .offset(x: frame.midX - BarVolumePanel.width / 2, y: frame.minY - BarVolumePanel.height)
                }
            }
        }
    }

    private func openExpanded(_ view: PlayerView? = nil) {
        if let view { shell.playerView = view }
        shell.setExpanded(true)
    }

    /// Lyrics and Queue open the docked player on that view. A window too narrow to dock opens them full screen.
    private func openSide(_ view: PlayerView) {
        guard canDock else { openExpanded(view); return }
        shell.playerView = view
        shell.playerMode = .dock
    }

    /// Narrow bars drop extras in order: 1 Output and More, 2 heart and volume, 3 shuffle and repeat.
    private func bar(drop: Int, compact: Bool) -> some View {
        // the bar is neutral, never the cover tint.
        let fg = T.tOnArt.color, dim = T.barInk.color
        return CenteredRow(gap: T.barPad) {
            // over the progress line it rises and the times show over the rows, blurred behind them.
            let timesShown = player.station == nil && barScrubHover
            // the line's slot is taller than the line, so it overlaps upward by its empty half.
            VStack(alignment: .leading, spacing: T.barLineGap - (T.scrubSlot - T.barScrubRest) / 2) {
                ZStack(alignment: .bottomLeading) {
                    HStack(spacing: T.barInfoPad) {
                        Button { openExpanded() } label: {
                            Swap(key: player.current?.id, kind: .song) {
                                ArtworkView(url: player.current?.artworkURL, kind: player.station == nil ? .album : .station)
                            }
                                .frame(width: T.barArt, height: T.barArt)
                                .overlay {
                                    ArtOverlay(shown: barArtHover) {
                                        Image(systemName: "arrow.down.left.and.arrow.up.right").font(.system(size: T.barArtExpand, weight: T.glyphWeight))
                                    }
                                }
                                .clipShape(RoundedRectangle(cornerRadius: T.barArtR, style: .continuous))
                                .scaleEffect(barArtHover ? T.barArtGrow : 1)
                                .animation(T.hover(barArtHover), value: barArtHover)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .onHover { barArtHover = $0 }
                        .help("\(L("Expand player")) (⇧⌘F)")
                        .accessibilityLabel(L("Expand player"))
                        Swap(key: player.current?.id, kind: .song, alignment: .leading) {
                        VStack(alignment: .leading, spacing: T.px(1)) {
                            HStack(spacing: T.px(10)) {
                                MarqueeText { HStack(spacing: 0) {
                                    if let song = player.current {
                                        LinkedText(pieces: [LinkPiece.title(song)], shell: shell).font(.navia(T.textMD, T.barTitleWeight)).foregroundStyle(T.barTitle.color).layoutPriority(1)
                                        if song.isExplicit { ExplicitMark(size: T.textMD).padding(.leading, T.textMD * ExplicitMark.gap) }
                                    }
                                } }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                if player.station != nil { LiveTag().foregroundStyle(dim) }
                                SleepBadge(player: player).foregroundStyle(dim)
                                QualityBadge(shell: shell, bar: true, glyphOnly: drop >= 1).foregroundStyle(dim)
                                PrivateBadge(player: player).foregroundStyle(dim)
                                WaitingBadge(player: player).foregroundStyle(dim)
                                OutputBadge(shell: shell, compact: true, glyphOnly: drop >= 1).foregroundStyle(dim)
                            }
                            if let song = player.current, !song.artist.isEmpty {
                                MarqueeText {
                                    HStack(spacing: 0) {
                                        if player.currentRecommended != nil { RecommendedMark(accent: shell.theme.accentSoft) }
                                        LinkedText(pieces: LinkPiece.artist(song), shell: shell)
                                    }
                                }
                                .font(.navia(T.textSM))
                                .foregroundStyle(dim)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                        }
                        .lineLimit(1)
                        // the artwork sets the block's height, so it and the line end up equally far from the bar's edges.
                        .frame(height: T.barArt)
                        .rightClickMenu { playerMenu(shell) }
                    }
                    .blur(radius: timesShown ? T.barRowsBlur : 0)
                    .opacity(timesShown ? T.barRowsDim : 1)
                    .allowsHitTesting(!timesShown)
                    if player.station == nil {
                        HStack(spacing: T.px(12)) {
                            ScrubTime(shell: shell, side: .elapsed).lineLimit(1).fixedSize()
                            Spacer(minLength: 0)
                            HStack(spacing: T.px(10)) {
                                SleepBadge(player: player)
                                QualityBadge(shell: shell, bar: true)
                            }
                            Spacer(minLength: 0)
                            ScrubTime(shell: shell, side: .end).lineLimit(1).fixedSize()
                        }
                        .font(.navia(T.textSM).monospacedDigit())
                        .foregroundStyle(dim)
                        .opacity(timesShown ? 1 : 0)
                        .offset(y: timesShown ? -T.barScrubRise : 0)
                        .allowsHitTesting(timesShown)
                    }
                }
                .animation(T.reveal(timesShown), value: timesShown)
                if player.station != nil {
                    // in the progress line's slot, its "Live" tag in the title row.
                    Capsule().fill(dim).opacity(T.liveLine).frame(height: T.barScrubRest).frame(height: T.scrubSlot)
                } else {
                    // hover is tracked on the unmoved slot, so the rise can't carry the line out from under the pointer.
                    ZStack {
                        TrackSlider(playhead: player.playhead, total: Double(player.current?.duration ?? 0), rest: T.barTrack, grows: true, raised: timesShown) { player.seek(to: $0) }
                            .playerInk(fg)
                            .offset(y: timesShown ? -T.barScrubRise : 0)
                            .animation(T.reveal(timesShown), value: timesShown)
                    }
                    .padding(.top, T.barScrubReach)
                    .contentShape(Rectangle())
                    .onHover { over in
                        barScrubWait?.cancel()
                        // A short wait, so passing over the line on the way to the artwork doesn't raise it.
                        if over { barScrubWait = Task { try? await Task.sleep(for: .seconds(T.barScrubDelay)); if !Task.isCancelled { barScrubHover = true } } }
                    }
                    .padding(.top, -T.barScrubReach)
                }
            }
            .padding(.top, T.barArtTop)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            // once raised, the line stays up while the pointer is anywhere over the block, so the times can be reached.
            .onHover { if !$0 { barScrubWait?.cancel(); barScrubHover = false } }
            .padding(.leading, T.barArtLead)
        } center: {
            HStack(spacing: 0) {
                if drop < 3 { ShuffleButton(shell: shell, size: T.barMode, box: T.barTransportBox) }
                SkipButton(symbol: "backward.fill", size: T.barSkip, label: L("Previous"), disabled: player.station != nil, box: T.barTransportBox) { player.previous() }
                PlayPauseButton(player: player, size: T.barPlay, box: T.barPlayBox)
                SkipButton(symbol: "forward.fill", size: T.barSkip, label: L("Next"), disabled: player.station != nil, box: T.barTransportBox) { player.next() }
                if drop < 3 { RepeatButton(shell: shell, size: T.barMode, box: T.barTransportBox) }
            }
            .foregroundStyle(fg)
            .anchorPreference(key: BarTransportAnchor.self, value: .bounds) { $0 }
        } trailing: {
            HStack(spacing: T.barIconGap) {
                if !compact {
                    if drop < 1 { TrackMenuButton(shell: shell) }
                    if drop < 2 {
                        FavoriteButton(player: player)
                        Spacer().frame(width: T.barGroupGap)
                    }
                    if drop < 1 { OutputButton(shell: shell, size: T.barIcon) }
                    if drop < 2 {
                        BarVolumeButton(player: player, hover: volumeHover)
                        Spacer().frame(width: T.barGroupGap)
                    }
                    let hasLyrics = player.mayHaveLyrics && player.station == nil
                    IconButton(symbol: "quote.bubble", label: hasLyrics ? L("Lyrics") : L("No lyrics for this song"), disabled: !hasLyrics) { openSide(.lyrics) }
                    IconButton(symbol: "list.bullet", label: L("Queue")) { openSide(.queue) }
                        .songDropTarget(.queueEnd("bar"), shell: shell)
                    MiniPlayerButton(shell: shell)
                    if canDock {
                        IconButton(symbol: "rectangle.righthalf.inset.filled", label: L("Dock on the right")) { shell.playerMode = .dock }
                    }
                }
            }
            // The side buttons take the bar's ink, like the transport.
            .foregroundStyle(fg)
            .environment(\.iconButtonSize, IconButtonSize(glyph: T.barIcon, width: T.barIconBox, height: T.barIconBox))
            .padding(.trailing, T.barPad)
            .frame(maxWidth: .infinity, alignment: .trailing)
        }
        .frame(maxHeight: .infinity)
        .plainGlass(Capsule(), flat: T.floatGlass)
        .shadow(T.shadowFloat)
    }
}

/// What a bar `width` (design px) wide shows. The play controls sit at the exact center, so the right group must fit
/// in half of what's left. Extras drop in order (Output and More, heart and volume, shuffle and repeat, then the
/// whole group) at fixed widths, or sooner if they don't fit. Matches GPUI's `bar_fit`.
struct BarFit {
    let extras: Bool, optional: Bool, modes: Bool, side: Bool

    /// `heart`: the server has favorites, so the optional group holds the heart beside the volume.
    init(width: CGFloat, canDock: Bool, heart: Bool) {
        // the bar's tokens in design px, as `width`.
        let icon = (T.barIconBox + T.barIconGap) / T.scale, spacer = T.barGroupGap / T.scale, pad = T.barPad / T.scale
        let box = T.barTransportBox / T.scale, play = T.barPlayBox / T.scale
        let base = (canDock ? 4 : 3) * icon
        func right(extras: Bool, optional: Bool) -> CGFloat {
            base + (optional ? (heart ? 2 : 1) * icon + 2 * spacer : 0) + (extras ? 2 * icon : 0) + pad
        }
        func transport(_ modes: Bool) -> CGFloat { 2 * box + play + (modes ? 2 * box : 0) }
        func fits(_ right: CGFloat, _ modes: Bool) -> Bool { right <= (width - transport(modes) - 2 * pad) / 2 }
        modes = width > 600 && fits(right(extras: false, optional: false), true)
        extras = width > 880 && fits(right(extras: true, optional: true), modes)
        optional = width > 760 && fits(right(extras: false, optional: true), modes)
        side = width > 430 && fits(right(extras: false, optional: false), modes)
    }
}

/// `center` sits at the exact middle, the sides share what's left. A side may be empty.
struct CenteredRow<Leading: View, Center: View, Trailing: View>: View {
    let gap: CGFloat
    @ViewBuilder let leading: Leading
    @ViewBuilder let center: Center
    @ViewBuilder let trailing: Trailing

    var body: some View {
        // each slot is one view even when its content is empty, so the layout always gets three.
        CenteredRowLayout(gap: gap) {
            ZStack(alignment: .leading) { leading }
            ZStack { center }
            ZStack(alignment: .trailing) { trailing }
        }
    }
}

private struct CenteredRowLayout: Layout {
    let gap: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let height = proposal.height ?? subviews.map { $0.sizeThatFits(.unspecified).height }.max() ?? 0
        return CGSize(width: proposal.width ?? 0, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count == 3 else { return }
        let middle = subviews[1].sizeThatFits(.unspecified)
        let side = ProposedViewSize(width: max(0, (bounds.width - middle.width) / 2 - gap), height: bounds.height)
        subviews[0].place(at: CGPoint(x: bounds.minX, y: bounds.midY), anchor: .leading, proposal: side)
        subviews[1].place(at: CGPoint(x: bounds.midX, y: bounds.midY), anchor: .center, proposal: ProposedViewSize(middle))
        subviews[2].place(at: CGPoint(x: bounds.maxX, y: bounds.midY), anchor: .trailing, proposal: side)
    }
}

/// The output picker: this Mac's devices, then AirPlay receivers. Devices are read on hover, so newly plugged
/// headphones show up. While a receiver is the output the glyph is AirPlay's, in the accent once it plays.
private struct OutputButton: View {
    let shell: ShellModel
    let size: CGFloat

    var body: some View {
        let receiver = shell.airplay.active
        let playing = receiver?.state == .playing
        MenuIconButton(symbol: receiver == nil ? "laptopcomputer" : AirPlayGlyph.symbol,
                       label: receiver.map { L("Output: {device}", ["device": $0.name]) } ?? L("Output"),
                       size: size, tint: playing ? shell.theme.accent.color : nil, live: true,
                       opened: { shell.airplay.menuOpened() }) {
            shell.outputMenu()
        }
            .task { shell.loadOutputs() }
            .onHover { if $0 { shell.loadOutputs(refresh: true) } }
    }
}

/// the bar's speaker and its panel; `PlayerBar` draws the panel outside the bar's glass, which clips hit testing.
@MainActor @Observable private final class BarVolumeHover {
    private(set) var open = false
    @ObservationIgnored private var closing: Task<Void, Never>?

    /// Stays open briefly after the pointer leaves, so it can travel between the speaker and the panel.
    func hover(_ over: Bool) {
        closing?.cancel()
        closing = nil
        if over { open = true; return }
        closing = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(180))
            guard !Task.isCancelled else { return }
            self?.open = false
        }
    }
}

/// Where the bar's play controls are, so the player chip can sit centered above them.
private struct BarTransportAnchor: PreferenceKey {
    static var defaultValue: Anchor<CGRect>? { nil }
    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) { value = value ?? nextValue() }
}

private struct BarVolumeAnchor: PreferenceKey {
    static var defaultValue: Anchor<CGRect>? { nil }
    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) { value = value ?? nextValue() }
}

/// The bar's speaker. Hover opens the slider above it, and a click mutes.
private struct BarVolumeButton: View {
    let player: any PlayerViewModel
    let hover: BarVolumeHover

    var body: some View {
        IconButton(symbol: volumeSymbol(player), label: player.isMuted ? L("Unmute") : L("Mute"), level: volumeLevel(player)) { player.isMuted.toggle() }
            .anchorPreference(key: BarVolumeAnchor.self, value: .bounds) { $0 }
            .onHover(perform: hover.hover)
    }
}

/// The slider panel above the speaker, including the gap down to it, so the pointer can cross without closing it.
private struct BarVolumePanel: View {
    let player: any PlayerViewModel
    let hover: BarVolumeHover
    static var width: CGFloat { T.px(170) }
    static var height: CGFloat { T.px(38) + gap }
    private static var gap: CGFloat { T.px(14) }

    var body: some View {
        TrackSlider(value: player.isMuted ? 0 : player.volume, total: 100, onWheel: { player.stepVolume($0) }) { player.setVolumeFromSlider($0) }
            .foregroundStyle(T.barInk.color)
            .frame(width: T.px(138))
            .padding(.horizontal, T.px(16))
            .padding(.vertical, T.px(12))
            .floatPanel()
            .padding(.bottom, Self.gap)
            .frame(width: Self.width, height: Self.height)
            .contentShape(Rectangle())
            .onHover(perform: hover.hover)
    }
}

/// "Live" where a station's times would be.
struct LiveTag: View {
    var body: some View {
        Text(L("Live")).font(.navia(T.textSM, T.labelWeight)).lineLimit(1).fixedSize()
    }
}

private extension View {
    /// Applies the player's dimmer ink when there is one.
    @ViewBuilder func playerDim(_ dim: Color?) -> some View {
        if let dim { foregroundStyle(dim) } else { self }
    }
}

/// the full screen player's button (⇧⌘F): its glyph and label say whether it enters or leaves.
struct FullScreenButton: View {
    let shell: ShellModel
    var size: CGFloat = T.px(17)
    var body: some View {
        let on = shell.expanded
        IconButton(symbol: on ? "arrow.up.right.and.arrow.down.left" : "arrow.down.left.and.arrow.up.right",
                   label: on ? L("Collapse player") : L("Expand player"), size: size,
                   help: "\(on ? L("Collapse player") : L("Expand player")) (⇧⌘F)") { shell.setExpanded(!on) }
            .contentTransition(.symbolEffect(.replace))
    }
}

struct CoverVideoButton: View {
    let shell: ShellModel
    let size: CGFloat
    var body: some View {
        let on = shell.expandedVideo
        IconButton(symbol: on ? "play.rectangle.fill" : "play.rectangle", label: on ? L("Show cover") : L("Show video"), size: size) {
            withAnimation(T.ease(T.motionReveal)) { shell.expandedVideo.toggle() }
        }
        .contentTransition(.symbolEffect(.replace))
    }
}

struct MiniPlayerButton: View {
    let shell: ShellModel
    var size: CGFloat = T.px(17)
    var body: some View {
        IconButton(symbol: MiniPlayer.symbol, label: L("Mini Player"), size: size, help: "\(L("Mini Player")) (\(MiniPlayer.shortcutLabel))") {
            MiniPlayer.shared.open(shell: shell)
        }
    }
}
