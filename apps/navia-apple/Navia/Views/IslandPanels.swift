import AppKit
import SwiftUI

/// Never key, so the island never takes the keyboard from the app in front.
final class IslandPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
    /// It hangs over the menu bar on purpose, so AppKit mustn't pull it below.
    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
    /// Undescribed, as system overlays are, so window managers leave it alone.
    override func accessibilitySubrole() -> NSAccessibility.Subrole? { .unknown }
}

@MainActor @Observable final class IslandScreen {
    private(set) var place: IslandPlace
    fileprivate(set) var hovering = false
    private(set) var fullScreen = false
    @ObservationIgnored private(set) var panel: IslandPanel!
    @ObservationIgnored private(set) var display: CGDirectDisplayID
    /// In full screen with Hide, the panel is ordered out.
    @ObservationIgnored private(set) var away = false
    @ObservationIgnored private var hoverSince: CFTimeInterval?
    @ObservationIgnored private var leftAt: CFTimeInterval?
    /// Holds the panel still through desktop swipes, nil where the window server lacks the calls.
    @ObservationIgnored private let overlay = IslandOverlaySpace()
    @ObservationIgnored private(set) var concealed = false
    @ObservationIgnored private var probe: IslandFrameProbe?
    @ObservationIgnored private var overviewTimer: Timer?
    @ObservationIgnored private var overviewWasVisible = false
    @ObservationIgnored private var lastProbe: CFTimeInterval = 0
    @ObservationIgnored private var desktopReadings = 0

