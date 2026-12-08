import AppKit
import CoreGraphics

/// what the window server says about full screen and Mission Control around the island. none of it has a public call,
/// so the private symbols are looked up when first needed, and a macOS without them reads as nothing to step aside for.
enum IslandWindowServer {
    private typealias Connection = UInt32

    private static let library = dlopen(nil, RTLD_NOW)

    private static func symbol<F>(_ name: String, as type: F.Type) -> F? {
        guard let library, let found = dlsym(library, name) else { return nil }
        return unsafeBitCast(found, to: type)
    }

    private static let connection: Connection? = {
        guard let main = symbol("CGSMainConnectionID", as: (@convention(c) () -> Connection).self) else { return nil }
        let id = main()
        return id == 0 ? nil : id
    }()

    /// one point of rounding on each edge of a reported frame, half a point on a size read back.
    private static let edge: CGFloat = 1
    private static let sizeSlack: CGFloat = 0.5

    // MARK: Full screen

    /// the displays in full screen: a full screen Space showing there, or an app drawing its own full screen over it.
    @MainActor static func fullScreenDisplays() -> Set<CGDirectDisplayID> {
        let drawn = appDrawnFullScreen()
        guard let spaces = fullScreenSpaces() else { return drawn }
        return drawn.union(spaces)
    }

    // MARK: Full screen Spaces

    private typealias DisplaySpacesFn = @convention(c) (Connection) -> Unmanaged<CFArray>?
    private static let displaySpaces = symbol("CGSCopyManagedDisplaySpaces", as: DisplaySpacesFn.self)
    /// a full screen Space has type 4 and a desktop type 0, on current macOS.
    private static let fullScreenSpaceType = 4

    /// displays showing a full screen Space, nil where the window server can't say. with separate Spaces only a
    /// display's own Space counts, a shared Space applies to every display.
    @MainActor private static func fullScreenSpaces() -> Set<CGDirectDisplayID>? {
        guard let connection, let displaySpaces, let rows = displaySpaces(connection)?.takeRetainedValue() as? [[String: Any]] else { return nil }
        let ids = Dictionary(NSScreen.screens.map { (IslandPanels.key($0), IslandPanels.displayID($0)) }, uniquingKeysWith: { a, _ in a })
        return fullScreen(rows: rows, ids: ids, screens: NSScreen.screens.map(IslandPanels.displayID), separate: NSScreen.screensHaveSeparateSpaces)
    }

    /// `rows`: the window server's displays and their Spaces, `ids`: display ids by the display's UUID.
    static func fullScreen(rows: [[String: Any]], ids: [String: CGDirectDisplayID], screens: [CGDirectDisplayID], separate: Bool) -> Set<CGDirectDisplayID>? {
        let shown = rows.compactMap { row -> (id: CGDirectDisplayID?, fullScreen: Bool)? in
            let spaces = row["Spaces"] as? [[String: Any]] ?? []
            guard !spaces.isEmpty else { return nil }
            let full = Set(spaces.compactMap { space -> UInt64? in
                guard (space["type"] as? NSNumber)?.intValue == fullScreenSpaceType else { return nil }
                return (space["id64"] as? NSNumber)?.uint64Value
            })
            let current = ((row["Current Space"] as? [String: Any])?["id64"] as? NSNumber)?.uint64Value
            return ((row["Display Identifier"] as? String).flatMap { ids[$0] }, current.map(full.contains) == true)
        }
        guard !shown.isEmpty else { return nil }
        return Set(screens.filter { id in (separate ? shown.filter { $0.id == id } : shown).contains(where: \.fullScreen) })
    }

    // MARK: An app's own full screen

    struct Window: Equatable {
        let number: CGWindowID
        let ownerPID: pid_t
        let layer: Int
        let alpha: Double
        let bounds: CGRect
    }

    /// normal windows confirmed as full screen by an earlier read.
    @MainActor private static var confirmed = Set<CGWindowID>()

    /// games raise one borderless window over the menu bar on the current desktop, so Space reads never see them. video
    /// players fill the display with a normal window and hide the menu bar themselves. the presentation options are
    /// the frontmost app's, as it sets them itself.
    @MainActor private static func appDrawnFullScreen() -> Set<CGDirectDisplayID> {
        guard let windows = onScreenWindows() else { return [] }
        let menuBarHidden = !NSApp.currentSystemPresentationOptions.intersection([.autoHideMenuBar, .hideMenuBar]).isEmpty
        let result = covered(windows: windows, frontmostPID: NSWorkspace.shared.frontmostApplication?.processIdentifier,
                             ownPID: ProcessInfo.processInfo.processIdentifier, displays: activeDisplays(), menuBarHidden: menuBarHidden,
                             confirmed: confirmed)
        confirmed = result.confirmed
        return result.displays
    }

