import AppKit
import SwiftUI

struct WindowCoveredKey: PreferenceKey {
    static let defaultValue = false
    static func reduce(value: inout Bool, nextValue: () -> Bool) { value = value || nextValue() }
}

struct DialogScrim: View {
    let dismiss: () -> Void

    var body: some View {
        T.scrim.color
            .contentShape(Rectangle())
            .onTapGesture(perform: dismiss)
            .preference(key: WindowCoveredKey.self, value: true)
    }
}

extension EnvironmentValues {
    @Entry var underCover = false
}

private struct UnderCover: ViewModifier {
    @Environment(\.underCover) private var covered

    func body(content: Content) -> some View {
        content
            .allowsHitTesting(!covered)
            .overlay { if covered { Color.clear.contentShape(Rectangle()) } }
    }
}

extension View {
    func underCover() -> some View { modifier(UnderCover()) }
}

@MainActor enum PointerGate {
    static var covered = false {
        // a link or resize cursor from under the cover would stay until the pointer next crossed something.
        didSet { if covered && !oldValue { NSCursor.arrow.set() } }
    }
    private static var monitor: Any?

    static func install() {
        guard monitor == nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .leftMouseUp, .rightMouseDown, .rightMouseUp, .otherMouseDown,
                                                               .otherMouseUp, .leftMouseDragged, .scrollWheel, .mouseEntered, .cursorUpdate]) { event in
            MainActor.assumeIsolated { blocks(event) } ? nil : event
        }
    }

    private static func blocks(_ event: NSEvent) -> Bool {
        guard covered, let window = event.window, !(window is NSPanel), let content = window.contentView, let frame = content.superview else { return false }
        let view: NSView?
        switch event.type {
        case .mouseEntered, .cursorUpdate: view = event.trackingArea?.owner as? NSView
        default: view = frame.hitTest(frame.convert(event.locationInWindow, from: nil))
        }
        guard let view, view.window === window, !content.isDescendant(of: view) else { return false }
        if view.isDescendant(of: content) { return event.type == .cursorUpdate && inSplit(view) }
        let buttons = [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton].compactMap(window.standardWindowButton)
        return !buttons.contains { view.isDescendant(of: $0) || view === $0.superview }
    }

    private static func inSplit(_ view: NSView) -> Bool {
        var next: NSView? = view
        while let v = next {
            if v is NSSplitView { return true }
            next = v.superview
        }
        return false
    }
}