    init(place: IslandPlace, display: CGDirectDisplayID, shell: ShellModel, panels: IslandPanels) {
        self.place = place
        self.display = display
        let panel = IslandPanel(contentRect: place.panelFrame, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.isExcludedFromWindowsMenu = true
        panel.animationBehavior = .none
        panel.appearance = NSAppearance(named: .darkAqua)
        // Stays when Navia is hidden, as system chrome does.
        panel.canHide = false
        // Above the menu bar and its items, on every Space and full screen ones, and stays when the desktop is revealed.
        panel.level = NSWindow.Level(rawValue: NSWindow.Level.statusBar.rawValue + 1)
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        panel.ignoresMouseEvents = true
        self.panel = panel
        let host = PanelHostingView(rootView: IslandHost(shell: shell, screen: self, panels: panels))
        host.sizingOptions = []
        // The island's own size never reaches the window: the host fills a plain view the panel's frame sizes.
        let stage = NSView(frame: NSRect(origin: .zero, size: place.panelFrame.size))
        host.frame = stage.bounds
        host.autoresizingMask = [.width, .height]
        stage.addSubview(host)
        panel.contentView = stage
        panel.setFrame(place.panelFrame, display: false)
        overlay?.add(panel)
        panel.orderFrontRegardless()
        watchOverview()
        let center = NotificationCenter.default
        frameWatch = [NSWindow.didResizeNotification, NSWindow.didMoveNotification].map { name in
            center.addObserver(forName: name, object: panel, queue: .main) { [weak self] _ in MainActor.assumeIsolated { self?.keepFrame() } }
        }
    }

    @ObservationIgnored private var frameWatch: [NSObjectProtocol] = []

    /// A display arrangement change can move or resize the panel behind its back, so its place is put back.
    private func keepFrame() {
        guard panel.frame != place.panelFrame else { return }
        panel.setFrame(place.panelFrame, display: true)
    }

    func move(to place: IslandPlace, display: CGDirectDisplayID) {
        self.display = display
        if place != self.place { self.place = place }
        keepFrame()
    }

    /// `hover`: kept on screen but out of sight, to open when the pointer reaches it.
    func setFullScreen(_ on: Bool, hover: Bool) {
        if on != fullScreen {
            fullScreen = on
            hovering = false
            hoverSince = nil
            leftAt = nil
        }
        let out = on && !hover
        guard out != away else { return }
        away = out
        if out {
            panel.orderOut(nil)
            panel.ignoresMouseEvents = true
        } else {
            panel.orderFrontRegardless()
        }
        watchOverview()
    }

    func close() {
        frameWatch.forEach(NotificationCenter.default.removeObserver)
        frameWatch = []
        overviewTimer?.invalidate()
        overviewTimer = nil
        probe?.close()
        panel.orderOut(nil)
        overlay?.close()
        panel.contentView = nil
    }

    /// In front and not hidden by Mission Control or full screen. In its own Space AppKit never counts it on the active
    /// one, and out of sight in full screen it draws nothing, which reads as not visible.
    var seen: Bool {
        !away && !concealed && (overlay != nil || panel.isOnActiveSpace) && (fullScreen || panel.occlusionState.contains(.visible))
    }

    // MARK: Mission Control

    /// Its own Space shows it over Mission Control's desktop names, so it fades out there. A full screen overview window
    /// is the cheap hint, the frame probe runs only while one is up or the island is faded.
    private func watchOverview() {
        let every: Double? = away ? nil : overviewWasVisible || concealed ? T.islandOverviewFast : T.islandOverviewEvery
        guard every != overviewTimer?.timeInterval else { return }
        overviewTimer?.invalidate()
        overviewTimer = nil
        guard let every else { return }
        let timer = Timer(timeInterval: every, repeats: true) { [weak self] _ in MainActor.assumeIsolated { self?.readOverview() } }
        timer.tolerance = every / 2
        RunLoop.main.add(timer, forMode: .common)
        overviewTimer = timer
    }

    private func readOverview() {
        defer { watchOverview() }
        let overview = IslandFrameProbe.overviewIsVisible(on: place.screen)
        let appeared = overview && !overviewWasVisible
        overviewWasVisible = overview
        guard overview || concealed else { return }
        let now = CACurrentMediaTime()
        let every = concealed && !overview ? T.islandOverviewFast : T.islandOverviewProbe
        guard appeared || now - lastProbe >= every else { return }
        lastProbe = now
        let probe = probe ?? IslandFrameProbe(collectionBehavior: panel.collectionBehavior)
        self.probe = probe
        if probe.serverAnimatesFrames(level: panel.level, screen: place.screen) {
            desktopReadings = 0
            guard !concealed else { return }
            concealed = true
            hovering = false
            panel.ignoresMouseEvents = true
            fade(to: 0)
        } else if concealed {
            desktopReadings += 1
            guard desktopReadings >= T.islandOverviewDesktopReadings else { return }
            concealed = false
            desktopReadings = 0
            fade(to: 1)
        }
    }

    private func fade(to alpha: CGFloat) {
        NSAnimationContext.runAnimationGroup { context in
            context.duration = Motion.isReduced ? 0 : T.islandOverviewFade
            panel.animator().alphaValue = alpha
        }
    }

    func near(_ pointer: CGPoint) -> Bool {
        seen && place.hitRect(.open).insetBy(dx: -T.islandNearRoom, dy: -T.islandNearRoom).contains(pointer)
    }

    /// Outside the body, clicks pass through to what's below.
    func track(_ pointer: CGPoint, mode: IslandMode, now: CFTimeInterval) {
        let inside = seen && place.hitRect(mode).contains(pointer)
        if panel.ignoresMouseEvents == inside { panel.ignoresMouseEvents = !inside }
        if inside {
            leftAt = nil
            let since = hoverSince ?? now
            hoverSince = since
            if !hovering, now - since >= T.islandOpenDelay { hovering = true }
        } else {
            hoverSince = nil
            guard hovering else { return }
            let left = leftAt ?? now
            leftAt = left
            if now - left >= T.islandCloseGrace { hovering = false; leftAt = nil }
        }
    }
}

private struct IslandHost: View {
    let shell: ShellModel
    let screen: IslandScreen
    let panels: IslandPanels
    var body: some View {
        let mode = panels.mode(screen)
        ZStack {
            if !screen.fullScreen || mode == .open {
                IslandView(shell: shell, place: screen.place, mode: mode).transition(.opacity)
            }
        }
        .animation(T.easeOut(T.islandFullScreenFade), value: screen.fullScreen && mode != .open)
    }
}

/// The now-playing island around the camera on each chosen display (Settings > Island). It shows while a song is
/// loaded, steps aside in full screen, and hides while the screen is locked or asleep. The pointer is read only while an island can be seen, so
/// no event monitor or permission is needed.
@MainActor @Observable final class IslandPanels {
    static let shared = IslandPanels()

