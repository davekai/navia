import AppKit
import ApplicationServices

/// one display's menu bar around the camera, in Cocoa screen coordinates. plain values, so it can be read off the main
/// thread.
nonisolated struct IslandMenuBar: Equatable, Sendable {
    let screen: CGRect
    let camera: CGRect
    let height: CGFloat

    /// space kept between a menu or status item and the island.
    static let gap: CGFloat = 8
    /// rounding in the frames the system reports.
    static let slack: CGFloat = 2
    /// a pointer on the screen's top row is tested this far down, rects leave out their top edge.
    static let topRow: CGFloat = 0.5
    static let statusHost = "com.apple.MenuBarAgent"

    var rect: CGRect { CGRect(x: screen.minX, y: screen.maxY - height, width: screen.width, height: height) }

    /// the free width on the tighter side of the camera, nil when something reaches into the camera's column.
    func room(beside items: [CGRect]) -> CGFloat? {
        var left = screen.minX + Self.gap, right = screen.maxX - Self.gap
        for item in items where item.intersects(rect) {
            if item.maxX > camera.minX && item.minX < camera.maxX { return nil }
            if item.maxX <= camera.minX { left = max(left, item.maxX + Self.gap) } else { right = min(right, item.minX - Self.gap) }
        }
        return max(0, min(camera.minX - left, right - camera.maxX))
    }

    /// the part of a status item on this bar, nil when it's on another display or behind the camera.
    func visible(_ item: CGRect) -> CGRect? {
        guard rect.contains(CGPoint(x: item.midX, y: item.midY)) else { return nil }
        let part = item.intersection(rect)
        return part.isEmpty || camera.contains(part) ? nil : part
    }

    func covers(_ area: CGRect, with items: [CGRect]) -> Bool {
        items.contains { item in
            let overlap = item.intersection(area)
            return !overlap.isEmpty && !camera.contains(overlap)
        }
    }

    /// item sized: menu bar managers keep hidden items in one window as wide as the bar, which takes no click.
    func fits(_ item: CGRect) -> Bool {
        item.width > 0 && item.width < screen.width - Self.slack && item.height > 0 && item.height <= height + Self.slack
    }

    /// the system's own window lying along this whole bar.
    func spans(_ window: CGRect) -> Bool {
        abs(window.minX - rect.minX) <= Self.slack && abs(window.maxX - rect.maxX) <= Self.slack
            && abs(window.maxY - rect.maxY) <= Self.slack && window.height <= height + Self.slack
    }

    // MARK: Reading

    /// status item windows from the window list, which needs no permission. before macOS 27 each item has its own.
    static func statusWindows(top: CGFloat, skipping own: Int) -> [CGRect] {
        let level = Int(CGWindowLevelForKey(.statusWindow))
        let list = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[String: Any]] ?? []
        return list.compactMap { window in
            guard window[kCGWindowNumber as String] as? Int != own, window[kCGWindowLayer as String] as? Int == level,
                  window[kCGWindowAlpha as String] as? Double ?? 1 > 0,
                  let bounds = window[kCGWindowBounds as String] as? [String: CGFloat],
                  let x = bounds["X"], let y = bounds["Y"], let w = bounds["Width"], let h = bounds["Height"] else { return nil }
            return CGRect(x: x, y: top - y - h, width: w, height: h)
        }
    }

    /// room beside the camera from the menus of the app owning the menu bar and the status items. unknown, which folds
    /// the wings, when anything can't be read in time.
    func measuredRoom(owner: pid_t, top: CGFloat, skipping own: Int, wait: Double, readWait: Double) -> CGFloat? {
        let ax = IslandAXReader(top: top, wait: wait, readWait: readWait)
        guard AXIsProcessTrusted(), let bar = ax.element(AXUIElementCreateApplication(owner), kAXMenuBarAttribute),
              let menus = ax.children(bar).flatMap(ax.frames), menus.contains(where: { $0.intersects(rect) }) else { return nil }
        var status = Self.statusWindows(top: top, skipping: own)
        if #available(macOS 27, *) {
            guard let slots = ax.slots(on: self, strict: true), !slots.isEmpty else { return nil }
            status = slots
        }
        guard ax.inTime else { return nil }
        return room(beside: menus + status.filter(fits).compactMap(visible))
    }

    /// macOS 27 draws every status item in one bar window, whose slots only Accessibility lists. slots that can't be
    /// read are left out.
    static func slots(on bars: [String: IslandMenuBar], top: CGFloat, wait: Double, readWait: Double) -> [String: [CGRect]] {
        let ax = IslandAXReader(top: top, wait: wait, readWait: readWait)
        return bars.compactMapValues { ax.slots(on: $0, strict: false) }
    }
}

