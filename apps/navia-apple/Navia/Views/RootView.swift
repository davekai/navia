import AppKit
import NaviaCoreFFI
import SwiftUI

struct RootView: View {
    let shell: ShellModel
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var dialogOpen = false
    @State private var widths = PageWidths()

    private var covered: Bool { dialogOpen || shell.expanded || shell.roundupStory != nil }

    var body: some View {
        GeometryReader { geo in
            ZStack {
                if let connect = shell.connect {
                    ZStack { backdrop; ConnectScreen(shell: shell, model: connect, windowHeight: geo.size.height) }
                } else {
                    SidebarSplit(shell: shell, narrow: geo.size.width < T.sidebarMinWindow) {
                        GeometryReader { column in
                            let under = max(0, column.frame(in: .global).minX)
                            let lead = shell.inFullScreen ? 0 : max(0, T.windowControlsW - under)
                            stage(width: column.size.width, window: geo.size, lead: lead, under: under).underCover()
                        }
                        .onGeometryChange(for: CGFloat.self, of: { $0.frame(in: .global).minX }) { shell.pageLeading = $0 }
                    }
                    .environment(\.underCover, covered)
                }
                windowLayers(window: geo.size)
                    .onPreferenceChange(WindowCoveredKey.self) { on in MainActor.assumeIsolated { dialogOpen = on } }
            }
            .environment(\.theme, shell.theme)
            .id("\(shell.interfaceSize)-\(shell.sessionEpoch)-\(shell.language)")
            .onChange(of: geo.size) { _, _ in shell.popups.close() }
            .onChange(of: covered, initial: true) { _, on in PointerGate.covered = on }
            .onChange(of: shell.library.favoritesOn, initial: true) { _, on in if !on { shell.favoritesTurnedOff() } }
            .onChange(of: geo.size.width >= T.sidebarMinWindow, initial: true) { _, fits in shell.sidebarFits = fits }
            .onChange(of: shell.sessionEpoch, initial: true) { shell.tellImported() }
            .onChange(of: shell.spotifyAskDue && !covered, initial: true) { _, now in if now { shell.openSpotifyAsk() } }
            .onChange(of: shell.library.spotify?.isOn == true, initial: true) { _, on in if on { shell.noteSpotifyAsked() } }
            // new system materials appear with a page, a panel or a sheet.
            .onChange(of: BackdropChange(shell: shell, covered: covered), initial: true) { InAppBackdrops.soon() }
        }
        .ignoresSafeArea()
        .environment(\.marqueeMoves, shell.windowShown && !shell.liveResizing)
        .environment(\.motionLive, shell.windowShown)
        .transaction { [resizing = shell.liveResizing] t in
            if resizing { t.animation = nil; t.disablesAnimations = true }
        }
        .environment(\.colorScheme, .dark)
        .foregroundStyle(T.t1.color)
        .background { if !isSnapshot { WindowConfigurator(translucent: shell.translucencyActive || shell.systemBackdrop, shell: shell) } }
    }

