import AppKit
import ApplicationServices
import Observation

/// whether Navia may read other apps' menu bar geometry. asked only from Settings, never at launch.
@MainActor @Observable final class AccessibilityAccess {
    static let shared = AccessibilityAccess()

    private(set) var granted = AXIsProcessTrusted()
    /// the system shows its prompt once, after that the button opens System Settings.
    private(set) var asked = false
    @ObservationIgnored private var observers: [(NotificationCenter, NSObjectProtocol)] = []
    @ObservationIgnored private var recheck: Task<Void, Never>?

    private init() {
        let app = NotificationCenter.default, system = DistributedNotificationCenter.default()
        observers = [
            (app, app.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { AccessibilityAccess.shared.refresh() }
            }),
            // posted when the list changes, a moment before the new value reads back.
            (system, system.addObserver(forName: Notification.Name("com.apple.accessibility.api"), object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { AccessibilityAccess.shared.refreshSoon() }
            }),
        ]
    }

    func refresh() {
        let now = AXIsProcessTrusted()
        if now != granted { granted = now }
    }

    private func refreshSoon() {
        recheck?.cancel()
        recheck = Task { [weak self] in
            try? await Task.sleep(for: .seconds(T.accessibilitySettle))
            guard !Task.isCancelled else { return }
            self?.refresh()
        }
    }

    func request() {
        if asked {
            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") { NSWorkspace.shared.open(url) }
        } else {
            asked = true
            // the key's global isn't concurrency-safe, its value is this string.
            let options = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
            granted = AXIsProcessTrustedWithOptions(options)
        }
    }
}