/// frames only, over Accessibility, every read sharing one deadline. never reads titles or opens a menu.
private nonisolated struct IslandAXReader {
    let top: CGFloat
    let readWait: Double
    private let deadline: TimeInterval

    init(top: CGFloat, wait: Double, readWait: Double) {
        self.top = top
        self.readWait = readWait
        deadline = ProcessInfo.processInfo.systemUptime + wait
    }

    var inTime: Bool { ProcessInfo.processInfo.systemUptime < deadline }

    private func value(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
        let left = deadline - ProcessInfo.processInfo.systemUptime
        guard left > 0 else { return nil }
        AXUIElementSetMessagingTimeout(element, Float(min(readWait, left)))
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success, inTime else { return nil }
        return value
    }

    func element(_ parent: AXUIElement, _ name: String) -> AXUIElement? {
        guard let raw = value(parent, name), CFGetTypeID(raw) == AXUIElementGetTypeID() else { return nil }
        return unsafeDowncast(raw, to: AXUIElement.self)
    }

    func children(_ parent: AXUIElement, _ name: String = kAXChildrenAttribute) -> [AXUIElement]? {
        guard let raw = value(parent, name), CFGetTypeID(raw) == CFArrayGetTypeID() else { return nil }
        return raw as? [AXUIElement]
    }

    func frame(_ element: AXUIElement) -> CGRect? {
        guard let position = value(element, kAXPositionAttribute), CFGetTypeID(position) == AXValueGetTypeID(),
              let size = value(element, kAXSizeAttribute), CFGetTypeID(size) == AXValueGetTypeID() else { return nil }
        var p = CGPoint.zero, s = CGSize.zero
        guard AXValueGetValue(unsafeDowncast(position, to: AXValue.self), .cgPoint, &p),
              AXValueGetValue(unsafeDowncast(size, to: AXValue.self), .cgSize, &s), s.width > 0, s.height > 0 else { return nil }
        return CGRect(x: p.x, y: top - p.y - s.height, width: s.width, height: s.height)
    }

    /// all or nothing: the one missing could be the item beside the camera.
    func frames(_ elements: [AXUIElement]) -> [CGRect]? {
        guard !elements.isEmpty else { return nil }
        var frames: [CGRect] = []
        for element in elements {
            guard let frame = frame(element) else { return nil }
            frames.append(frame)
        }
        return frames
    }

    /// `strict`: every slot of the bar window must read, else nil.
    func slots(on bar: IslandMenuBar, strict: Bool) -> [CGRect]? {
        var found: [CGRect]?
        for host in NSRunningApplication.runningApplications(withBundleIdentifier: IslandMenuBar.statusHost) {
            for window in children(AXUIElementCreateApplication(host.processIdentifier), kAXWindowsAttribute) ?? [] {
                guard let bounds = frame(window), bar.spans(bounds), let items = children(window) else { continue }
                let frames = strict ? self.frames(items) : items.compactMap(frame)
                guard let frames else { return nil }
                found = (found ?? []) + frames.filter(bar.fits).compactMap(bar.visible)
            }
        }
        return found
    }
}
