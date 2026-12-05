import AppKit
import Observation
import SwiftUI

@MainActor final class Playhead {
    private(set) var seconds: Double = 0
    private var watchers: [Int: (Double) -> Void] = [:]
    private var nextID = 0

    func report(_ value: Double) {
        guard value != seconds else { return }
        seconds = value
        for call in Array(watchers.values) { call(value) }
    }

    func watch(_ call: @escaping (Double) -> Void) -> PlayheadWatch {
        nextID += 1
        let id = nextID
        watchers[id] = call
        return PlayheadWatch { [weak self] in self?.watchers[id] = nil }
    }
}

@MainActor final class PlayheadWatch {
    private let end: () -> Void
    init(end: @escaping () -> Void) { self.end = end }
    isolated deinit { end() }
}

struct PlayheadReader<Key: Equatable, Content: View>: View {
    let playhead: Playhead
    let key: (Double) -> Key
    @ViewBuilder let content: (Double) -> Content
    @State private var gate = PlayheadGate<Key>()

    var body: some View {
        let _ = gate.changes
        let _ = gate.arm(playhead, key: key)
        content(playhead.seconds)
    }
}

@MainActor @Observable final class PlayheadGate<Key: Equatable> {
    private(set) var changes = 0
    @ObservationIgnored private var key: ((Double) -> Key)?
    @ObservationIgnored private var last: Key?
    @ObservationIgnored private var watch: PlayheadWatch?
    @ObservationIgnored private weak var watched: Playhead?

    func arm(_ playhead: Playhead, key: @escaping (Double) -> Key) {
        self.key = key
        last = key(playhead.seconds)
        guard watched !== playhead else { return }
        watched = playhead
        watch = playhead.watch { [weak self] seconds in self?.moved(seconds) }
    }

    private func moved(_ seconds: Double) {
        guard let key else { return }
        let next = key(seconds)
        guard next != last else { return }
        last = next
        changes &+= 1
    }
}

struct PlayheadLine: NSViewRepresentable {
    let playhead: Playhead
    let total: Double
    let ink: Color

    func makeNSView(context: Context) -> PlayheadLineView { PlayheadLineView() }

    func updateNSView(_ view: PlayheadLineView, context: Context) {
        view.show(playhead: playhead, total: total, ink: NSColor(ink).cgColor)
    }
}

final class PlayheadLineView: NSView {
    private let fill = CALayer()
    private var total: Double = 0
    private var seconds: Double = 0
    private var watch: PlayheadWatch?
    private weak var watched: Playhead?

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        fill.cornerCurve = .continuous
        layer?.addSublayer(fill)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func show(playhead: Playhead, total: Double, ink: CGColor) {
        self.total = total
        seconds = playhead.seconds
        if watched !== playhead {
            watched = playhead
            watch = playhead.watch { [weak self] seconds in
                self?.seconds = seconds
                self?.place()
            }
        }
        place(ink: ink)
    }

    override func layout() {
        super.layout()
        place()
    }

    private func place(ink: CGColor? = nil) {
        let fraction = total > 0 ? min(1, max(0, seconds / total)) : 0
        let width = bounds.width * fraction
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if let ink { fill.backgroundColor = ink }
        fill.frame = CGRect(x: 0, y: 0, width: width, height: bounds.height)
        fill.cornerRadius = min(width, bounds.height) / 2
        CATransaction.commit()
    }
}