    private(set) var peeking = false
    @ObservationIgnored private weak var shell: ShellModel?
    @ObservationIgnored private var screens: [String: IslandScreen] = [:]
    @ObservationIgnored private var timer: Timer?
    /// An app can enter or leave its own full screen while it stays in front, with no Space or app change to tell.
    @ObservationIgnored private var fullScreenTimer: Timer?
    @ObservationIgnored private var fullScreenDisplays: Set<CGDirectDisplayID> = []
    /// Locked, asleep, screen saver or another user, any of them hides it.
    @ObservationIgnored private var awayFor = Set<String>()
    private var away: Bool { !awayFor.isEmpty }
    @ObservationIgnored private var lastSong: String?
    @ObservationIgnored private var peekEnd: Task<Void, Never>?
    @ObservationIgnored private var observers: [(NotificationCenter, NSObjectProtocol)] = []
    #if DEBUG
    /// Check runs hold a mode without the pointer.
    var pinned: IslandMode? { didSet { updateOpen() } }
    #endif

    private init() {}

    func start(shell: ShellModel) {
        guard self.shell !== shell else { return }
        self.shell = shell
        if observers.isEmpty { listen() }
        observe()
        update()
    }

    func mode(_ screen: IslandScreen) -> IslandMode {
        #if DEBUG
        if let pinned { return pinned }
        #endif
        return screen.hovering ? .open : peeking && !screen.fullScreen ? .peek : .rest
    }

    func openNavia() {
        if MiniPlayer.shared.isOpen { MiniPlayer.shared.close(); return }
        NSApp.unhide(nil)
        if let window = MiniPlayer.shared.mainWindow {
            if window.isMiniaturized { window.deminiaturize(nil) }
            window.makeKeyAndOrderFront(nil)
        }
        NSApp.activate()
    }

    // MARK: Which screens