    private func stage(width: CGFloat, window: CGSize, lead: CGFloat, under: CGFloat) -> some View {
        let canDock = window.width >= T.dockMinWindow
        let mode: PlayerMode = shell.playerMode == .dock && !canDock ? .bar : shell.playerMode
        let hasPlayer = shell.player.current != nil
        let docked = hasPlayer && mode == .dock
        let target = PanelShown(dock: mode == .dock ? 1 : 0, bar: mode == .bar ? 1 : 0)
        return PanelStage(target: target, live: shell.windowShown) { shown, staged, warming in
            let dockIn = hasPlayer && (shown.dock > 0 || staged.dock > 0)
            let barIn = hasPlayer && (shown.bar > 0 || staged.bar > 0)
            let dockWidth = shell.dockPoints(pageWidth: width)
            let settledDockWidth = shell.dockPoints(pageWidth: width, tokens: shell.dockWidthSaved)
            let dockUnder = dockIn ? (dockWidth + T.panelGap) * shown.dock : 0
            let settledUnder = docked ? settledDockWidth + T.panelGap : 0
            let _ = widths.set(page: width - dockUnder, layout: width - settledUnder)
            let context = PageContext(dockUnder: dockUnder, dockShown: dockIn ? shown.dock : 0, dockTarget: docked ? 1 : 0, hasBar: hasPlayer && mode == .bar,
                                      controlsLead: lead, widths: widths, cssStep: PageContext.step(css: (width - dockUnder) / T.scale),
                                      windowHeight: window.height, pageSince: shell.pageEntry.since)

            ZStack(alignment: .leading) {
                backdrop.ignoresSafeArea(.container, edges: .leading)
                PageHost(shell: shell).frame(width: width).environment(\.pageContext, context)
                Color.clear.contentShape(Rectangle()).frame(width: under).offset(x: -under)

                if barIn {
                    PlayerBar(shell: shell, canDock: canDock, shown: max(shown.bar, warming.bar))
                        .frame(maxHeight: .infinity, alignment: .bottom)
                        .allowsHitTesting(shown.bar >= 1)
                        .panelWarming(warming.bar)
                        .transition(.identity)
                }

                if dockIn {
                    PlayerDock(shell: shell, width: dockWidth, settledWidth: settledDockWidth, windowHeight: window.height)
                        .padding([.trailing, .vertical], T.panelGap)
                        .offset(x: (dockWidth + T.panelGap) * (1 - max(shown.dock, warming.dock)))
                        .frame(maxWidth: .infinity, alignment: .trailing)
                        .allowsHitTesting(docked)
                        .panelWarming(warming.dock)
                        .transition(.identity)
                        .overlay(alignment: .trailing) {
                            if !isSnapshot && shown.dock >= 1 {
                                DockResizeHandle(shell: shell, pageWidth: width)
                                    .frame(width: T.dockGrabW)
                                    .padding(.trailing, T.panelGap + dockWidth - T.dockGrabW / 2)
                            }
                        }
                }

                if shell.toast != nil && !shell.expanded {
                    toast
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                        .padding(.leading, T.panelGap * 2)
                        .padding(.trailing, dockUnder + T.panelGap * 2)
                        .padding(.bottom, (hasPlayer && mode == .bar ? T.barH + T.barInset + T.panelGap : T.panelGap) + T.toastGap)
                }
            }
        }
        .animation(shell.windowShown ? T.ease(T.panelSlide) : nil, value: target)
        .environment(\.pageCovered, shell.expanded || shell.roundupStory != nil)
        .overlay { if !isSnapshot { HoverMenuCatcher() } }
        .onChange(of: canDock, initial: true) { _, fits in shell.dockFits = fits }
    }

    private func windowLayers(window: CGSize) -> some View {
        let docked = shell.player.current != nil && shell.playerMode == .dock && window.width >= T.dockMinWindow
        return ZStack {
            if shell.expanded {
                PlayerExpanded(shell: shell, windowSize: window).transition(ExpandClip.transition(fromDock: docked))
            }
            if let story = shell.roundupStory {
                RoundupStoryLayer(shell: shell, story: story).transition(.opacity)
            }
            if shell.expanded && shell.toast != nil {
                toast
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                    .padding(.bottom, T.panelGap + T.toastGap)
            }
            popups(window: window)
        }
    }

    private var toast: some View {
        HStack(spacing: T.toastPad) {
            Text(shell.toast ?? "").lineLimit(1).truncationMode(.tail)
            if let action = shell.toastAction {
                ActionButton(title: action.label, small: true) { shell.runToastAction() }
            }
        }
        .font(.navia(T.textMD, T.emphasisWeight))
        .padding(.leading, T.toastPad)
        .padding(.trailing, shell.toastAction == nil ? T.toastPad : (T.toastH - T.buttonSmallH) / 2)
        .frame(height: T.toastH)
        .glassPill()
        .shadow(T.shadowFloat)
        .onHover { shell.holdToast(hovered: $0) }
    }

    @ViewBuilder private func popups(window: CGSize) -> some View {
        dialogs
        floats(window: window)
    }

