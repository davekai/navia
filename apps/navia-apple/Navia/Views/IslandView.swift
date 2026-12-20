import AppKit
import NaviaCoreFFI
import SwiftUI

enum IslandMode { case rest, peek, open }

enum IslandCamera { case notch, hole, none }

/// Where an island sits on one screen, in global coordinates: hung from a notch, or a capsule in the menu bar of a
/// screen without a camera. A hole camera gets no island.
struct IslandPlace: Equatable {
    let screen: CGRect
    let camera: IslandCamera
    let cameraBox: CGRect
    /// The menu bar's height on this screen, which a capsule centers in.
    let bar: CGFloat
    /// at rest, the wings fold to the camera while menu bar items would sit under them.
    var folded = false
    /// the open island has a lyric line under the title (Settings > Island > Lyrics).
    var lyrics = true

    init(_ screen: NSScreen, lyrics: Bool = true) {
        let f = screen.frame
        let top = screen.safeAreaInsets.top
        let reported = f.maxY - screen.visibleFrame.maxY
        self.screen = f
        self.lyrics = lyrics
        bar = reported > 0 ? reported : T.islandMenuBarFallback
        // The areas beside the camera start at the screen's edges, so their widths place it in any coordinate space.
        if top > 0, let left = screen.auxiliaryTopLeftArea, let right = screen.auxiliaryTopRightArea {
            let minX = f.minX + left.width, maxX = f.maxX - right.width
            cameraBox = CGRect(x: minX, y: f.maxY - top, width: max(0, maxX - minX), height: top)
            camera = cameraBox.width >= T.islandNotchMinW ? .notch : .hole
        } else {
            cameraBox = CGRect(x: f.midX, y: f.maxY, width: 0, height: 0)
            camera = .none
        }
    }

    var hangs: Bool { camera == .notch }

    var drop: CGFloat { hangs ? 0 : max(0, (bar - T.islandCapsuleH) / 2) }

    var band: CGFloat { hangs ? cameraBox.height : T.islandCapsuleH }

    var middle: CGFloat { hangs ? cameraBox.width : T.islandCapsuleMid }

    func size(_ mode: IslandMode) -> CGSize {
        switch mode {
        case .rest: CGSize(width: middle + (folded && hangs ? 0 : T.islandWing * 2), height: band)
        case .peek: CGSize(width: max(T.islandPeekW, middle + T.islandWing * 2), height: hangs ? band + T.islandPeekLineH : band)
        case .open: CGSize(width: max(T.islandOpenW, middle + T.islandWing * 4), height: (hangs ? band : 0) + openBody)
        }
    }

    var openBody: CGFloat {
        let lyric = lyrics ? T.islandLyricH + T.islandOpenGap : 0
        return T.islandOpenTopGap + T.islandOpenArt + T.islandOpenGap + lyric + T.islandProgressH + T.islandButton + T.islandOpenPad
    }

    var restArt: CGFloat { hangs ? T.islandRestArt : T.islandCapsuleArt }
    var restArtR: CGFloat { hangs ? T.islandRestArtR : T.islandCapsuleArtR }

    func corner(_ mode: IslandMode) -> CGFloat {
        if mode == .open { return T.islandOpenCorner }
        return hangs ? T.islandRestCorner : size(mode).height / 2
    }

    /// Wide and tall enough for the open island and its glow, hung from the top edge on the camera.
    var panelFrame: CGRect {
        let open = size(.open)
        let w = (open.width + T.islandShoulder * 2 + T.islandGlowRoom * 2).rounded()
        let h = (drop + open.height + T.islandGlowRoom).rounded()
        return CGRect(x: (cameraBox.midX - w / 2).rounded(), y: screen.maxY - h, width: w, height: h)
    }

    var menuBar: IslandMenuBar { IslandMenuBar(screen: screen, camera: cameraBox, height: bar) }

    /// where the resting wings reach, folded or not.
    var wingsRect: CGRect {
        var open = self
        open.folded = false
        return open.hitRect(.rest)
    }

    func hitRect(_ mode: IslandMode) -> CGRect {
        let s = size(mode)
        return CGRect(x: cameraBox.midX - s.width / 2, y: screen.maxY - drop - s.height, width: s.width, height: s.height)
    }
}

