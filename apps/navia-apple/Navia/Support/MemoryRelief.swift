import Darwin
import Dispatch
import QuartzCore
import Observation

enum MemoryRelief {
    private static var pending: Task<Void, Never>?
    private static var wanted = false
    static let settle: Duration = .seconds(2)

    static func pageChanged(bigPageClosed: Bool) {
        wanted = wanted || bigPageClosed
        pending?.cancel()
        guard wanted else { return }
        pending = Task {
            try? await Task.sleep(for: settle)
            guard !Task.isCancelled else { return }
            wanted = false
            await now()
        }
    }

    private static var pressure: DispatchSourceMemoryPressure?
    private static var pressureRelease: (() -> Void)?
    private static var lastPressure: CFTimeInterval = -.infinity

    static func onPressure(_ release: @escaping () -> Void) {
        pressureRelease = release
        pressure?.cancel()
        let source = DispatchSource.makeMemoryPressureSource(eventMask: [.warning, .critical], queue: .main)
        source.setEventHandler { MainActor.assumeIsolated { pressured() } }
        source.activate()
        pressure = source
    }

    @discardableResult static func pressured() -> Bool {
        let now = CACurrentMediaTime()
        guard now - lastPressure >= T.pressureReleaseGap, let pressureRelease else { return false }
        lastPressure = now
        pressureRelease()
        return true
    }

    @discardableResult static func now() async -> Int {
        await Task.detached(priority: .utility) { malloc_zone_pressure_relief(nil, 0) }.value
    }

    /// now, and again once SwiftUI and AVFoundation have let go of what the release dropped.
    static func afterRelease() {
        Task {
            await now()
            try? await Task.sleep(for: .seconds(T.releaseSettle))
            await now()
        }
    }
}

@Observable final class HiddenMemory {
    static let shared = HiddenMemory()
    private(set) var released = false
    private init() {}

    func set(_ released: Bool) {
        if self.released != released { self.released = released }
    }
}