    @ViewBuilder private var dialogs: some View {
        if shell.newPlaylistOpen {
            NewPlaylistLayer(shell: shell)
        }
        if let flow = shell.playlistImport {
            ImportPlaylistLayer(flow: flow, shell: shell)
        }
        if let request = shell.airplay.pin {
            AirPlayPinLayer(shell: shell, request: request).id(request.id)
        }
        if let playlist = shell.editingPlaylist {
            EditPlaylistLayer(playlist: playlist, shell: shell).id(playlist.id)
        }
        if let request = shell.shareRequest {
            ShareDialogLayer(request: request, shell: shell).id(request.id)
        }
        if let info = shell.info {
            GetInfoLayer(target: info, shell: shell)
        }
        switch shell.about {
        case let .artist(id): ArtistAboutLayer(id: id, shell: shell).id(id)
        case let .text(about): AboutTextLayer(about: about, shell: shell)
        case nil: EmptyView()
        }
        if let request = shell.stopDownload {
            StopDownloadLayer(request: request, shell: shell)
        }
        if let request = shell.duplicates {
            DuplicatesLayer(request: request, shell: shell)
        }
        if shell.notRecommendedOpen, let list = shell.library.notRecommended {
            NotRecommendedLayer(list: list, shell: shell)
        }
        if shell.shortcutsOpen {
            ShortcutsLayer(shell: shell)
        }
        if let user = shell.listenAlongAsk {
            ListenAlongLayer(user: user, shell: shell)
        }
        if let id = shell.listenAlongFriendAsk {
            ListenAlongFriendLayer(id: id, shell: shell)
        }
        if shell.spotifyAskOpen, shell.connect == nil, let spotify = shell.library.spotify {
            SpotifyAskLayer(spotify: spotify, shell: shell)
        }
        if let request = shell.confirmation {
            ConfirmLayer(request: request) { shell.dismissConfirmation() }
        }
    }

    @ViewBuilder private func floats(window: CGSize) -> some View {
        if let rules = shell.popups.rules {
            SmartRulesLayer(request: rules, center: shell.popups, windowSize: window)
        }
        if let quality = shell.popups.quality {
            QualityPopoverLayer(shell: shell, request: quality, windowSize: window)
        }
        if let request = shell.popups.request {
            SelectPopupLayer(request: request, center: shell.popups, accent: shell.theme.accent, windowSize: window)
        }
    }

    @ViewBuilder private var backdrop: some View {
        if isSnapshot {
            Color.clear
        } else if shell.translucencyActive {
            WindowBlur(live: shell.windowShown).allowsHitTesting(false).overlay(T.windowTint.color)
        } else if shell.systemBackdrop {
            // the system's window background, which takes the wallpaper tint when that setting is on.
            WindowBlur(live: shell.windowShown, material: .windowBackground, state: .followsWindowActiveState).allowsHitTesting(false)
        } else {
            Color.clear
        }
    }

}

private struct BackdropChange: Equatable {
    let page: String
    let mode: PlayerMode
    let shown: Bool
    let sheet: Bool
    let covered: Bool
    let toast: Bool

    @MainActor init(shell: ShellModel, covered: Bool) {
        page = shell.route.pageKey
        mode = shell.playerMode
        shown = shell.windowShown
        sheet = shell.sheetShown
        self.covered = covered
        toast = shell.toast != nil
    }
}

private struct PageTopBar: View {
    let shell: ShellModel
    let bar: PageBar?

    var body: some View {
        ZStack(alignment: .top) {
            TopBand().frame(height: T.topbarH)
            if let bar { TopBar(shell: shell, bar: bar) }
        }
    }
}

private struct ColumnPin: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for child in subviews { child.place(at: bounds.origin, anchor: .topLeading, proposal: ProposedViewSize(bounds.size)) }
    }
}

struct WindowBlur: NSViewRepresentable {
    let live: Bool
    var material = T.windowMaterial
    var state = NSVisualEffectView.State.active

    func makeNSView(context: Context) -> WindowBlurView {
        let view = WindowBlurView()
        view.material = material
        view.blendingMode = .behindWindow
        view.state = state
        view.live = live
        return view
    }

    func updateNSView(_ nsView: WindowBlurView, context: Context) { nsView.live = live }
}

/// The behind-window blur, which also keeps the window's other backdrops rendered by the app.
///
/// In a translucent window, AppKit hands every in-window backdrop to the window server, which can drop one for a
/// frame and make the top band flicker. Only this view needs the server, since it samples the desktop. The rest are
/// moved back to the app before each Core Animation commit, through the same private layer key as
/// `InAppEffectView`. A macOS without the key keeps its default behavior.
final class WindowBlurView: NSVisualEffectView {
    private var observer: CFRunLoopObserver?
    var live = true {
        didSet { if live != oldValue { watch() } }
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        // Leaving the window, so drop the server blur.
        if let window, newWindow !== window { WindowServerBlur.set(window, radius: 0) }
        super.viewWillMove(toWindow: newWindow)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let window { WindowServerBlur.set(window, radius: T.windowBlurRadius) }
        watch()
    }

