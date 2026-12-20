// checks which row of a list a point lands on, outside the list too.
// the app has no test target. run on the Mac from apps/navia-apple:
//   swiftc -O Navia/Views/RowPlace.swift tools/RowTests/main.swift -o /tmp/row-tests && /tmp/row-tests
import Foundation

var failures = 0
func check(_ point: CGPoint, _ want: Int?, _ what: String, size: CGSize = CGSize(width: 300, height: 200), columns: Int = 1, gap: CGFloat = 0, count: Int = 5) {
    let got = RowPlace.row(at: point, in: size, height: 40, columns: columns, gap: gap, count: count)
    if got != want { failures += 1; print("FAIL \(what): \(point) gave \(got.map(String.init) ?? "nil"), not \(want.map(String.init) ?? "nil")") }
}

check(CGPoint(x: 10, y: 0), 0, "the first row's top edge")
check(CGPoint(x: 10, y: 39.9), 0, "the first row's last point")
check(CGPoint(x: 10, y: 40), 1, "the second row")
check(CGPoint(x: 299.9, y: 199.9), 4, "the last corner")

// less than a row above the list would round to the first row, more to a negative one.
for y in [-0.1, -20, -40, -400] { check(CGPoint(x: 10, y: y), nil, "above the list") }
for y in [200, 200.1, 1000] { check(CGPoint(x: 10, y: y), nil, "below the list") }
for x in [-0.1, -160, -400] { check(CGPoint(x: x, y: 50), nil, "left of the list"); check(CGPoint(x: x, y: 50), nil, "left of two columns", columns: 2, gap: 20, count: 10) }
for x in [300, 300.1, 900] { check(CGPoint(x: x, y: 50), nil, "right of the list"); check(CGPoint(x: x, y: 50), nil, "right of two columns", columns: 2, gap: 20, count: 10) }

// 140 wide columns with 20 between them.
check(CGPoint(x: 139, y: 50), 2, "the left column", columns: 2, gap: 20, count: 9)
check(CGPoint(x: 150, y: 50), nil, "between the columns", columns: 2, gap: 20, count: 9)
check(CGPoint(x: 160, y: 50), 3, "the right column", columns: 2, gap: 20, count: 9)
check(CGPoint(x: 160, y: 170), nil, "the empty place after an odd last song", columns: 2, gap: 20, count: 9)

check(CGPoint(x: 10, y: 10), nil, "an empty list", count: 0)
check(CGPoint(x: 10, y: 100), nil, "a list that got shorter", count: 2)
check(.zero, nil, "a list with no size yet", size: .zero)
check(CGPoint(x: 5, y: 5), nil, "columns narrower than their gap", size: CGSize(width: 10, height: 200), columns: 2, gap: 20, count: 4)

print(failures == 0 ? "ok" : "\(failures) failed")
exit(failures == 0 ? 0 : 1)
