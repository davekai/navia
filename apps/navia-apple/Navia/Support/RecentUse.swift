nonisolated struct RecentUse<Key: Hashable> {
    let limit: Int
    private var last: [Key: Int] = [:]
    private(set) var now = 0

    init(limit: Int) { self.limit = limit }

    mutating func touch(_ key: Key) {
        now += 1
        last[key] = now
    }

    mutating func removeAll() { last.removeAll() }

    mutating func overflow() -> [Key] {
        guard last.count > limit + limit / 10 else { return [] }
        let old = last.sorted { $0.value < $1.value }.prefix(last.count - limit).map(\.key)
        old.forEach { last[$0] = nil }
        return old
    }

    mutating func unused(since moment: Int) -> [Key] {
        let old = last.filter { $0.value <= moment }.map(\.key)
        old.forEach { last[$0] = nil }
        return old
    }
}