/// A body hung from the top edge with concave shoulders, or, with no shoulder, a floating rounded box.
nonisolated struct IslandShape: Shape {
    var shoulder: CGFloat
    var corner: CGFloat

    var animatableData: AnimatablePair<CGFloat, CGFloat> {
        get { AnimatablePair(shoulder, corner) }
        set { shoulder = newValue.first; corner = newValue.second }
    }

    func path(in rect: CGRect) -> Path {
        guard shoulder > 0 else {
            return Path(roundedRect: rect, cornerRadius: min(corner, rect.height / 2, rect.width / 2), style: .continuous)
        }
        let s = shoulder
        let body = rect.insetBy(dx: s, dy: 0)
        let c = min(corner, body.height - s, body.width / 2)
        var p = Path()
        p.move(to: CGPoint(x: rect.minX, y: rect.minY))
        p.addLine(to: CGPoint(x: rect.maxX, y: rect.minY))
        p.addQuadCurve(to: CGPoint(x: body.maxX, y: rect.minY + s), control: CGPoint(x: body.maxX, y: rect.minY))
        p.addLine(to: CGPoint(x: body.maxX, y: body.maxY - c))
        p.addQuadCurve(to: CGPoint(x: body.maxX - c, y: body.maxY), control: CGPoint(x: body.maxX, y: body.maxY))
        p.addLine(to: CGPoint(x: body.minX + c, y: body.maxY))
        p.addQuadCurve(to: CGPoint(x: body.minX, y: body.maxY - c), control: CGPoint(x: body.minX, y: body.maxY))
        p.addLine(to: CGPoint(x: body.minX, y: rect.minY + s))
        p.addQuadCurve(to: CGPoint(x: rect.minX, y: rect.minY), control: CGPoint(x: body.minX, y: rect.minY))
        p.closeSubpath()
        return p
    }
}

/// Bars on their own points of a cycle while playing, held still under Reduce Motion or Low Power Mode, dots while paused.
struct LevelWave: View {
    let playing: Bool
    let height: CGFloat

    var body: some View {
        let moving = playing && !Motion.shared.reduced && !LowPower.shared.on
        TimelineView(.animation(paused: !moving)) { context in
            let t = moving ? context.date.timeIntervalSinceReferenceDate : 0
            HStack(spacing: T.islandWaveGap) {
                ForEach(0..<T.islandWaveBars, id: \.self) { i in
                    Capsule()
                        .frame(width: T.islandWaveBarW, height: max(T.islandWaveBarW, height * (playing ? Self.level(t, i) : T.islandWavePaused)))
                }
            }
            .frame(height: height)
        }
        .animation(T.islandSpring, value: playing)
        .accessibilityHidden(true)
    }

    private static func level(_ t: Double, _ i: Int) -> CGFloat {
        let i = Double(i)
        let mix = T.islandWaves.reduce(0.0) { $0 + $1.weight * sin(t * ($1.rate + i * $1.step) + i * $1.phase) }
        return CGFloat(T.islandWaveFloor + (1 - T.islandWaveFloor) * abs(mix))
    }
}

/// The line the lyrics view lights, swept as the player sweeps it, or the album where there is no line.
private struct IslandLyric: View {
    let shell: ShellModel
    let ink: Color
    @State private var clock = LyricClock()

    private var player: any PlayerViewModel { shell.player }
    private var playing: Bool { player.isPlaying && !player.isWaitingForServer }

