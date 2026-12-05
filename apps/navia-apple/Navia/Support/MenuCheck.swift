#if DEBUG
import AppKit

@MainActor enum MenuCheck {
    private static func all(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(all) }

    private static func buttons(_ window: NSWindow) -> [MenuOpeningView] {
        (window.contentView.map(all) ?? []).compactMap { $0 as? MenuOpeningView }.filter { !$0.isHiddenOrHasHiddenAncestor }
    }

    private static func frame(_ view: NSView, _ window: NSWindow) -> [Int] {
        let r = view.convert(view.bounds, to: nil), h = window.contentView?.bounds.height ?? 0
        return [Int(r.minX), Int(h - r.maxY), Int(r.width), Int(r.height)]
    }

    private static func rows(_ entries: [MenuEntry]) -> [String] {
        entries.map { $0.isDivider ? "---" : ($0.checked ? "✓ " : "") + $0.title + ($0.submenu.map { " ▸ [" + rows($0).joined(separator: ", ") + "]" } ?? "") }
    }

    static func menus(_ window: NSWindow) -> [String: Any] {
        ["menus": buttons(window).map { b -> [String: Any] in
            let menu = makeMenu(b.entries())
            let at = b.placement(for: menu.size).point
            let top = b.convert(at, to: nil), h = window.contentView?.bounds.height ?? 0
            return ["frame": frame(b, window), "menuTopLeft": [Int(top.x), Int(h - top.y)], "rows": rows(b.entries())]
        }]
    }

    private static func find(_ window: NSWindow, row: String) -> MenuOpeningView? {
        buttons(window).first { b in b.entries().contains { $0.title == row } }
    }

    static func pick(_ value: String, window: NSWindow) -> [String: Any] {
        let parts = value.split(separator: ":", maxSplits: 1).map(String.init)
        guard parts.count == 2, let b = find(window, row: parts[0]) else { return ["menuPick": value, "found": false] }
        let entries = b.entries()
        guard let entry = entries.first(where: { $0.title == parts[1] }) ?? entries.compactMap(\.submenu).joined().first(where: { $0.title == parts[1] }) else {
            return ["menuPick": value, "found": false]
        }
        entry.action()
        return ["menuPick": value, "found": true]
    }

    static func open(_ value: String, window: NSWindow) async -> [String: Any] {
        let parts = value.split(separator: ":").map(String.init)
        guard let row = parts.first, let b = find(window, row: row) else { return ["menuOpen": value, "found": false] }
        final class Seen: @unchecked Sendable { var frame: [Int] = [] }
        let seen = Seen()
        let content = window.contentView.map { window.convertToScreen($0.convert($0.bounds, to: nil)) } ?? .zero
        // the menu tracks in its own run loop mode, this timer runs in common modes, so it fires while it's open.
        let timer = Timer(timeInterval: parts.count > 1 ? Double(parts[1]) ?? 0.4 : 0.4, repeats: false) { _ in
            MainActor.assumeIsolated {
                if let menu = NSApp.windows.first(where: { $0.isVisible && String(describing: type(of: $0)).contains("Menu") }) {
                    let f = menu.frame
                    seen.frame = [Int(f.minX - content.minX), Int(content.maxY - f.maxY), Int(f.width), Int(f.height)]
                }
                MenuOpeningView.lastOpened?.cancelTracking()
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        b.open()
        return ["menuOpen": value, "found": true, "button": frame(b, window), "menuWindow": seen.frame]
    }

    static func popovers(_ window: NSWindow) -> [String: Any] {
        let content = window.contentView.map { window.convertToScreen($0.convert($0.bounds, to: nil)) } ?? .zero
        let shown = NSApp.windows.filter { $0.isVisible && String(describing: type(of: $0)).contains("Popover") }
        return ["popovers": shown.map { w in [Int(w.frame.minX - content.minX), Int(content.maxY - w.frame.maxY), Int(w.frame.width), Int(w.frame.height)] }]
    }
}
#endif
