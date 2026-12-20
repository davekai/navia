import NaviaCoreFFI

/// a page's search text, folded by the core's rule, so "beyonce" finds "Beyoncé" on every page.
nonisolated struct SearchNeedle: Sendable {
    let folded: String

    init(_ query: String) { folded = normalizeText(text: query) }

    var isEmpty: Bool { folded.isEmpty }

    func matches(_ hay: String) -> Bool { folded.isEmpty || normalizeText(text: hay).contains(folded) }

    func matches(any hays: [String]) -> Bool { folded.isEmpty || hays.contains { normalizeText(text: $0).contains(folded) } }

    /// for text already folded with `normalizeTexts`, so long lists fold once.
    func matches(folded hay: String) -> Bool { folded.isEmpty || hay.contains(folded) }
}

/// sorted A to Z by the core's name order: folded, numbers by value, ties keeping their order.
nonisolated func foldedOrder<T>(_ items: [T], by text: (T) -> String) -> [T] {
    naturalOrder(texts: items.map(text)).map { items[Int($0)] }
}

/// how many items the shared shelves and result lists show, from the core.
nonisolated let shelfCount = shelfCounts()
