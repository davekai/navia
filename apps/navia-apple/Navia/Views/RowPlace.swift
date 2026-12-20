import CoreGraphics

/// which row of a list lies at a point, for `rowClicks`.
nonisolated enum RowPlace {
    /// nil outside the list, in the gap between columns and past the last row. rows fill each line from the left.
    static func row(at point: CGPoint, in size: CGSize, height: CGFloat, columns: Int = 1, gap: CGFloat = 0, count: Int) -> Int? {
        let width = (size.width - gap * CGFloat(columns - 1)) / CGFloat(columns)
        guard height > 0, width > 0, CGRect(origin: .zero, size: size).contains(point) else { return nil }
        let column = Int(point.x / (width + gap))
        guard column < columns, point.x - CGFloat(column) * (width + gap) < width else { return nil }
        let row = Int(point.y / height) * columns + column
        return row < count ? row : nil
    }
}
