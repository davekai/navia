// SPDX-License-Identifier: GPL-3.0-or-later

import AppKit
import CoreGraphics

/// The displays in full screen: a full screen Space showing there, or an app drawing its own full screen over it.
enum FullScreenWatch {
    static func displays() -> Set<CGDirectDisplayID> {
        let drawn = appDrawn()
        guard let spaces = SpaceTopology.read() else { return drawn }
        let separate = NSScreen.screensHaveSeparateSpaces
        return drawn.union(NSScreen.screens.map(IslandPanels.displayID).filter { spaces.fullScreen(on: $0, separateSpaces: separate) })
    }

    // MARK: An app's own full screen

    /// Games raise one borderless window over the menu bar on the current desktop, so Space queries never see them.
    /// Video players fill the display with a normal window and hide the menu bar themselves.
    struct WindowInfo: Equatable {
        let number: CGWindowID
        let ownerPID: pid_t
        let layer: Int
        let alpha: Double
        let bounds: CGRect
    }

    /// The displays an app covers with its own full screen, judged per display. `windows` run front to back.
    /// The app in front on a display owns its topmost visible normal window, so another app's window, or one the Dock
    /// raises over the display, never counts. That app covers the display with a window raised above normal windows
    /// (the frontmost app counts even with no normal window at all, as games), or with a normal window it hid the menu
    /// bar for. A zoomed window under a menu bar the listener auto-hides keeps the island. Only the frontmost app sets
    /// the presentation options, so a normal window is confirmed while its app is frontmost and stays so, by window
    /// number, while it still fills the display, even behind another window. The frontmost app's leading normal window
    /// rechecks the menu bar, its other windows keep their confirmation when focus moves to another display.
    static func covered(windows: [WindowInfo], frontmostPID: pid_t?, ownPID: pid_t, displays: [CGDirectDisplayID: CGRect],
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

    /// A point of rounding on each edge.
    static func fills(_ window: CGRect, _ display: CGRect) -> Bool {
        guard !display.isEmpty else { return false }
        return window.insetBy(dx: -1, dy: -1).contains(display)
    }

    /// Normal windows confirmed as full screen by an earlier read, main thread only.
    @MainActor private static var confirmed = Set<CGWindowID>()

    /// The presentation options are the frontmost app's, as it sets them itself.
    @MainActor static func appDrawn() -> Set<CGDirectDisplayID> {
        guard let windows = onScreenWindows() else { return [] }
        let menuBarHidden = !NSApp.currentSystemPresentationOptions.intersection([.autoHideMenuBar, .hideMenuBar]).isEmpty
        let result = covered(windows: windows, frontmostPID: NSWorkspace.shared.frontmostApplication?.processIdentifier,
                             ownPID: ProcessInfo.processInfo.processIdentifier, displays: activeDisplays(), menuBarHidden: menuBarHidden,
                             confirmed: confirmed)
        confirmed = result.confirmed
        return result.displays
    }

    /// On screen, front to back, or nil when the window server didn't answer.
    static func onScreenWindows() -> [WindowInfo]? {
        guard let entries = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]
        else { return nil }
        return entries.compactMap { entry in
            guard let pid = (entry[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value,
                  let number = (entry[kCGWindowNumber as String] as? NSNumber)?.uint32Value,
                  let layer = (entry[kCGWindowLayer as String] as? NSNumber)?.intValue,
                  let bounds = entry[kCGWindowBounds as String] as? NSDictionary,
                  let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary) else { return nil }
            let alpha = (entry[kCGWindowAlpha as String] as? NSNumber)?.doubleValue ?? 1
            return WindowInfo(number: number, ownerPID: pid, layer: layer, alpha: alpha, bounds: rect)
        }
    }

    static func activeDisplays() -> [CGDirectDisplayID: CGRect] {
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(0, nil, &count) == .success, count > 0 else { return [:] }
        var ids = [CGDirectDisplayID](repeating: 0, count: Int(count))
        guard CGGetActiveDisplayList(count, &ids, &count) == .success else { return [:] }
        var frames: [CGDirectDisplayID: CGRect] = [:]
        for id in ids.prefix(Int(count)) { frames[id] = CGDisplayBounds(id) }
        return frames
    }
}

/// Which Space each display shows, from the window server. It has no public call, so the symbols are looked up when
/// first needed and a macOS without them reads nil, leaving only an app's own full screen.
struct SpaceTopology {
    struct Display {
        let id: CGDirectDisplayID?
        let fullScreenSpaces: Set<UInt64>
        let current: UInt64?
    }

    let displays: [Display]

    /// With separate Spaces only the display's own Space counts. A shared Space applies to every display.
    func fullScreen(on id: CGDirectDisplayID, separateSpaces: Bool) -> Bool {
        (separateSpaces ? displays.filter { $0.id == id } : displays).contains { display in
            display.current.map { display.fullScreenSpaces.contains($0) } == true
        }
    }

    private typealias Connection = UInt32
    private typealias ConnectionFn = @convention(c) () -> Connection
    private typealias DisplaySpacesFn = @convention(c) (Connection) -> Unmanaged<CFArray>?

    private static let functions: (Connection, DisplaySpacesFn)? = {
        guard let handle = dlopen(nil, RTLD_NOW), let connection = dlsym(handle, "CGSMainConnectionID"),
              let spaces = dlsym(handle, "CGSCopyManagedDisplaySpaces") else { return nil }
        let id = unsafeBitCast(connection, to: ConnectionFn.self)()
        return id == 0 ? nil : (id, unsafeBitCast(spaces, to: DisplaySpacesFn.self))
    }()

    /// A full screen Space has type 4 and a desktop type 0, on current macOS.
    private static let fullScreenType = 4

    @MainActor static func read() -> SpaceTopology? {
        guard let (connection, copy) = functions,
              let rows = copy(connection)?.takeRetainedValue() as? [[String: Any]], !rows.isEmpty else { return nil }
        let ids = Dictionary(NSScreen.screens.map { (IslandPanels.key($0), IslandPanels.displayID($0)) }, uniquingKeysWith: { a, _ in a })
        let displays = rows.compactMap { row -> Display? in
            let spaces = row["Spaces"] as? [[String: Any]] ?? []
            guard !spaces.isEmpty else { return nil }
            let full = Set(spaces.compactMap { space -> UInt64? in
                guard (space["type"] as? NSNumber)?.intValue == fullScreenType else { return nil }
                return (space["id64"] as? NSNumber)?.uint64Value
            })
            let current = ((row["Current Space"] as? [String: Any])?["id64"] as? NSNumber)?.uint64Value
            return Display(id: (row["Display Identifier"] as? String).flatMap { ids[$0] }, fullScreenSpaces: full, current: current)
        }
        return displays.isEmpty ? nil : SpaceTopology(displays: displays)
    }
}