    static func displayID(_ screen: NSScreen) -> CGDirectDisplayID {
        (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value ?? 0
    }

    static func key(_ screen: NSScreen) -> String {
        let number = displayID(screen)
        guard let uuid = CGDisplayCreateUUIDFromDisplayID(number)?.takeRetainedValue() else { return String(number) }
        return CFUUIDCreateString(nil, uuid) as String
    }

    /// The built-in screen has a hole camera, so this Mac gets no island on any screen and Settings leaves it out.
    static var builtInHoleCamera: Bool {
        NSScreen.screens.first { CGDisplayIsBuiltin(displayID($0)) != 0 }.map { IslandPlace($0).camera == .hole } ?? false
    }

    static func chosen(_ display: IslandDisplay) -> [NSScreen] { builtInHoleCamera ? [] : screens(for: display) }

    /// A chosen display that isn't connected falls back to the main one until it's back. Automatic takes the built-in
    /// screen with a notch, else any screen with one, else the main one.
    private static func screens(for display: IslandDisplay) -> [NSScreen] {
        let all = NSScreen.screens
        switch display {
        case .automatic:
            let notched = all.filter { IslandPlace($0).camera == .notch }
            let builtIn = notched.first { CGDisplayIsBuiltin(displayID($0)) != 0 }
            return [builtIn ?? notched.first ?? all.first].compactMap { $0 }
        case .all: return all
        case .main: return Array(all.prefix(1))
        case let .one(id, _):
            let found = all.filter { key($0) == id }
            return found.isEmpty ? Array(all.prefix(1)) : found
        }
    }

    private func observe() {
        guard let shell else { return }
        withObservationTracking {
            _ = (shell.islandShown, shell.islandDisplay, shell.islandFullScreen, shell.player.current?.id)
        } onChange: { [weak self] in
            Task { @MainActor in
                self?.update()
                self?.observe()
            }
        }
    }

    private func update() {
        guard let shell else { return }
        let song = shell.player.current?.id
        let shown = shell.islandShown && song != nil && !away
        if song != lastSong {
            if lastSong != nil, shown { peek() }
            lastSong = song
        }
        let wanted = shown ? Self.chosen(shell.islandDisplay) : []
        let keys = Set(wanted.map(Self.key))
        for (key, screen) in screens where !keys.contains(key) {
            screen.close()
            screens[key] = nil
        }
        for screen in wanted {
            let key = Self.key(screen)
            let display = Self.displayID(screen)
            if let island = screens[key] {
                island.move(to: IslandPlace(screen), display: display)
            } else {
                screens[key] = IslandScreen(place: IslandPlace(screen), display: display, shell: shell, panels: self)
            }
        }
        readFullScreen(force: true)
    }

    private func peek() {
        peeking = true
        peekEnd?.cancel()
        peekEnd = Task { [weak self] in
            try? await Task.sleep(for: .seconds(T.islandPeekSeconds))
            guard !Task.isCancelled else { return }
            self?.peeking = false
        }
    }

    // MARK: The pointer

    private var pollEvery: Double? {
        guard screens.values.contains(where: \.seen) else { return nil }
        let pointer = NSEvent.mouseLocation
        return screens.values.contains { $0.hovering || $0.near(pointer) } ? T.islandPollNear : T.islandPollFar
    }

    /// Only while an island can be seen, quicker while the pointer is near one.
    private func retime() {
        let every = pollEvery
        guard every != timer?.timeInterval else { return }
        timer?.invalidate()
        timer = every.map { every in
            Timer.scheduledTimer(withTimeInterval: every, repeats: true) { _ in MainActor.assumeIsolated { IslandPanels.shared.tick() } }
        }
    }

    private func tick() {
        let pointer = NSEvent.mouseLocation, now = CACurrentMediaTime()
        for screen in screens.values { screen.track(pointer, mode: mode(screen), now: now) }
        updateOpen()
        retime()
    }

    // MARK: Full screen

    /// A steady full screen costs one window list read a second, and only a change moves the panels.
    private func readFullScreen(force: Bool = false) {
        let displays = screens.isEmpty ? [] : FullScreenWatch.displays()
        if force || displays != fullScreenDisplays {
            fullScreenDisplays = displays
            let hover = shell?.islandFullScreen == .hover
            for screen in screens.values { screen.setFullScreen(displays.contains(screen.display), hover: hover) }
        }
        if screens.isEmpty != (fullScreenTimer == nil) {
            fullScreenTimer?.invalidate()
            fullScreenTimer = nil
            if !screens.isEmpty {
                let timer = Timer(timeInterval: T.islandFullScreenEvery, repeats: true) { _ in MainActor.assumeIsolated { IslandPanels.shared.readFullScreen() } }
                timer.tolerance = T.islandFullScreenEvery * T.islandFullScreenTolerance
                RunLoop.main.add(timer, forMode: .common)
                fullScreenTimer = timer
            }
        }
        updateOpen()
        retime()
    }

    private func updateOpen() {
        #if DEBUG
        if let pinned { shell?.setIslandOpen(pinned == .open && !screens.isEmpty); return }
        #endif
        shell?.setIslandOpen(screens.values.contains(where: \.hovering))
    }

    // MARK: The system

    private func listen() {
        let app = NotificationCenter.default, workspace = NSWorkspace.shared.notificationCenter, system = DistributedNotificationCenter.default()
        func on(_ center: NotificationCenter, _ name: Notification.Name, _ run: @escaping @MainActor (IslandPanels) -> Void) {
            observers.append((center, center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { if let self { run(self) } }
            }))
        }
        on(app, NSApplication.didChangeScreenParametersNotification) { $0.screensChanged() }
        on(app, NSWindow.didChangeOcclusionStateNotification) { $0.retime() }
        on(workspace, NSWorkspace.activeSpaceDidChangeNotification) { $0.readFullScreen() }
        on(workspace, NSWorkspace.didActivateApplicationNotification) { $0.readFullScreen() }
        for (name, reason, gone) in [(NSWorkspace.screensDidSleepNotification, "displays", true), (NSWorkspace.screensDidWakeNotification, "displays", false),
                                     (NSWorkspace.willSleepNotification, "sleep", true), (NSWorkspace.didWakeNotification, "sleep", false),
                                     (NSWorkspace.sessionDidResignActiveNotification, "session", true), (NSWorkspace.sessionDidBecomeActiveNotification, "session", false)] {
            on(workspace, name) { $0.setAway(reason, gone) }
        }
        // Waking ends a screen saver even when its stop goes unannounced.
        on(workspace, NSWorkspace.didWakeNotification) { $0.setAway("saver", false) }
        on(system, Notification.Name("com.apple.screenIsLocked")) { $0.setAway("lock", true) }
        on(system, Notification.Name("com.apple.screenIsUnlocked")) { $0.setAway("lock", false) }
        on(system, Notification.Name("com.apple.screensaver.didstart")) { $0.setAway("saver", true) }
        on(system, Notification.Name("com.apple.screensaver.didstop")) { $0.setAway("saver", false) }
    }

