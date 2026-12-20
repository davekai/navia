import AppKit
import Observation
import SwiftUI

final class PageMemory {
    static let discarding = PageMemory(keeps: false)

    let serial: Int
    private let keeps: Bool
    private var values: [String: Any] = [:]
    private var readers: [String: () -> Any?] = [:]
    private static var count = 0

    init(keeps: Bool = true) {
        Self.count &+= 1
        serial = Self.count
        self.keeps = keeps
    }

    func value<Value>(_ key: String) -> Value? { values[key] as? Value }

    func set(_ key: String, _ value: Any?) {
        guard keeps else { return }
        values[key] = value
    }

    func keep(_ key: String, read: @escaping () -> Any?) {
        guard keeps else { return }
        readers[key] = read
    }

    func freeze() {
        for (key, read) in readers {
            if let value = read() { values[key] = value }
        }
        readers = [:]
    }
}

extension EnvironmentValues {
    @Entry var pageMemory: PageMemory? = nil
}

struct PageMemoryScope<Content: View>: View {
    @State private var memory: PageMemory
    @ViewBuilder let content: Content

    init(memory: PageMemory, @ViewBuilder content: () -> Content) {
        _memory = State(initialValue: memory)
        self.content = content()
    }

    var body: some View { content.environment(\.pageMemory, memory) }
}

extension Once {
    func get<Kept>(_ key: String, in memory: PageMemory?, read: @escaping (Value) -> Kept, restore: (Value, Kept) -> Void,
                    _ make: () -> Value) -> Value {
        let store = memory ?? .discarding
        return get {
            let made = make()
            if let kept: Kept = store.value(key) { restore(made, kept) }
            store.keep(key) { [weak self] in self?.current.map(read) }
            return made
        }
    }
}

@propertyWrapper struct PageState<Value>: DynamicProperty {
    @Environment(\.pageMemory) private var memory
    @State private var box: PageStateBox<Value>
    private let key: String
    private var kept: PageMemory { memory ?? .discarding }

    init(wrappedValue: Value, _ key: String) {
        _box = State(initialValue: PageStateBox(wrappedValue))
        self.key = key
    }

    var wrappedValue: Value {
        get { box.bound(to: kept, key).value }
        nonmutating set { box.bound(to: kept, key).value = newValue }
    }

    var projectedValue: Binding<Value> {
        Binding(get: { wrappedValue }, set: { wrappedValue = $0 })
    }
}

@Observable final class PageStateBox<Value> {
    var value: Value
    @ObservationIgnored private var bound = false

    init(_ value: Value) { self.value = value }

    func bound(to memory: PageMemory, _ key: String) -> PageStateBox<Value> {
        guard !bound else { return self }
        bound = true
        // straight into the storage: this runs inside a body, before anything reads the value.
        if let kept: Value = memory.value(key) { _value = kept }
        memory.keep(key) { [weak self] in self?.value }
        return self
    }
}

struct KeepsScroll: ViewModifier {
    let key: String
    @Environment(\.pageMemory) private var memory
    @State private var position = ScrollPosition(edge: .top)
    @State private var pending: CGFloat?
    @State private var since = Date.distantPast
    @State private var seen = Seen()
    private var kept: PageMemory { memory ?? .discarding }

    private struct Place: Equatable {
        var y: CGFloat
        var reach: CGFloat
        static let resting = Place(y: 0, reach: 0)
    }

    /// the latest offset, read by the page memory when the page is left, so scrolling writes no view state.
    /// written from the geometry reader, which runs on the main thread during layout.
    private nonisolated final class Seen: @unchecked Sendable {
        var y: CGFloat = 0
        var restoring = false
    }

    func body(content: Content) -> some View {
        content
            .scrollPosition($position)
            .onScrollGeometryChange(for: Place.self) { [seen] g in
                seen.y = g.contentOffset.y
                // only a restore in progress needs each change.
                return seen.restoring ? Place(y: g.contentOffset.y, reach: g.contentSize.height + g.contentInsets.bottom - g.containerSize.height) : .resting
            } action: { _, place in
                guard let target = pending, place != .resting else { return }
                if place.reach >= target || Date().timeIntervalSince(since) > T.scrollRestoreWait { settle(at: target, place) }
            }
            .onScrollPhaseChange { _, phase in
                if phase == .interacting { endRestore() }
            }
            .onAppear {
                kept.keep(key) { [seen] in seen.y }
                guard let target: CGFloat = kept.value(key), target > 1 else { return }
                pending = target
                seen.restoring = true
                since = Date()
                position.scrollTo(y: target)
            }
    }

    private func settle(at target: CGFloat, _ place: Place) {
        endRestore()
        let settled = min(target, max(0, place.reach))
        if abs(place.y - settled) > 1 { position.scrollTo(y: settled) }
    }

    private func endRestore() {
        pending = nil
        seen.restoring = false
    }
}

extension View {
    func keepsScroll(_ key: String) -> some View { modifier(KeepsScroll(key: key)) }
}

extension Once where Value == any SongsViewModel {
    func get(_ key: String, in memory: PageMemory?, _ make: () -> Value) -> Value {
        get(key, in: memory, read: { $0.pageState }, restore: { $0.pageState = $1 }, make)
    }
}