    /// the displays an app covers with its own full screen, judged per display, `windows` front to back.
    /// the app in front on a display owns its topmost visible normal window, so another app's window, or one the Dock
    /// raises over the display, never counts. that app covers the display with a window raised above normal windows
    /// (the frontmost app counts even with no normal window at all, as games), or with a normal window it hid the menu
    /// bar for. a zoomed window under a menu bar the listener auto-hides keeps the island. only the frontmost app sets
    /// the presentation options, so a normal window is confirmed while its app is frontmost and stays so, by window
    /// number, while it still fills the display, even behind another window. the frontmost app's leading normal window
    /// rechecks the menu bar, its other windows keep their confirmation when focus moves to another display.
    static func covered(windows: [Window], frontmostPID: pid_t?, ownPID: pid_t, displays: [CGDirectDisplayID: CGRect],
                        menuBarHidden: Bool, confirmed: Set<CGWindowID>) -> (displays: Set<CGDirectDisplayID>, confirmed: Set<CGWindowID>) {
        var covered = Set<CGDirectDisplayID>(), kept = Set<CGWindowID>()
        let frontmostWindow = windows.first { $0.layer == 0 && $0.alpha > 0 && $0.ownerPID == frontmostPID }?.number
        for (id, frame) in displays {
            let front = windows.first { $0.layer == 0 && $0.alpha > 0 && $0.ownerPID != ownPID && !$0.bounds.intersection(frame).isEmpty }?.ownerPID
            for window in windows where window.alpha > 0 && window.ownerPID != ownPID && fills(window.bounds, frame) {
                if window.layer > 0 {
                    if window.ownerPID == front || window.ownerPID == frontmostPID { covered.insert(id) }
                } else if window.layer == 0,
                          window.ownerPID == frontmostPID && menuBarHidden || confirmed.contains(window.number) && window.number != frontmostWindow {
                    kept.insert(window.number)
                    if window.ownerPID == front { covered.insert(id) }
                }
            }
        }
        return (covered, kept)
    }

    static func fills(_ window: CGRect, _ display: CGRect) -> Bool {
        guard !display.isEmpty else { return false }
        return window.insetBy(dx: -edge, dy: -edge).contains(display)
    }

    /// on screen, front to back, nil when the window server didn't answer.
    private static func onScreenWindows() -> [Window]? {
        guard let entries = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]
        else { return nil }
        return entries.compactMap { entry in
            guard let pid = (entry[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value,
                  let number = (entry[kCGWindowNumber as String] as? NSNumber)?.uint32Value,
                  let layer = (entry[kCGWindowLayer as String] as? NSNumber)?.intValue,
                  let bounds = entry[kCGWindowBounds as String] as? NSDictionary,
                  let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary) else { return nil }
            let alpha = (entry[kCGWindowAlpha as String] as? NSNumber)?.doubleValue ?? 1
            return Window(number: number, ownerPID: pid, layer: layer, alpha: alpha, bounds: rect)
        }
    }

    private static func activeDisplays() -> [CGDirectDisplayID: CGRect] {
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(0, nil, &count) == .success, count > 0 else { return [:] }
        var ids = [CGDirectDisplayID](repeating: 0, count: Int(count))
        guard CGGetActiveDisplayList(count, &ids, &count) == .success else { return [:] }
        var frames: [CGDirectDisplayID: CGRect] = [:]
        for id in ids.prefix(Int(count)) { frames[id] = CGDisplayBounds(id) }
        return frames
    }

    // MARK: Mission Control

    /// window manager and Dock layers of a full display overview window.
    private static let overviewLayer = 19
    private static let dockOverviewLayer = 18

