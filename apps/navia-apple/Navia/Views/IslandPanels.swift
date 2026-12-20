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
    @ObservationIgnored private let overlay = IslandWindowServer.Space()
    @ObservationIgnored private(set) var concealed = false
    @ObservationIgnored private var probe: IslandWindowServer.Probe?
    @ObservationIgnored private var overviewTimer: Timer?
    @ObservationIgnored private var overviewWasVisible = false
    @ObservationIgnored private var lastProbe: CFTimeInterval = 0
    @ObservationIgnored private var desktopReadings = 0
    /// free room beside the camera, nil while unknown or taken, which folds the wings.
    @ObservationIgnored private(set) var menuRoom: CGFloat?
    /// status item slots on this bar from Accessibility, and status windows from the window list.
    @ObservationIgnored private var hostedItems: [CGRect] = []
    @ObservationIgnored private var windowItems: [CGRect] = []
    @ObservationIgnored private var windowsReadAt: CFTimeInterval = -.infinity
    @ObservationIgnored private var onWings = false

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
        // moves over its empty area come here while it takes clicks, so they can let go at once.
        panel.acceptsMouseMovedEvents = true
        self.panel = panel
        menuRoom = shell.islandCoversMenus ? openRoom : nil
        refold()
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
        var place = place
        place.folded = self.place.folded
        if place != self.place { self.place = place }
        keepFrame()
        refold()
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
            takeClicks(false)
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
        let overview = IslandWindowServer.overviewShowing(on: place.screen)
        let appeared = overview && !overviewWasVisible
        overviewWasVisible = overview
        guard overview || concealed else { return }
        let now = CACurrentMediaTime()
        let every = concealed && !overview ? T.islandOverviewFast : T.islandOverviewProbe
        guard appeared || now - lastProbe >= every else { return }
        lastProbe = now
        let probe = probe ?? IslandWindowServer.Probe(collectionBehavior: panel.collectionBehavior)
        self.probe = probe
        if probe.serverAnimatesFrames(level: panel.level, screen: place.screen) {
            desktopReadings = 0
            guard !concealed else { return }
            concealed = true
            hovering = false
            takeClicks(false)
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

    // MARK: The menu bar

    /// a hung island on a display showing a menu bar, out of full screen.
    var watchesBar: Bool {
        place.hangs && seen && !fullScreen && (NSScreen.screensHaveSeparateSpaces || NSScreen.screens.first?.frame == place.screen)
    }

    /// the room with nothing measured, for an island that may cover the menus.
    var openRoom: CGFloat? { place.menuBar.room(beside: []) }

    func setMenuRoom(_ room: CGFloat?) {
        guard room != menuRoom else { return }
        menuRoom = room
        refold()
    }

    func setHostedItems(_ items: [CGRect]) {
        guard items != hostedItems else { return }
        hostedItems = items
        refold()
    }

    /// before macOS 27 each status item has its own window, read from the window list as the pointer reaches the wings,
    /// and again while one sits under them.
    func readWindows(_ pointer: CGPoint, mode: IslandMode, now: CFTimeInterval) -> Bool {
        let on = watchesBar && mode == .rest && place.wingsRect.contains(pointer)
        let entered = on && !onWings
        onWings = on
        let covered = place.menuBar.covers(place.wingsRect, with: windowItems)
        guard watchesBar, entered || (on || covered) && now - windowsReadAt >= T.islandStatusWindows else {
            if !on, !covered, !windowItems.isEmpty { windowItems = [] }
            return entered
        }
        windowsReadAt = now
        let bar = place.menuBar
        let items = IslandMenuBar.statusWindows(top: NSScreen.screens.first?.frame.maxY ?? place.screen.maxY, skipping: panel.windowNumber)
            .filter(bar.fits).compactMap(bar.visible)
        if items != windowItems {
            windowItems = items
            refold()
        }
        return entered
    }

    func clearBar() {
        hostedItems = []
        windowItems = []
        onWings = false
        menuRoom = openRoom
        refold()
    }

    /// the wings fold while a status item sits under them or the menus leave too little room.
    private func refold() {
        let items = hostedItems + windowItems
        let covered = place.menuBar.covers(place.wingsRect, with: items)
        let fold = place.hangs && (covered || (menuRoom ?? 0) < T.islandWing)
        if fold != place.folded { place.folded = fold }
    }

    /// a status item under this point takes its click, the camera never has one.
    private func itemOwns(_ pointer: CGPoint) -> Bool {
        let point = CGPoint(x: pointer.x, y: min(pointer.y, place.screen.maxY - IslandMenuBar.topRow))
        guard !place.cameraBox.contains(point) else { return false }
        return (hostedItems + windowItems).contains { $0.contains(point) }
    }

    func near(_ pointer: CGPoint) -> Bool {
        seen && place.hitRect(.open).insetBy(dx: -T.islandNearRoom, dy: -T.islandNearRoom).contains(pointer)
    }

    /// outside the body, and on a status item under the resting island, clicks pass through to what's below.
    func owns(_ pointer: CGPoint, mode: IslandMode) -> Bool {
        seen && place.hitRect(mode).contains(pointer) && !(mode == .rest && itemOwns(pointer))
    }

    /// a panel taking clicks takes them across its whole frame, empty area and all, so it does only while the
    /// pointer is on the body.
    var takesClicks: Bool { !panel.ignoresMouseEvents }

    func takeClicks(_ on: Bool) {
        if panel.ignoresMouseEvents == on { panel.ignoresMouseEvents = !on }
    }

    func track(_ pointer: CGPoint, mode: IslandMode, now: CFTimeInterval) {
        let inside = owns(pointer, mode: mode)
        takeClicks(inside)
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
/// no event monitor is needed. With Accessibility its wings fold away from status items, and from menus unless it covers them.
@MainActor @Observable final class IslandPanels {
    static let shared = IslandPanels()

    private(set) var peeking = false
    @ObservationIgnored private weak var shell: ShellModel?
    @ObservationIgnored private var screens: [String: IslandScreen] = [:]
    @ObservationIgnored private var timer: Timer?
    /// pointer moves, watched only while a panel takes clicks.
    @ObservationIgnored private var pointerWatch: [Any] = []
    /// An app can enter or leave its own full screen while it stays in front, with no Space or app change to tell.
    @ObservationIgnored private var fullScreenTimer: Timer?
    @ObservationIgnored private var fullScreenDisplays: Set<CGDirectDisplayID> = []
    /// Locked, asleep, screen saver or another user, any of them hides it.
    @ObservationIgnored private var awayFor = Set<String>()
    private var away: Bool { !awayFor.isEmpty }
    @ObservationIgnored private var lastSong: String?
    @ObservationIgnored private var peekEnd: Task<Void, Never>?
    @ObservationIgnored private var observers: [(NotificationCenter, NSObjectProtocol)] = []
    @ObservationIgnored private var menuTimer: Timer?
    @ObservationIgnored private var menuReading = false
    @ObservationIgnored private var menuGeneration = 0
    @ObservationIgnored private var statusTimer: Timer?
    @ObservationIgnored private var statusReading = false
    @ObservationIgnored private var statusGeneration = 0
    @ObservationIgnored private var statusReadAt: CFTimeInterval = -.infinity
    @ObservationIgnored private let menuQueue = DispatchQueue(label: "navia.island.menubar", qos: .utility)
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
        // a folded island doesn't peek, which would cover the menus and items it folded for.
        return screen.hovering ? .open : peeking && !screen.fullScreen && !screen.place.folded ? .peek : .rest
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
            _ = (shell.islandShown, shell.islandLyrics, shell.islandDisplay, shell.islandFullScreen, shell.islandCoversMenus, AccessibilityAccess.shared.granted, shell.player.current?.id)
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
                island.move(to: IslandPlace(screen, lyrics: shell.islandLyrics), display: display)
            } else {
                screens[key] = IslandScreen(place: IslandPlace(screen, lyrics: shell.islandLyrics), display: display, shell: shell, panels: self)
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
        syncMenuBar()
        let every = pollEvery
        if every == nil { for screen in screens.values { screen.takeClicks(false) } }
        watchPointer()
        guard every != timer?.timeInterval else { return }
        timer?.invalidate()
        timer = every.map { every in
            Timer.scheduledTimer(withTimeInterval: every, repeats: true) { _ in MainActor.assumeIsolated { IslandPanels.shared.tick() } }
        }
    }

    private func tick() {
        let pointer = NSEvent.mouseLocation, now = CACurrentMediaTime()
        var entered = false
        for screen in screens.values {
            let mode = mode(screen)
            if screen.readWindows(pointer, mode: mode, now: now) { entered = true }
            screen.track(pointer, mode: mode, now: now)
        }
        if entered { readStatus(now: true) }
        updateOpen()
        retime()
    }

    /// the timer can lag a move off the body (a busy or throttled main thread, another run loop mode), and until it
    /// runs, the panel would take clicks meant for the window under its empty area. moves let go at once.
    private func watchPointer() {
        let wanted = screens.values.contains(where: \.takesClicks)
        guard wanted == pointerWatch.isEmpty else { return }
        if wanted {
            let moved: (NSEvent) -> Void = { _ in MainActor.assumeIsolated { IslandPanels.shared.pointerMoved() } }
            pointerWatch = [NSEvent.addGlobalMonitorForEvents(matching: .mouseMoved, handler: moved) as Any?,
                            NSEvent.addLocalMonitorForEvents(matching: .mouseMoved) { moved($0); return $0 } as Any?].compactMap { $0 }
        } else {
            pointerWatch.forEach(NSEvent.removeMonitor)
            pointerWatch = []
        }
    }

    private func pointerMoved() {
        let pointer = NSEvent.mouseLocation
        for screen in screens.values where screen.takesClicks && !screen.owns(pointer, mode: mode(screen)) { screen.takeClicks(false) }
        watchPointer()
    }

    // MARK: Full screen

    /// A steady full screen costs one window list read a second, and only a change moves the panels.
    private func readFullScreen(force: Bool = false) {
        let displays = screens.isEmpty ? [] : IslandWindowServer.fullScreenDisplays()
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

    // MARK: The menu bar

    private var barScreens: [String: IslandScreen] { screens.filter { $0.value.watchesBar } }

    private static var menuOwner: pid_t? {
        NSWorkspace.shared.menuBarOwningApplication?.processIdentifier ?? (NSApp.isActive ? getpid() : nil)
    }

    /// covering the menus needs no measuring, only a status item folds the wings. not covering them needs Accessibility,
    /// and without it, or a measurement in time, the wings stay folded.
    private func syncMenuBar() {
        let watched = barScreens
        for screen in screens.values where !screen.watchesBar { screen.clearBar() }
        syncStatus(watched)
        guard !watched.isEmpty, shell?.islandCoversMenus == false else {
            stopMenuTimer()
            for screen in watched.values { screen.setMenuRoom(screen.openRoom) }
            return
        }
        guard AccessibilityAccess.shared.granted else {
            stopMenuTimer()
            for screen in watched.values { screen.setMenuRoom(nil) }
            return
        }
        guard menuTimer == nil else { return }
        let timer = Timer(timeInterval: T.islandMenuEvery, repeats: true) { _ in MainActor.assumeIsolated { IslandPanels.shared.readMenuRoom() } }
        timer.tolerance = T.islandMenuTolerance
        RunLoop.main.add(timer, forMode: .common)
        menuTimer = timer
        readMenuRoom()
    }

    private func stopMenuTimer() {
        menuTimer?.invalidate()
        menuTimer = nil
        menuGeneration += 1
    }

    /// the menus on show belong to the menu bar's owner, which isn't the frontmost app while an accessory app has focus.
    private func readMenuRoom() {
        guard menuTimer != nil, !menuReading else { return }
        let watched = barScreens
        guard let pid = Self.menuOwner else {
            for screen in watched.values { screen.setMenuRoom(nil) }
            return
        }
        menuReading = true
        menuGeneration += 1
        let generation = menuGeneration
        let top = NSScreen.screens.first?.frame.maxY ?? 0, wait = T.islandMenuWait, readWait = T.islandMenuReadWait
        let bars = watched.map { key, screen in (key, screen.place.menuBar, screen.panel.windowNumber) }
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(T.islandMenuWait))
            guard let self, self.menuReading, self.menuGeneration == generation else { return }
            for screen in self.barScreens.values { screen.setMenuRoom(nil) }
        }
        menuQueue.async {
            var rooms: [String: CGFloat?] = [:]
            for (key, bar, window) in bars {
                rooms[key] = bar.measuredRoom(owner: pid, top: top, skipping: window, wait: wait, readWait: readWait)
            }
            let measured = rooms
            Task { @MainActor in IslandPanels.shared.menuMeasured(measured, pid: pid, generation: generation) }
        }
    }

    private func menuMeasured(_ rooms: [String: CGFloat?], pid: pid_t, generation: Int) {
        menuReading = false
        guard menuTimer != nil else { return }
        guard menuGeneration == generation, Self.menuOwner == pid else { readMenuRoom(); return }
        for (key, room) in rooms { screens[key]?.setMenuRoom(room) }
    }

    /// on macOS 27 the status items share one bar window, so their slots come from Accessibility: quickly while the
    /// pointer is on a menu bar, rarely otherwise.
    private func syncStatus(_ watched: [String: IslandScreen]) {
        guard #available(macOS 27, *), AccessibilityAccess.shared.granted, !watched.isEmpty else {
            statusTimer?.invalidate()
            statusTimer = nil
            statusGeneration += 1
            statusReadAt = -.infinity
            for screen in screens.values { screen.setHostedItems([]) }
            return
        }
        guard statusTimer == nil else { return }
        let timer = Timer(timeInterval: T.islandMenuEvery, repeats: true) { _ in MainActor.assumeIsolated { IslandPanels.shared.readStatus() } }
        timer.tolerance = T.islandMenuTolerance
        RunLoop.main.add(timer, forMode: .common)
        statusTimer = timer
        readStatus(now: true)
    }

    /// `now`: the pointer just reached the wings, which can need a fresh slot.
    private func readStatus(now: Bool = false) {
        guard statusTimer != nil, !statusReading else { return }
        let bars = barScreens.mapValues(\.place.menuBar)
        guard !bars.isEmpty, let top = NSScreen.screens.first?.frame.maxY else { return }
        let pointer = NSEvent.mouseLocation, wait = T.islandMenuWait, readWait = T.islandMenuReadWait
        let near = bars.values.contains { $0.rect.insetBy(dx: 0, dy: -T.islandMenuBarReach).contains(pointer) }
        let time = CACurrentMediaTime()
        guard now || time - statusReadAt >= (near ? T.islandStatusNear : T.islandStatusFar) else { return }
        statusReadAt = time
        statusReading = true
        statusGeneration += 1
        let generation = statusGeneration
        menuQueue.async {
            let frames = IslandMenuBar.slots(on: bars, top: top, wait: wait, readWait: readWait)
            Task { @MainActor in IslandPanels.shared.statusRead(frames, bars: bars, generation: generation) }
        }
    }

    private func statusRead(_ frames: [String: [CGRect]], bars: [String: IslandMenuBar], generation: Int) {
        statusReading = false
        guard statusTimer != nil, statusGeneration == generation, barScreens.mapValues(\.place.menuBar) == bars else { return }
        for (key, screen) in screens { screen.setHostedItems(frames[key] ?? []) }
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
        menuGeneration += 1
        statusGeneration += 1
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
        ["peeking": peeking, "away": away, "polling": timer?.timeInterval ?? 0, "coversMenus": shell?.islandCoversMenus ?? true,
         "accessibility": AccessibilityAccess.shared.granted, "menuTimer": menuTimer != nil, "statusTimer": statusTimer != nil,
         "islands": screens.map { key, screen in
             ["key": key, "camera": "\(screen.place.camera)", "mode": "\(mode(screen))", "seen": screen.seen, "fullScreen": screen.fullScreen, "away": screen.away, "onSpace": screen.panel.isOnActiveSpace, "concealed": screen.concealed, "alpha": screen.panel.alphaValue, "window": screen.panel.windowNumber,
              "panel": NSStringFromRect(screen.panel.frame), "want": NSStringFromRect(screen.place.panelFrame),
              "minSize": NSStringFromSize(screen.panel.minSize), "maxSize": NSStringFromSize(screen.panel.maxSize),
              "contentMax": NSStringFromSize(screen.panel.contentMaxSize), "contentMin": NSStringFromSize(screen.panel.contentMinSize), "body": NSStringFromRect(screen.place.hitRect(mode(screen)))] as [String: Any]
         }]
    }
    #endif
}