    private var events: Any?

    private func watch() {
        if let observer { CFRunLoopObserverInvalidate(observer) }
        observer = nil
        if let events { NSEvent.removeMonitor(events) }
        events = nil
        guard window != nil, live, InAppBackdrops.available else { return }
        // a click or a key can open a popup or a sheet with its own material.
        events = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .keyDown]) { event in
            MainActor.assumeIsolated { InAppBackdrops.soon() }
            return event
        }
        // before Core Animation's commit (order 2,000,000), after the turn's view updates.
        let o = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 1_999_000) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.keepInApp() }
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), o, .commonModes)
        observer = o
        keepInApp()
    }

    isolated deinit {
        if let observer { CFRunLoopObserverInvalidate(observer) }
        if let events { NSEvent.removeMonitor(events) }
    }

    private var lastSweep: CFTimeInterval = 0
    private var sweepQueued = false

    /// sweeps at most every 0.1 s, and only for a moment after something that brings new materials
    /// (`InAppBackdrops.soon`), with one catch-up sweep queued so a still window is covered too. a full walk costs up to
    /// about 2 ms in Debug, too much for every scroll frame.
    private func keepInApp() {
        guard InAppBackdrops.wanted else { return }
        let now = CACurrentMediaTime()
        let wait = lastSweep + 0.1 - now
        if wait > 0 {
            guard !sweepQueued else { return }
            sweepQueued = true
            DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in
                MainActor.assumeIsolated {
                    self?.sweepQueued = false
                    if self?.observer != nil { self?.keepInApp() }
                }
            }
            return
        }
        guard let root = window?.contentView?.superview?.layer else { return }
        lastSweep = now
        InAppBackdrops.sweep(root, skipping: layer)
    }
}

/// The window server's blur of what's behind a window, through the private SkyLight call
/// `CGSSetWindowBackgroundBlurRadius`. It is looked up at run time, so a system without it gets no extra blur.
enum WindowServerBlur {
    private typealias ConnectionFn = @convention(c) () -> Int32
    private typealias SetFn = @convention(c) (Int32, Int32, Int32) -> Int32
    private static let functions: (ConnectionFn, SetFn)? = {
        guard let handle = dlopen(nil, RTLD_NOW),
              let connection = dlsym(handle, "CGSDefaultConnectionForThread") ?? dlsym(handle, "CGSMainConnectionID"),
              let set = dlsym(handle, "CGSSetWindowBackgroundBlurRadius") else { return nil }
        return (unsafeBitCast(connection, to: ConnectionFn.self), unsafeBitCast(set, to: SetFn.self))
    }()

    @MainActor static func set(_ window: NSWindow, radius: Int) {
        guard let f = functions, window.windowNumber > 0 else { return }
        _ = f.1(f.0(), Int32(window.windowNumber), Int32(max(0, radius)))
    }
}

enum InAppBackdrops {
    private static let key = "windowServerAware"
    private static let backdropClass: AnyClass? = NSClassFromString("CABackdropLayer")
    static let available: Bool = backdropClass.map { ($0 as? NSObject.Type)?.instancesRespond(to: NSSelectorFromString(key)) ?? false } ?? false

    #if DEBUG
    /// For `layerDump=band`: sweep count, layer counts and timings in microseconds.
    @MainActor static var stats = (sweeps: 0, layers: 0, flipped: 0, maxMicros: 0.0, lastMicros: 0.0)
    #endif

    static func isBackdrop(_ layer: CALayer) -> Bool { backdropClass.map { layer.isKind(of: $0) } ?? false }

    @MainActor private static var sweepsUntil: CFTimeInterval = 0
    @MainActor static var wanted: Bool { CACurrentMediaTime() < sweepsUntil }

    /// the window's backdrops are swept for `T.backdropSweepFor` from now.
    @MainActor static func soon() { sweepsUntil = CACurrentMediaTime() + T.backdropSweepFor }

