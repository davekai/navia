// SPDX-License-Identifier: GPL-3.0-or-later

import AppKit

/// A Space of the island's own, over the desktops. A stationary window stays put when the desktop is revealed but
/// slides away with a desktop swipe, a window joined here before it first shows belongs to no desktop, as the menu
/// bar. The calls are looked up at runtime, without them the island slides with the desktop.
final class IslandOverlaySpace {
    private typealias Connection = UInt32
    private typealias CreateFn = @convention(c) (Connection, Int32, CFDictionary?) -> UInt64
    private typealias SpacesFn = @convention(c) (Connection, CFArray) -> Int32
    private typealias WindowsFn = @convention(c) (Connection, CFArray, CFArray) -> Void
    private typealias DestroyFn = @convention(c) (Connection, UInt64) -> Void

    private struct Bridge {
        let connection: Connection
        let create: CreateFn
        let show: SpacesFn
        let hide: SpacesFn
        let add: WindowsFn
        let remove: WindowsFn
        let destroy: DestroyFn
    }

    private static let bridge: Bridge? = {
        guard let handle = dlopen(nil, RTLD_NOW), let main = dlsym(handle, "CGSMainConnectionID"),
              let create = dlsym(handle, "CGSSpaceCreate"), let show = dlsym(handle, "CGSShowSpaces"),
              let hide = dlsym(handle, "CGSHideSpaces"), let add = dlsym(handle, "CGSAddWindowsToSpaces"),
              let remove = dlsym(handle, "CGSRemoveWindowsFromSpaces"), let destroy = dlsym(handle, "CGSSpaceDestroy") else { return nil }
        let connection = unsafeBitCast(main, to: (@convention(c) () -> Connection).self)()
        guard connection != 0 else { return nil }
        return Bridge(connection: connection, create: unsafeBitCast(create, to: CreateFn.self), show: unsafeBitCast(show, to: SpacesFn.self),
                      hide: unsafeBitCast(hide, to: SpacesFn.self), add: unsafeBitCast(add, to: WindowsFn.self),
                      remove: unsafeBitCast(remove, to: WindowsFn.self), destroy: unsafeBitCast(destroy, to: DestroyFn.self))
    }()

    private let bridge: Bridge
    private let space: UInt64
    private var windows = Set<Int>()
    private var closed = false

    init?() {
        guard let bridge = Self.bridge else { return nil }
        // Any flag but 1 has the desktop icons drawn in this Space.
        let space = bridge.create(bridge.connection, 1, nil)
        guard space != 0 else { return nil }
        self.bridge = bridge
        self.space = space
        _ = bridge.show(bridge.connection, [NSNumber(value: space)] as CFArray)
    }

    /// Before the window is first ordered in, or it stays on its desktop too.
    func add(_ window: NSWindow) {
        guard !closed, window.windowNumber > 0, windows.insert(window.windowNumber).inserted else { return }
        bridge.add(bridge.connection, [NSNumber(value: window.windowNumber)] as CFArray, [NSNumber(value: space)] as CFArray)
    }

    /// Windows leave first, a window whose only Space is destroyed never shows again.
    func close() {
        guard !closed else { return }
        closed = true
        if !windows.isEmpty {
            bridge.remove(bridge.connection, windows.map { NSNumber(value: $0) } as CFArray, [NSNumber(value: space)] as CFArray)
            windows.removeAll()
        }
        _ = bridge.hide(bridge.connection, [NSNumber(value: space)] as CFArray)
        bridge.destroy(bridge.connection, space)
    }
}

/// Nothing announces Mission Control. An invisible window resized just before reading back tells: outside it the new
/// size reads back at once, inside it the window server animates and still reports the old one.
@MainActor final class IslandFrameProbe {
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

    /// On macOS 27 Mission Control and App Exposé cover the display with a window manager window at layer 19, Show
    /// Desktop uses 18 and keeps the island. Earlier systems had the Dock's overview window at 18. Only a reason to
    /// probe, never a decision by itself, and the size check leaves Stage Manager's strip out.
    static func overviewIsVisible(on screen: CGRect) -> Bool {
        guard let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] else { return false }
        return windows.contains { window in
            let owner = window[kCGWindowOwnerName as String] as? String
            let layer = window[kCGWindowLayer as String] as? Int
            if owner == "Dock" { return layer == 18 }
            guard owner == "WindowManager", layer == 19, let bounds = window[kCGWindowBounds as String] as? [String: CGFloat] else { return false }
            return (bounds["Width"] ?? 0) >= screen.width - 1 && (bounds["Height"] ?? 0) >= screen.height - 1
        }
    }

    private func attach(level: NSWindow.Level, screen: CGRect) {
        if window.level != level { window.level = level }
        let side = grown ? T.islandProbeLarge : T.islandProbeSmall
        let frame = CGRect(x: screen.minX, y: screen.minY, width: side, height: side)
        if frame != window.frame { window.setFrame(frame, display: false) }
        if !window.isVisible { window.orderFrontRegardless() }
    }

    /// Whether a frame set on an on-screen window now would be animated. Unknown reads as immediate.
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
        guard let layer = window.contentView?.layer, let committed = layer.presentation()?.bounds.size,
              abs(committed.width - layer.bounds.width) <= 0.5, abs(committed.height - layer.bounds.height) <= 0.5,
              window.windowNumber > 0,
              let info = (CGWindowListCopyWindowInfo([.optionIncludingWindow], CGWindowID(window.windowNumber)) as? [[String: Any]])?.first,
              let bounds = info[kCGWindowBounds as String] as? [String: CGFloat],
              let width = bounds["Width"], let height = bounds["Height"] else { return false }
        return abs(width - window.frame.width) > 0.5 || abs(height - window.frame.height) > 0.5
    }
}
