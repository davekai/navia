import AppKit
import NaviaCoreFFI
import SwiftUI

@main
struct NaviaApp: App {
    @State private var shell: ShellModel
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate

    init() {
        BundleMove.carrySettings() // Before anything reads a setting.
        SettingsStore.applyStaged()
        // images are kept by Navia's own caches, so the system's URL cache keeps none in memory.
        URLCache.shared.memoryCapacity = 0
        startLogging(subsystem: Log.subsystem) // before the shell starts the core.
        #if DEBUG
        let unsorted = SettingsStore.unclassified()
        if !unsorted.isEmpty { Log.app.error("name these defaults in settings_transfer/registry.rs: \(unsorted.joined(separator: ", "), privacy: .public)") }
        #endif
        _shell = State(initialValue: ShellModel())
        NSApplication.shared.appearance = NSAppearance(named: .darkAqua)
        _ = Motion.shared // before anything animates.
        _ = LowPower.shared
        _ = Heat.shared
    }

    static let mainWindowID = "main"

    var body: some Scene {
        Window("Navia", id: Self.mainWindowID) {
            RootView(shell: shell)
                .frame(minWidth: T.windowMinW, minHeight: T.windowMinH - shell.titleAreaH)
                #if DEBUG
                .background(DiagnosticsRunner(shell: shell))
                #endif
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1400, height: 875)
        .commands { NaviaCommands(shell: shell) }
    }
}

/// Clicking the Dock icon while the mini player is up brings the main window back.
final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        guard MiniPlayer.shared.isOpen else { return true }
        MiniPlayer.shared.close()
        return false
    }

    /// closing the main window quits Navia, but not while the mini player stands in for it.
    func applicationDidFinishLaunching(_ notification: Notification) {
        NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: nil, queue: .main) { note in
            let closing = ObjectIdentifier(note.object as AnyObject)
            MainActor.assumeIsolated {
                guard let main = MiniPlayer.shared.mainWindow, ObjectIdentifier(main) == closing else { return }
                if MiniPlayer.shared.isOpen { MiniPlayer.shared.mainClosed(); return }
                DispatchQueue.main.async { NSApp.terminate(nil) }
            }
        }
    }

    /// AppKit counts an ordered-out window as closed, so the island hiding in full screen would quit Navia.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
}

/// Handles a double-click on the top bar's empty space or the sidebar header the way the system's title bar
/// setting asks, since the content covers the title bar.
/// two paths catch it, so it acts exactly once. on the bar itself an event monitor acts before the window sees it,
/// since AppKit ignores real double-clicks there. elsewhere this responder sits between the content view and the
/// window frame and only gets clicks no view took.
@MainActor final class TitlebarDoubleClick: NSResponder {
    private weak var window: NSWindow?
    private static var installed: [ObjectIdentifier: TitlebarDoubleClick] = [:]

    private static var monitor: Any?

    /// Puts the responder in place, again whenever AppKit rebuilds the chain.
    static func install(in window: NSWindow) {
        if monitor == nil {
            monitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { event in
                let handled = MainActor.assumeIsolated { () -> Bool in
                    guard event.clickCount == 2, let window = event.window, installed[ObjectIdentifier(window)] != nil,
                          inTopBar(event, window), onBar(event, window) else { return false }
                    perform(on: window)
                    return true
                }
                return handled ? nil : event
            }
        }
        guard let content = window.contentView, let frame = content.superview else { return }
        let key = ObjectIdentifier(window)
        let responder = installed[key] ?? TitlebarDoubleClick()
        installed[key] = responder
        responder.window = window
        guard content.nextResponder !== responder else { return }
        responder.nextResponder = frame
        content.nextResponder = responder
    }

    override func mouseDown(with event: NSEvent) {
        // over a band, a click no view took was on a control: a pill's padding, its glyph, a dimmed button.
        if event.clickCount == 2, let window, Self.inTopBar(event, window), !Self.onBar(event, window), !TopBandView.lies(under: event, in: window) {
            Self.perform(on: window)
            return
        }
        nextResponder?.mouseDown(with: event)
    }

    /// the click is on the bar itself: a `TopBand`, or the title bar's own empty space, as over the sidebar. never
    /// asked of other views, since SwiftUI's and a text editor both answer that they let the window move.
    private static func onBar(_ event: NSEvent, _ window: NSWindow) -> Bool {
        guard let root = window.contentView?.superview, let hit = root.hitTest(root.convert(event.locationInWindow, from: nil)) else { return false }
        if hit is TopBandView { return true }
        guard let bar = window.standardWindowButton(.closeButton)?.superview else { return false }
        return hit.isDescendant(of: bar) && hit.mouseDownCanMoveWindow
    }