    @MainActor private static var paused: [CALayer] = []

    /// while the window is put away the backdrops the app draws itself are hidden, so Core Animation can let their buffers
    /// go. the window server's own blur behind the window stays, for the Dock's restore animation.
    @MainActor static func pause(_ on: Bool, in window: NSWindow?) {
        guard on else {
            paused.forEach { $0.isHidden = false }
            paused = []
            return
        }
        guard paused.isEmpty, let root = window?.contentView?.superview?.layer else { return }
        var stack: [CALayer] = [root]
        while let layer = stack.popLast() {
            if isBackdrop(layer), !layer.isHidden, (layer.value(forKey: key) as? Bool) == false {
                layer.isHidden = true
                paused.append(layer)
            }
            if let subs = layer.sublayers { stack.append(contentsOf: subs) }
        }
    }

    /// a backdrop drawn by the app that shares one capture with the others named `group`. a `captureOnly` one takes
    /// the capture where it sits in the layer order and draws nothing, the others draw that capture. a plain layer
    /// where the class is missing.
    @MainActor static func layer(group: String, captureOnly: Bool, scale: Double) -> CALayer {
        guard available, let type = backdropClass as? CALayer.Type else { return CALayer() }
        let layer = type.init()
        layer.setValue(false, forKey: key)
        layer.setValue(group, forKey: "groupName")
        layer.setValue(captureOnly, forKey: "captureOnly")
        layer.setValue(scale, forKey: "scale")
        return layer
    }

    /// Core Animation's gaussian blur filter, its radius at `inputRadius`. nil where the class is missing.
    static func blurFilter() -> NSObject? {
        guard let type = NSClassFromString("CAFilter") as? NSObject.Type,
              let filter = type.perform(NSSelectorFromString("filterWithType:"), with: "gaussianBlur")?.takeUnretainedValue() as? NSObject else { return nil }
        filter.setValue(false, forKey: "inputNormalizeEdges")
        filter.setValue(false, forKey: "inputDither")
        return filter
    }

    /// true if the window server had it.
    @discardableResult @MainActor static func keepInApp(_ layer: CALayer) -> Bool {
        guard available, (layer.value(forKey: key) as? Bool) != false else { return false }
        layer.setValue(false, forKey: key)
        return true
    }

    /// Moves every backdrop under `root`, except under `skipping`, to the app's rendering. Called often, so it is a
    /// plain walk with no extra allocation.
    @MainActor static func sweep(_ root: CALayer, skipping: CALayer?) {
        guard available else { return }
        #if DEBUG
        let start = CACurrentMediaTime()
        var count = 0
        #endif
        var stack: [CALayer] = [root]
        stack.reserveCapacity(256)
        while let layer = stack.popLast() {
            if layer === skipping { continue }
            #if DEBUG
            count += 1
            #endif
            if isBackdrop(layer), keepInApp(layer) {
                #if DEBUG
                stats.flipped += 1
                #endif
            }
            if let subs = layer.sublayers { stack.append(contentsOf: subs) }
        }
        #if DEBUG
        let micros = (CACurrentMediaTime() - start) * 1_000_000
        stats.sweeps += 1
        stats.layers = count
        stats.lastMicros = micros
        stats.maxMicros = max(stats.maxMicros, micros)
        #endif
    }
}

/// Soft light from the artist photo behind the artist page. It reaches under the sidebar and top bar, and scrolls
/// away with the header.
struct PageGlow: View {
    let url: URL
    let windowHeight: CGFloat
    @Environment(\.pageTone) private var tone
    @State private var read: (url: URL, peak: RGBA?)?

    var body: some View {
        let peak = PlaylistTints.shared.cachedGlowPeak(url) ?? (read?.url == url ? read?.peak : nil)
        ZStack(alignment: .top) {
            if let peak {
                let legibility = tone?.legibility ?? .neutral
                BlurredArtwork(url: url, radius: T.pageGlowBlur, focusY: 0.3, opaque: true)
                    .frame(height: windowHeight * 0.82 * T.scale)
                    .saturation(T.pageGlowSaturation)
                    .colorMultiply(Color(white: legibility.glowBrightness(peak: peak, over: tone?.lift ?? T.bg)))
                    .opacity(T.pageGlowOpacity)
                    .mask(LinearGradient(stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.45), .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom))
                    .transition(.opacity)
            }
        }
        .animation(T.easeOut(T.tintFade), value: peak)
        .frame(maxHeight: .infinity, alignment: .top)
        .allowsHitTesting(false)
        .task(id: url) {
            if let found = await ArtRetry.until({ await PlaylistTints.shared.readGlowPeak(url) }), read?.url != url || read?.peak != found { read = (url, found) }
        }
    }
}