    @ObservationIgnored private var screensSettle: Task<Void, Never>?

    /// Now, and again once the screens report their new frames, which can lag the notice.
    private func screensChanged() {
        update()
        screensSettle?.cancel()
        screensSettle = Task { [weak self] in
            try? await Task.sleep(for: .seconds(T.islandScreensSettle))
            guard !Task.isCancelled else { return }
            self?.update()
        }
    }

    private func setAway(_ reason: String, _ on: Bool) {
        let was = away
        if on { awayFor.insert(reason) } else { awayFor.remove(reason) }
        if away != was { update() }
    }

    #if DEBUG
    /// Check runs: shrink every panel as a display change can, to see it put back.
    func squash() {
        for screen in screens.values {
            var frame = screen.panel.frame
            frame.size = CGSize(width: frame.width - T.islandGlowRoom * 2, height: frame.height - T.islandGlowRoom)
            screen.panel.setFrame(frame, display: true)
        }
    }

    func report() -> [String: Any] {
        ["peeking": peeking, "away": away, "polling": timer?.timeInterval ?? 0,
         "islands": screens.map { key, screen in
             ["key": key, "camera": "\(screen.place.camera)", "mode": "\(mode(screen))", "seen": screen.seen, "fullScreen": screen.fullScreen, "away": screen.away, "onSpace": screen.panel.isOnActiveSpace, "concealed": screen.concealed, "alpha": screen.panel.alphaValue, "window": screen.panel.windowNumber,
              "panel": NSStringFromRect(screen.panel.frame), "want": NSStringFromRect(screen.place.panelFrame),
              "minSize": NSStringFromSize(screen.panel.minSize), "maxSize": NSStringFromSize(screen.panel.maxSize),
              "contentMax": NSStringFromSize(screen.panel.contentMaxSize), "contentMin": NSStringFromSize(screen.panel.contentMinSize), "body": NSStringFromRect(screen.place.hitRect(mode(screen)))] as [String: Any]
         }]
    }
    #endif
}