    /// also holds the sidebar header.
    static func inTopBar(_ event: NSEvent, _ window: NSWindow) -> Bool {
        guard let content = window.contentView, !window.styleMask.contains(.fullScreen) else { return false }
        return content.bounds.height - event.locationInWindow.y <= T.topbarH
    }

    /// The system setting: `Maximize` (the default), `Minimize` or `None`. Older systems only have
    /// `AppleMiniaturizeOnDoubleClick`. `Fill` has no public call, so it zooms too.
    static var action: String {
        let defaults = UserDefaults.standard
        if let action = defaults.string(forKey: "AppleActionOnDoubleClick") { return action }
        return defaults.bool(forKey: "AppleMiniaturizeOnDoubleClick") ? "Minimize" : "Maximize"
    }

    #if DEBUG
    /// The last action taken, for CoreCheck. `-naviaDoubleClickDry YES` only records it.
    static var last = ""
    static var performed = 0
    static var dry: Bool { UserDefaults.standard.bool(forKey: "naviaDoubleClickDry") }
    #endif

    private static func perform(on window: NSWindow) {
        let action = action
        #if DEBUG
        last = action
        if dry { return }
        performed += 1
        #endif
        switch action {
        case "None": break
        case "Minimize": window.miniaturize(nil)
        default: window.zoom(nil)
        }
    }
}

struct WindowConfigurator: NSViewRepresentable {
    let translucent: Bool
    let shell: ShellModel

    func makeNSView(context: Context) -> NSView {
        let view = ConfiguringView()
        MiniPlayer.shared.openMain = context.environment.openWindow
        view.shell = shell
        view.translucent = translucent
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        guard let view = nsView as? ConfiguringView else { return }
        view.translucent = translucent
        view.applyBackground()
    }

    private final class ConfiguringView: NSView {
        private var observers: [NSObjectProtocol] = []
        var shell: ShellModel?
        var translucent = false