    var body: some View {
        #if DEBUG
        let all = WordTimingCheck.lines(player.lyrics)
        #else
        let all = player.lyrics
        #endif
        let synced = player.station == nil && player.lyricsAreSynced(all)
        let sweep = shell.lyricSweepOn, pace = shell.lyricPaceOn
        // The player's gaps, so the album shows while nothing is sung.
        let lines = all.withGaps(paced: pace)
        let directions = synced ? lyricLineDirections(texts: lines.map(\.text)) : []
        let _ = clock.follow(player.playhead) { [shell] in shell.player.isPlaying && !shell.player.isWaitingForServer }
        PlayheadReader(playhead: player.playhead, key: { synced ? lines.lit(atMs: Int($0 * 1000), sweep: sweep, pace: pace, clock: clock, playing: false)?.index : nil }) { seconds in
            let lit = synced ? lines.lit(atMs: Int(seconds * 1000), sweep: sweep, pace: pace, clock: clock, playing: playing) : nil
            let text = lit.map { lines[$0.index].text.trimmingCharacters(in: .whitespaces) } ?? ""
            Group {
                if let lit, !text.isEmpty {
                    let line = lines[lit.index].text
                    let rtl = directions[lit.index]
                    TimelineView(.animation(paused: !playing || lit.timing.whole)) { _ in
                        Text(verbatim: line)
                            .textRenderer(LyricSweepRenderer(progress: lit.timing.progress(), active: !lit.timing.whole, timed: lit.timing.line != nil, text: line, rtl: rtl))
                    }
                    .frame(maxWidth: .infinity, alignment: rtl ? .trailing : .leading)
                } else {
                    Text(player.current?.album ?? "").frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .id(lit?.index ?? -1)
            .transition(.asymmetric(insertion: .opacity.combined(with: .offset(y: T.islandLyricRise)),
                                    removal: .opacity.combined(with: .offset(y: -T.islandLyricRise))))
        }
        .font(.navia(T.textMD, T.emphasisWeight))
        .foregroundStyle(ink.opacity(T.islandLyricInk))
        .lineLimit(1)
        .clipped()
        .onChange(of: playing, initial: true) { _, now in clock.report(player.playhead.seconds, playing: now) }
    }
}

struct IslandView: View {
    let shell: ShellModel
    let place: IslandPlace
    let mode: IslandMode
    @Namespace private var ns

    private var player: any PlayerViewModel { shell.player }
    private var glow: Bool { shell.islandGlow }
    private var tint: Tint { Tint(hex: player.current?.tintHex) }
    private var ink: Color { tint.playerFg.color }
    private var inkDim: Color { tint.playerFgDim.color }

    var body: some View {
        let size = place.size(mode)
        let shoulder = place.hangs ? T.islandShoulder : 0
        let shape = IslandShape(shoulder: shoulder, corner: place.corner(mode))
        VStack(spacing: 0) {
            ZStack(alignment: .top) {
                if glow {
                    shape.fill(tint.barGlow.color)
                        .padding(.horizontal, shoulder)
                        .padding(-T.islandGlowSpread)
                        .blur(radius: T.islandGlowBlur)
                        .opacity(mode == .open ? T.islandGlowOpen : T.islandGlowRest)
                        .allowsHitTesting(false)
                }
                shape.fill(T.islandFill.color)
                // Always there, so it shares the shape's animated frame and only fades with the opening.
                shape.fill(LinearGradient(stops: [.init(color: .clear, location: T.islandWashFrom),
                                                  .init(color: tint.playerVivid.opacity(T.islandWashOpen).color, location: 1)],
                                          startPoint: .top, endPoint: .bottom))
                    .opacity(mode == .open ? 1 : 0)
                    .allowsHitTesting(false)
                content(size).padding(.horizontal, shoulder).clipShape(shape)
            }
            .frame(width: size.width + shoulder * 2, height: size.height)
            .padding(.top, place.drop)
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .animation(T.islandSpring, value: mode)
        .animation(T.islandSpring, value: place.folded)
        .animation(T.islandSpring, value: place.lyrics)
        .animation(T.islandSpring, value: player.current?.id)
        .animation(T.easeOut(T.islandGlowFade), value: glow)
        .environment(\.colorScheme, .dark)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(L("Island"))
    }

    @ViewBuilder private func content(_ size: CGSize) -> some View {
        ZStack(alignment: .top) {
            switch mode {
            case .rest, .peek: band
            case .open: open
            }
        }
        .frame(width: size.width, height: size.height, alignment: .top)
    }

    private var cover: some View {
        ArtworkView(url: player.current?.artworkURL, kind: player.station == nil ? .album : .station)
    }

    private var band: some View {
        let tucked = mode == .rest && place.folded && place.hangs
        return VStack(spacing: 0) {
            HStack(spacing: 0) {
                cover
                    .clipShape(RoundedRectangle(cornerRadius: place.restArtR, style: .continuous))
                    .matchedGeometryEffect(id: "art", in: ns)
                    .frame(width: place.restArt, height: place.restArt)
                    .frame(width: T.islandWing)
                    .opacity(tucked ? 0 : 1)
                if mode == .peek && !place.hangs {
                    peekLine.frame(maxWidth: .infinity)
                } else {
                    Spacer(minLength: place.middle)
                }
                LevelWave(playing: player.isPlaying, height: T.islandWaveH)
                    .foregroundStyle(ink)
                    .matchedGeometryEffect(id: "wave", in: ns)
                    .frame(width: T.islandWing)
                    .opacity(tucked ? 0 : 1)
            }
            .frame(height: place.band)
            if mode == .peek && place.hangs {
                peekLine.frame(height: T.islandPeekLineH).padding(.horizontal, T.islandWing / 2)
            }
        }
    }

    private var peekLine: some View {
        HStack(spacing: T.islandPeekGap) {
            Text(player.current?.title ?? "").font(.navia(T.textMD, T.strongWeight)).foregroundStyle(T.t1.color)
            Text(player.current?.artist ?? "").font(.navia(T.textMD)).foregroundStyle(inkDim)
        }
        .lineLimit(1)
        .id(player.current?.id)
        .transition(.opacity.combined(with: .offset(y: T.islandLyricRise)))
    }

    private var open: some View {
        VStack(spacing: 0) {
            if place.hangs { Color.clear.frame(height: place.band) }
            HStack(spacing: T.islandOpenGap) {
                Button { IslandPanels.shared.openNavia() } label: {
                    HStack(spacing: T.islandOpenGap) {
                        cover
                            .clipShape(RoundedRectangle(cornerRadius: T.islandOpenArtR, style: .continuous))
                            .matchedGeometryEffect(id: "art", in: ns)
                            .frame(width: T.islandOpenArt, height: T.islandOpenArt)
                        VStack(alignment: .leading, spacing: T.islandTitleGap) {
                            HStack(spacing: T.textLG * ExplicitMark.gap) {
                                Text(player.current?.title ?? "").font(.navia(T.textLG, T.strongWeight)).foregroundStyle(T.t1.color)
                                if player.current?.isExplicit == true { ExplicitMark(size: T.textLG) }
                            }
                            Text(player.current?.artist ?? "").font(.navia(T.textMD)).foregroundStyle(inkDim)
                        }
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(L("Open Navia"))
                .accessibilityLabel(L("Open Navia"))
                LevelWave(playing: player.isPlaying, height: T.islandWaveOpenH)
                    .foregroundStyle(ink)
                    .matchedGeometryEffect(id: "wave", in: ns)
            }
            .padding(.top, T.islandOpenTopGap)
            if place.lyrics {
                IslandLyric(shell: shell, ink: ink).frame(height: T.islandLyricH).padding(.top, T.islandOpenGap).transition(.opacity)
            }
            progress.padding(.top, T.islandOpenGap)
            transport
        }
        .padding(.horizontal, T.islandOpenPad)
        .transition(.opacity)
    }

    @ViewBuilder private var progress: some View {
        Group {
            if player.station != nil {
                HStack(spacing: T.islandProgressGap) {
                    Text(L("Live")).fontWeight(T.labelWeight).fixedSize()
                    Capsule().fill(.foreground).opacity(T.liveLine).frame(height: T.scrubThin)
                }
            } else {
                HStack(spacing: T.islandProgressGap) {
                    ScrubTime(shell: shell, side: .elapsed).frame(width: T.islandTimeW, alignment: .leading)
                    TrackSlider(playhead: player.playhead, total: Double(player.current?.duration ?? 0), rest: T.barTrack, thin: true) { player.seek(to: $0) }
                        .playerInk(ink)
                    ScrubTime(shell: shell, side: .end).frame(width: T.islandTimeW, alignment: .trailing)
                }
            }
        }
        .font(.navia(T.textXS).monospacedDigit())
        .foregroundStyle(T.t3.color)
        .lineLimit(1)
        .frame(height: T.islandProgressH)
    }

    private var transport: some View {
        CenteredRow(gap: T.islandTransportGap) {
            FavoriteButton(player: player)
        } center: {
            HStack(spacing: T.islandTransportGap) {
                ShuffleButton(shell: shell, size: T.islandMode)
                SkipButton(symbol: "backward.fill", size: T.islandSkip, label: L("Previous"), disabled: player.station != nil) { player.previous() }
                PlayPauseButton(player: player, size: T.islandPlay)
                SkipButton(symbol: "forward.fill", size: T.islandSkip, label: L("Next"), disabled: player.station != nil) { player.next() }
                RepeatButton(shell: shell, size: T.islandMode)
            }
        } trailing: {
            TrackMenuButton(shell: shell)
        }
        .foregroundStyle(T.t1.color)
        .frame(height: T.islandButton)
    }
}
