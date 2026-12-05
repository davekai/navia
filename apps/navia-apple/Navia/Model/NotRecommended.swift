import Foundation
import NaviaCoreFFI

@Observable final class NotRecommendedModel {
    @ObservationIgnored private let core: NaviaCore
    private(set) var rows: [NotRecommendedRow] = []
    @ObservationIgnored var onChange: () -> Void = {}

    init(core: NaviaCore) {
        self.core = core
        rows = core.notRecommended()
    }

    func contains(_ kind: NotRecommendedItem, _ id: String) -> Bool { rows.contains { $0.kind == kind && $0.id == id } }

    func add(_ kind: NotRecommendedItem, _ id: String) async -> Bool {
        let core = core
        return changed(await Task.detached(priority: .userInitiated) { (core.dontRecommend(kind: kind, id: id), core.notRecommended()) }.value)
    }

    @discardableResult func remove(_ kind: NotRecommendedItem, _ id: String) async -> Bool {
        let core = core
        return changed(await Task.detached(priority: .userInitiated) { (core.allowRecommending(kind: kind, id: id), core.notRecommended()) }.value)
    }

    private func changed(_ answer: (done: Bool, rows: [NotRecommendedRow])) -> Bool {
        rows = answer.rows
        guard answer.done else { return false }
        onChange()
        return true
    }
}

extension NotRecommendedRow {
    var key: String { "\(kind == .song ? "s" : "a"):\(id)" }
}