        isolated deinit { observers.forEach(NotificationCenter.default.removeObserver) }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window else { return }
            MiniPlayer.shared.mainWindow = window
            if let shell { IslandPanels.shared.start(shell: shell) }
            window.titleVisibility = .hidden
            window.titlebarAppearsTransparent = true
            window.styleMask.insert(.fullSizeContentView)
            applyBackground()
            noteTitleArea(of: window)
            TitlebarDoubleClick.install(in: window)
            PointerGate.install()
            // AppKit gives a window's first text field focus on open, which draws its focus ring and takes Space away from play and pause.
            DispatchQueue.main.async { [weak window] in
                guard let window, window.firstResponder is NSText else { return }
                window.makeFirstResponder(nil)
            }
            guard observers.isEmpty else { return }
            let center = NotificationCenter.default
            // the split view's toolbar arrives after the window and moves the buttons down into its taller title row.
            if let close = window.standardWindowButton(.closeButton) {
                close.postsFrameChangedNotifications = true
                observers.append(center.addObserver(forName: NSView.frameDidChangeNotification, object: close, queue: .main) { [weak self, weak window] _ in
                    MainActor.assumeIsolated {
                        guard let self, let window else { return }
                        self.noteTitleArea(of: window)
                    }
                })
            }
            for name in [NSWindow.didResizeNotification, NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification,
                         NSWindow.willEnterFullScreenNotification, NSWindow.didEnterFullScreenNotification, NSWindow.didExitFullScreenNotification] {
                observers.append(center.addObserver(forName: name, object: window, queue: .main) { [weak self, weak window] note in
                    let entering = note.name == NSWindow.willEnterFullScreenNotification
                    MainActor.assumeIsolated {
                        guard let self, let window else { return }
                        self.noteTitleArea(of: window)
                        TitlebarDoubleClick.install(in: window)
                        // The style mask isn't updated yet when entering starts, and going solid first keeps the transition clean.
                        let full = entering || window.styleMask.contains(.fullScreen)
                        if self.shell?.inFullScreen != full { self.shell?.inFullScreen = full }
                    }
                })
            }
            // while the window is dragged to a new size, layout snaps to each size with no animation.
            for name in [NSWindow.willStartLiveResizeNotification, NSWindow.didEndLiveResizeNotification] {
                let starting = name == NSWindow.willStartLiveResizeNotification
                observers.append(center.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.shell?.liveResizing = starting }
                })
            }
            ArtworkLoader.shared.setDisplaySpace(window.screen?.colorSpace?.cgColorSpace)
            for name in [NSWindow.didChangeScreenNotification, NSWindow.didChangeScreenProfileNotification] {
                observers.append(center.addObserver(forName: name, object: window, queue: .main) { [weak window] _ in
                    MainActor.assumeIsolated { ArtworkLoader.shared.setDisplaySpace(window?.screen?.colorSpace?.cgColorSpace) }
                })
            }
            // Occlusion covers minimized, fully covered, another Space and a hidden app, and has the final say.
            observers.append(center.addObserver(forName: NSWindow.didChangeOcclusionStateNotification, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.revealing = false
                    self?.updateShown()
                }
            })
            // Going away ends a reveal at once. Coming back is left to occlusion.
            let going: Set<Notification.Name> = [NSWindow.didMiniaturizeNotification, NSApplication.didHideNotification]
            for (name, object) in [(NSWindow.didMiniaturizeNotification, window), (NSWindow.didDeminiaturizeNotification, window),
                                   (NSApplication.didHideNotification, nil), (NSApplication.didUnhideNotification, nil)] as [(Notification.Name, NSWindow?)] {
                let leaving = going.contains(name)
                observers.append(center.addObserver(forName: name, object: object, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated {
                        if leaving { self?.revealing = false }
                        self?.updateShown()
                    }
                })
            }
            // With the mini player setting on, minimizing opens it and leaves the window in the Dock. The window coming
            // back closes it.
            observers.append(center.addObserver(forName: NSWindow.didMiniaturizeNotification, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let shell = self?.shell, shell.miniOnMinimize else { return }
                    MiniPlayer.shared.open(shell: shell, forMinimize: true)
                }
            })
            observers.append(center.addObserver(forName: NSWindow.didDeminiaturizeNotification, object: window, queue: .main) { _ in
                MainActor.assumeIsolated {
                    if MiniPlayer.shared.openedForMinimize { MiniPlayer.shared.close() }
                }
            })
            // Occlusion only reports visible once a restore from the Dock has finished animating, and the animation shows
            // whatever the window last drew. So catch up as the window starts coming back, on unhide and on AppKit's
            // undocumented "will become visible" notice. It's observed by name, so without it occlusion still works.
            observers.append(center.addObserver(forName: NSApplication.willUnhideNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.startReveal() }
            })
            observers.append(center.addObserver(forName: NSNotification.Name("_NSWindowWillBecomeVisible"), object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.startReveal() }
            })
            updateShown()
        }

        /// The window is coming back. Views stay live until occlusion says otherwise, or a second at most in case it
        /// comes back covered and occlusion never changes.
        private var revealing = false
        private var revealCheck: Task<Void, Never>?

        private func startReveal() {
            revealing = true
            updateShown()
            revealCheck?.cancel()
            revealCheck = Task { [weak self] in
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled, let self else { return }
                self.revealing = false
                self.updateShown()
            }
        }

        /// Whether anyone can see the window. Nothing visual runs while they can't.
        private func updateShown() {
            guard let window, let shell else { return }
            let putAway = window.isMiniaturized || NSApp.isHidden
            let visible = window.occlusionState.contains(.visible) && !putAway
            shell.setWindowShown(visible || revealing, putAway: putAway)
        }

        func applyBackground() {
            guard let window, window.isOpaque == translucent || window.backgroundColor != background else { return }
            window.isOpaque = !translucent
            window.backgroundColor = background
            window.invalidateShadow()
        }

        /// the system's window background takes the wallpaper tint when that setting is on.
        private var background: NSColor { translucent ? .clear : .windowBackgroundColor }

        private func noteTitleArea(of window: NSWindow) {
            let titleArea = window.frame.height - window.contentLayoutRect.height
            if shell?.titleAreaH != titleArea { shell?.titleAreaH = titleArea }
            // in full screen the buttons live in the system's own toolbar window, so measure in theirs.
            guard let close = window.standardWindowButton(.closeButton), let home = close.window else { return }
            let mid = home.frame.height - close.convert(close.bounds, to: nil).midY
            if shell?.windowButtonsMidY != mid { shell?.windowButtonsMidY = mid }
        }
    }
}