/// looks up the playing song's album and the next one's while their videos may play, so a player knows on its first frame
/// whether there's one. a view of its own, so a changed queue draws nothing else again.
private struct SongAlbums: View {
    let shell: ShellModel

    private struct Pair: Equatable {
        let playing: String?
        let next: String?
    }

    var body: some View {
        let player = shell.player
        let wanted = shell.albumArt && AppleArt.motionAllowed && player.station == nil
        let playing = wanted ? player.current?.albumID : nil
        let next = playing == nil ? nil : player.upcoming(at: 0)?.song.albumID
        let pair = Pair(playing: playing, next: next == playing ? nil : next)
        Color.clear.task(id: pair) {
            if pair.playing != nil { AppleArt.shared.ready(playing: pair.playing, next: pair.next) }
        }
    }
}

/// the page and its top bar, both at the width offered (`ColumnPin`). its body doesn't depend on the width, so a resize
/// lays the page out again without building it again.
struct PageHost: View {
    let shell: ShellModel

    @Environment(\.motionLive) private var live

    var body: some View {
        let instance = "\(shell.pageMemory.serial)-\(shell.route.pageKey)"
        let entry = shell.pageEntry
        ColumnPin {
            // a switch from the sidebar draws the new page at once under the old one, which fades out over it.
            PageMemoryScope(memory: shell.pageMemory) { page }
                .modifier(PageEntrance(entry: entry.count > 0 && !entry.switched ? entry.direction : nil))
                .environment(\.pageInstance, instance)
                .zIndex(-Double(entry.count))
                .transition(.asymmetric(insertion: .identity, removal: .opacity))
                .id(instance)
        }
        .animation(entry.switched && live ? T.ease(T.pageSwap) : nil, value: instance)
        // the bar comes from the page's own preference in the same pass, with no state written back and read again.
        .overlayPreferenceValue(PageBarKey.self, alignment: .top) { bars in
            PageTopBar(shell: shell, bar: bars.first { $0.page == instance } ?? bars.first)
        }
        // the playing song's artists are likely next, so their pages are kept ready.
        .task(id: shell.player.current?.id) {
            for id in shell.player.featuredArtists.compactMap(\.artistID) { shell.prefetch(artist: id) }
        }
        .background { SongAlbums(shell: shell) }
    }

    @ViewBuilder private var page: some View {
        switch shell.route {
        case .songs(let genre): SongsPage(shell: shell, genre: genre)
        case .liked: LikedSongsPage(shell: shell)
        case .settings: SettingsPage(shell: shell)
        case .equalizer: EqualizerPage(shell: shell)
        case .downloads: DownloadsPage(shell: shell)
        case .cachedSongs: CachedSongsPage(shell: shell)
        case .shares: SharesPage(shell: shell)
        case .smartEditor(let id): SmartEditorPage(shell: shell, id: id)
        case .home: HomePage(shell: shell)
        case .albums(let scope): AlbumsPage(shell: shell, scope: scope)
        case .album(let id): AlbumPage(shell: shell, id: id)
        case .artists: ArtistsPage(shell: shell)
        case .artist(let id): ArtistPage(shell: shell, id: id)
        case .artistTop(let id): TopSongsPage(shell: shell, id: id)
        case .playlists: PlaylistsPage(shell: shell)
        case .playlist(let id): PlaylistPage(shell: shell, id: id)
        case .publicPlaylist(let id): SpotifyPublicPage(shell: shell, id: id)
        case .mix(let id): MixPage(shell: shell, id: id)
        case .upcoming(let id): UpcomingPage(shell: shell, id: id)
        case .browse(genres: true): GenresPage(shell: shell)
        case .browse, .search: SearchPage(shell: shell)
        case .discover(let tab): DiscoverPage(shell: shell, tab: tab)
        }
    }
}