    /// on macOS 27 Mission Control and App Exposé cover the display with a window manager window at layer 19, Show
    /// Desktop uses 18 and keeps the island. earlier systems had the Dock's overview window at 18. only a reason to
    /// probe, never a decision by itself, and the size check leaves Stage Manager's strip out.
    static func overviewShowing(on screen: CGRect) -> Bool {
        guard let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] else { return false }
        return windows.contains { window in
            let owner = window[kCGWindowOwnerName as String] as? String
            let layer = window[kCGWindowLayer as String] as? Int
            if owner == "Dock" { return layer == dockOverviewLayer }
            guard owner == "WindowManager", layer == overviewLayer, let bounds = window[kCGWindowBounds as String] as? [String: CGFloat] else { return false }
            return (bounds["Width"] ?? 0) >= screen.width - edge && (bounds["Height"] ?? 0) >= screen.height - edge
        }
    }

    /// nothing announces Mission Control. an invisible window resized just before reading back tells: outside it the new
    /// size reads back at once, inside it the window server animates and still reports the old one.
    @MainActor final class Probe {
        private let window: NSPanel
        private var grown = false

        init(collectionBehavior: NSWindow.CollectionBehavior) {
            window = NSPanel(contentRect: CGRect(x: 0, y: 0, width: T.islandProbeSmall, height: T.islandProbeSmall), styleMask: [.borderless, .nonactivatingPanel],
                             backing: .buffered, defer: false)
            window.isOpaque = false
            window.backgroundColor = .clear
            window.hasShadow = false
            window.alphaValue = 0
            window.ignoresMouseEvents = true
            window.hidesOnDeactivate = false
            window.isReleasedWhenClosed = false
            window.animationBehavior = .none
            window.collectionBehavior = collectionBehavior
            let content = NSView(frame: CGRect(x: 0, y: 0, width: T.islandProbeSmall, height: T.islandProbeSmall))
            content.wantsLayer = true
            window.contentView = content
        }

        func close() { window.orderOut(nil) }

        private func attach(level: NSWindow.Level, screen: CGRect) {
            if window.level != level { window.level = level }
            let side = grown ? T.islandProbeLarge : T.islandProbeSmall
            let frame = CGRect(x: screen.minX, y: screen.minY, width: side, height: side)
            if frame != window.frame { window.setFrame(frame, display: false) }
            if !window.isVisible { window.orderFrontRegardless() }
        }

        /// whether a frame set on an on-screen window now would be animated. unknown reads as immediate.
        func serverAnimatesFrames(level: NSWindow.Level, screen: CGRect) -> Bool {
            if !window.isVisible {
                attach(level: level, screen: screen)
                window.contentView?.layoutSubtreeIfNeeded()
                CATransaction.flush()
            }
            grown.toggle()
            attach(level: level, screen: screen)
            window.contentView?.layoutSubtreeIfNeeded()
            CATransaction.flush()
            let slack = IslandWindowServer.sizeSlack
            guard let layer = window.contentView?.layer, let committed = layer.presentation()?.bounds.size,
                  abs(committed.width - layer.bounds.width) <= slack, abs(committed.height - layer.bounds.height) <= slack,
                  window.windowNumber > 0,
                  let info = (CGWindowListCopyWindowInfo([.optionIncludingWindow], CGWindowID(window.windowNumber)) as? [[String: Any]])?.first,
                  let bounds = info[kCGWindowBounds as String] as? [String: CGFloat],
                  let width = bounds["Width"], let height = bounds["Height"] else { return false }
            return abs(width - window.frame.width) > slack || abs(height - window.frame.height) > slack
        }
    }

    // MARK: The island's own Space

    private typealias CreateFn = @convention(c) (Connection, Int32, CFDictionary?) -> UInt64
    private typealias SpacesFn = @convention(c) (Connection, CFArray) -> Int32
    private typealias WindowsFn = @convention(c) (Connection, CFArray, CFArray) -> Void
    private typealias DestroyFn = @convention(c) (Connection, UInt64) -> Void

    private struct SpaceCalls {
        let create: CreateFn
        let show: SpacesFn
        let hide: SpacesFn
        let add: WindowsFn
        let remove: WindowsFn
        let destroy: DestroyFn
    }

    private static let spaceCalls: SpaceCalls? = {
        guard let create = symbol("CGSSpaceCreate", as: CreateFn.self), let show = symbol("CGSShowSpaces", as: SpacesFn.self),
              let hide = symbol("CGSHideSpaces", as: SpacesFn.self), let add = symbol("CGSAddWindowsToSpaces", as: WindowsFn.self),
              let remove = symbol("CGSRemoveWindowsFromSpaces", as: WindowsFn.self), let destroy = symbol("CGSSpaceDestroy", as: DestroyFn.self)
        else { return nil }
        return SpaceCalls(create: create, show: show, hide: hide, add: add, remove: remove, destroy: destroy)
    }()

    /// a Space of the island's own, over the desktops. a stationary window stays put when the desktop is revealed but
    /// slides away with a desktop swipe, a window joined here before it first shows belongs to no desktop, as the menu
    /// bar. without the calls the island slides with the desktop.
    final class Space {
        /// any flag but 1 has the desktop icons drawn in this Space.
        private static let plainSpace: Int32 = 1

        private let calls: SpaceCalls
        private let connection: Connection
        private let space: UInt64
        private var windows = Set<Int>()
        private var closed = false

        init?() {
            guard let calls = IslandWindowServer.spaceCalls, let connection = IslandWindowServer.connection else { return nil }
            let space = calls.create(connection, Self.plainSpace, nil)
            guard space != 0 else { return nil }
            self.calls = calls
            self.connection = connection
            self.space = space
            _ = calls.show(connection, [NSNumber(value: space)] as CFArray)
        }

        /// before the window is first ordered in, or it stays on its desktop too.
        func add(_ window: NSWindow) {
            guard !closed, window.windowNumber > 0, windows.insert(window.windowNumber).inserted else { return }
            calls.add(connection, [NSNumber(value: window.windowNumber)] as CFArray, [NSNumber(value: space)] as CFArray)
        }

        /// windows leave first, a window whose only Space is destroyed never shows again.
        func close() {
            guard !closed else { return }
            closed = true
            if !windows.isEmpty {
                calls.remove(connection, windows.map { NSNumber(value: $0) } as CFArray, [NSNumber(value: space)] as CFArray)
                windows.removeAll()
            }
            _ = calls.hide(connection, [NSNumber(value: space)] as CFArray)
            calls.destroy(connection, space)
        }
    }
}
