#if DEBUG
import AppKit
import SwiftUI

/// Reduce Motion checks without a screen capture. `motionSample=NAME:X:Y:MS` samples what moves every frame for MS
/// milliseconds: the scroll view under X:Y, the table's drop slot and rows, and the expanded player's clip.
/// `motionReport=NAME` reports how many distinct values each passed through. A glide passes through many, and
/// under reduced motion each jumps in one step.
@MainActor enum MotionCheck {
    /// Set by the expanded player's clip as SwiftUI interpolates it.
    static var clipProgress: Double?
    private static var samples: [String: [String: [(Double, String)]]] = [:]
    private static var timer: Timer?
    private static var running: (name: String, start: Double)?

    /// A value a view reports as SwiftUI animates it (the lyric lines' move), while a sampling run is on.
    static func note(_ probe: String, _ value: Double) {
        guard let running else { return }
        record(running.name, probe, CACurrentMediaTime() - running.start, String(format: "%.1f", value))
    }

    static func start(_ value: String, window: NSWindow) {
        let parts = value.split(separator: ":").map(String.init)
        guard parts.count == 4, let x = Double(parts[1]), let y = Double(parts[2]), let ms = Double(parts[3]) else { return }
        let name = parts[0]
        let point = NSPoint(x: x, y: (window.contentView?.bounds.height ?? 0) - y)
        let root = window.contentView?.superview
        var hit = root.flatMap { $0.hitTest($0.convert(point, from: nil)) }
        while let view = hit, !(view is NSScrollView) { hit = view.superview }
        let scroll = hit as? NSScrollView
        samples[name] = [:]
        if let scroll { record(name, "scrollView", 0, "\(scroll.convert(scroll.bounds, to: nil)) doc \(scroll.documentView?.frame.height ?? 0)") }
        let start = CACurrentMediaTime()
        running = (name, start)
        clipProgress = nil
        timer?.invalidate()
        let ticker = Timer(timeInterval: 1.0 / 120, repeats: true) { _ in
            MainActor.assumeIsolated {
                let t = CACurrentMediaTime() - start
                if t * 1000 > ms { MotionCheck.timer?.invalidate(); MotionCheck.timer = nil; MotionCheck.running = nil; return }
                if let scroll { record(name, "scroll", t, String(format: "%.1f", scroll.contentView.bounds.minY)) }
                if let root, let slot = find(DropSlotView.self, in: root), !slot.isHidden {
                    let layer = slot.layer?.presentation() ?? slot.layer
                    if let layer { record(name, "slot", t, String(format: "%.1f %.1f %.2f", layer.frame.minY, layer.frame.height, layer.opacity)) }
                }
                if let root, let table = find(NSTableView.self, in: root) {
                    let range = table.rows(in: table.visibleRect)
                    let ys = (range.location..<min(range.location + 8, range.location + range.length)).compactMap { row in
                        table.rowView(atRow: row, makeIfNecessary: false).flatMap { ($0.layer?.presentation() ?? $0.layer).map { String(format: "%.0f", $0.frame.minY) } }
                    }
                    record(name, "tableRows", t, ys.joined(separator: " "))
                }
                // presentation layers, bottom edges up from the scroll view's bottom: a blurred lyric line has its own layer.
                if let scroll, let top = scroll.layer {
                    let shownTop = top.presentation() ?? top
                    var ys: [String] = []
                    func walk(_ layer: CALayer) {
                        if !(layer.delegate is NSView) && layer.sublayers == nil {
                            let shown = layer.presentation() ?? layer
                            let f = shown.convert(shown.bounds, to: shownTop)
                            if f.maxY > 0 && f.minY < shownTop.bounds.height { ys.append(String(format: "%.1f", shownTop.bounds.height - f.maxY)) }
                        }
                        for sub in layer.sublayers ?? [] { walk(sub) }
                    }
                    walk(top)
                    record(name, "drawn", t, ys.joined(separator: " "))
                }
                if let clipProgress { record(name, "expandClip", t, String(format: "%.3f", clipProgress)) }
                for view in LyricFillView.alive.allObjects where view.window != nil {
                    let model = view.convert(view.bounds, to: nil).minY
                    var drawn: CGFloat = 0, layer: CALayer? = view.layer
                    while let l = layer, l.superlayer != nil { drawn += (l.presentation() ?? l).frame.minY; layer = l.superlayer }
                    record(name, "fill", t, String(format: "%.1f %.1f %@", model, drawn, view.built?.text.prefix(12).description ?? "-"))
                }
            }
        }
        timer = ticker
        RunLoop.main.add(ticker, forMode: .common)
    }

    /// `expandAnimated=1|0` opens or closes the expanded player the way its buttons do.
    static func expand(_ shell: ShellModel, _ on: Bool) {
        withAnimation(ExpandClip.animation) { shell.expanded = on }
    }

    /// every sample of one probe, `[ms, value]`.
    static func series(_ name: String, _ probe: String) -> [[Any]] {
        (samples[name]?[probe] ?? []).map { [Int($0.0 * 1000), $0.1] }
    }

    static func report(_ name: String) -> [String: Any] {
        var out: [String: Any] = ["motionReport": name, "reduced": Motion.isReduced]
        for (probe, values) in samples[name] ?? [:] {
            var distinct: [String] = []
            for (_, v) in values where distinct.last != v { distinct.append(v) }
            let changes = zip(values, values.dropFirst()).filter { $0.1 != $1.1 }.map { $1.0 }
            out[probe] = ["steps": distinct.count, "first": distinct.first ?? "", "last": distinct.last ?? "",
                          "changingMs": Int(((changes.last ?? 0) - (changes.first ?? 0)) * 1000), "samples": values.count]
        }
        return out
    }

    private static func record(_ name: String, _ probe: String, _ t: Double, _ value: String) {
        samples[name, default: [:]][probe, default: []].append((t, value))
    }

    private static func find<V: NSView>(_ type: V.Type, in view: NSView) -> V? {
        if let match = view as? V { return match }
        for sub in view.subviews { if let match = find(type, in: sub) { return match } }
        return nil
    }
}

@MainActor enum FrameCheck {
    private final class Ticker: NSObject {
        @objc func tick(_ link: CADisplayLink) { MainActor.assumeIsolated { FrameCheck.tick(link) } }
    }
    private static var ticks: [(at: CFTimeInterval, period: CFTimeInterval)] = []
    private static var busy: [(CFTimeInterval, CFTimeInterval)] = []
    private static var named: [(String, CFTimeInterval, CFTimeInterval)] = []
    private static var counts: [String: Int] = [:]
    private static var events: [(String, CFTimeInterval)] = []
    private static var values: [(String, CFTimeInterval, Double)] = []

    static func value(_ name: String, _ v: Double) {
        if recording, values.count < 40000 { values.append((name, CACurrentMediaTime(), v)) }
    }
    static func atCommit(_ name: String, before: Double, _ read: @escaping () -> Double) {
        guard recording else { return }
        value(name + "Before", before)
        committing.append((name, read))
    }
    private static var committing: [(String, () -> Double)] = []
    private static var recording = false
    private static var wake: CFTimeInterval?
    private static var observers: [CFRunLoopObserver] = []

    private static func cpu() -> Double {
        var info = thread_basic_info()
        var count = mach_msg_type_number_t(MemoryLayout<thread_basic_info>.size / MemoryLayout<integer_t>.size)
        let port = mach_thread_self()
        defer { mach_port_deallocate(mach_task_self_, port) }
        let ok = withUnsafeMutablePointer(to: &info) { $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { thread_info(port, thread_flavor_t(THREAD_BASIC_INFO), $0, &count) } }
        guard ok == KERN_SUCCESS else { return 0 }
        return Double(info.user_time.seconds + info.system_time.seconds) + Double(info.user_time.microseconds + info.system_time.microseconds) / 1e6
    }
    private static var cpuAtTap = 0.0, cpuAfter = 0.0, cpuBefore = 0.0

    static func tick(_ link: CADisplayLink) {
        guard recording else { return }
        ticks.append((link.timestamp, link.targetTimestamp - link.timestamp))
    }

    static func count(_ name: String) {
        guard recording else { return }
        counts[name, default: 0] += 1
        if events.count < 4000 { events.append((name, CACurrentMediaTime())) }
    }

    static func span(_ name: String, since start: CFTimeInterval) {
        if recording { named.append((name, start, CACurrentMediaTime())) }
    }

    private static func observe() {
        guard observers.isEmpty else { return }
        let woke = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.afterWaiting.rawValue, true, CFIndex.min) { _, _ in
            MainActor.assumeIsolated { FrameCheck.wake = CACurrentMediaTime() }
        }
        let sleeps = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue, true, CFIndex.max) { _, _ in
            MainActor.assumeIsolated {
                for (name, read) in FrameCheck.committing { FrameCheck.value(name + "Committed", read()) }
                FrameCheck.committing = []
                if FrameCheck.recording, let w = FrameCheck.wake { FrameCheck.busy.append((w, CACurrentMediaTime())) }
                FrameCheck.wake = nil
            }
        }
        for o in [woke, sleeps].compactMap({ $0 }) { CFRunLoopAddObserver(CFRunLoopGetMain(), o, .commonModes); observers.append(o) }
    }

    static func tap(_ value: String, shell: ShellModel, player: CorePlayerModel, window: NSWindow?) async -> [String: Any] {
        let parts = value.split(separator: ":").map(String.init)
        let ms = parts.count > 1 ? Double(parts[1]) ?? 2000 : 2000
        let lines = WordTimingCheck.lines(player.lyrics).withGaps(paced: shell.lyricPaceOn)
        guard !lines.isEmpty, let window else { return ["lyricTap": value, "error": "no lyrics or window"] }
        let shown = lines.shownIndex(atMs: Int(player.position * 1000), paced: shell.lyricPaceOn)
        let spec = parts.first ?? "0"
        var target = spec.hasPrefix("+") || spec.hasPrefix("-") ? shown + (Int(spec) ?? 0) : Int(spec) ?? 0
        target = max(0, min(lines.count - 1, target))
        while target < lines.count - 1, lines[target].start == nil { target += 1 }
        guard let start = lines[target].start else { return ["lyricTap": value, "error": "no start"] }
        observe()
        let link = window.contentView?.displayLink(target: Ticker(), selector: #selector(Ticker.tick(_:)))
        link?.add(to: .main, forMode: .common)
        ticks = []; busy = []; named = []; counts = [:]; events = []; values = []
        recording = true
        cpuBefore = cpu()
        try? await Task.sleep(for: .milliseconds(300))
        let tapAt = CACurrentMediaTime()
        cpuAtTap = cpu()
        player.seek(to: Double(start) / 1000)
        span("seek", since: tapAt)
        try? await Task.sleep(for: .milliseconds(Int(ms)))
        cpuAfter = cpu()
        recording = false
        link?.invalidate()
        return summary(value: value, from: shown, to: target, tapAt: tapAt)
    }

    static func layers(_ value: String) -> [String: Any] {
        guard let fill = LyricFillView.alive.allObjects.first(where: { $0.window != nil }) else { return ["lyricLayers": "no fill view"] }
        var view: NSView? = fill
        while let v = view, !(v is NSScrollView) { view = v.superview }
        guard let scroll = view, let root = scroll.layer else { return ["lyricLayers": "no scroll view"] }
        let limit = Int(value) ?? 400
        var out: [String] = []
        func walk(_ layer: CALayer, _ depth: Int) {
            guard out.count < limit else { return }
            let f = layer.convert(layer.bounds, to: root)
            var line = String(repeating: " ", count: depth) + "\(type(of: layer)) \(Int(f.minX)),\(Int(f.minY)) \(Int(f.width))x\(Int(f.height)) op \(layer.opacity)"
            if let filters = layer.filters, !filters.isEmpty {
                line += " filters " + filters.map { f in
                    let o = f as AnyObject
                    let name = (o.value(forKey: "name") as? String) ?? "?"
                    let type = (o.value(forKey: "type") as? String) ?? String(describing: Swift.type(of: o))
                    let radius = (o.value(forKey: "inputRadius") as? NSNumber)?.doubleValue ?? -1
                    let extra = ["inputNormalizeEdges", "inputHardEdges", "inputQuality", "inputIntermediateBitDepth", "inputDither"].compactMap { k in (o.value(forKey: k)).map { "\(k)=\($0)" } }
                    return "\(type)/\(name) r=\(radius) \(extra.joined(separator: " "))"
                }.joined(separator: ", ")
            }
            if let c = layer.contents {
                let ref = c as CFTypeRef
                let kind = CFGetTypeID(ref) == CGImage.typeID ? "cg \((ref as! CGImage).width)x\((ref as! CGImage).height)" : String(describing: type(of: c))
                line += " contents \(kind) scale \(layer.contentsScale) gravity \(layer.contentsGravity.rawValue)"
            }
            if layer.mask != nil { line += " mask" }
            if layer.masksToBounds { line += " clips" }
            if layer.compositingFilter != nil { line += " comp \(String(describing: layer.compositingFilter!))" }
            if let d = layer.delegate { line += " <\(type(of: d))>" }
            out.append(line)
            for sub in layer.sublayers ?? [] { walk(sub, depth + 1) }
        }
        walk(root, 0)
        return ["lyricLayers": out]
    }

    private static func summary(value: String, from: Int, to: Int, tapAt: CFTimeInterval) -> [String: Any] {
        func ms(_ t: CFTimeInterval) -> Double { (t * 10000).rounded() / 10 }
        let period = ticks.map(\.period).sorted().dropFirst(ticks.count / 2).first ?? 1.0 / 60
        var deltas: [Double] = [], missed = 0, hitches: [[Double]] = []
        for (a, b) in zip(ticks, ticks.dropFirst()) {
            let d = b.at - a.at
            deltas.append(ms(d))
            let lost = Int((d / period).rounded()) - 1
            if lost > 0 { missed += lost; hitches.append([ms(a.at - tapAt), ms(d)]) }
        }
        var perFrame: [(Double, Double)] = []
        for (a, b) in zip(ticks, ticks.dropFirst()) {
            let used = busy.reduce(0.0) { $0 + max(0, min($1.1, b.at) - max($1.0, a.at)) }
            perFrame.append((a.at - tapAt, used))
        }
        let after = perFrame.filter { $0.0 >= 0 }.map { ms($0.1) }.sorted()
        let before = perFrame.filter { $0.0 < 0 }.map { ms($0.1) }.sorted()
        func pct(_ a: [Double], _ p: Double) -> Double { a.isEmpty ? 0 : a[min(a.count - 1, Int(Double(a.count) * p))] }
        let total = busy.filter { $0.0 >= tapAt }.reduce(0.0) { $0 + $1.1 - $1.0 }
        let window = ticks.last.map { $0.at - tapAt } ?? 1
        let afterFrames = Double(max(1, perFrame.filter { $0.0 >= 0 }.count))
        return ["mainCpuMs": Int((cpuAfter - cpuAtTap) * 1000), "mainCpuPerFrameMs": ((cpuAfter - cpuAtTap) * 1000 / afterFrames * 100).rounded() / 100,
                "restCpuPerFrameMs": ((cpuAtTap - cpuBefore) * 1000 / Double(max(1, perFrame.count - Int(afterFrames))) * 100).rounded() / 100,
                "lyricTap": value, "from": from, "to": to, "periodMs": ms(period), "frames": ticks.count, "missedFrames": missed,
                "hitches": hitches, "mainBusyShare": (total / max(0.001, window) * 1000).rounded() / 1000,
                "busyPerFrameMs": ["p50": pct(after, 0.5), "p90": pct(after, 0.9), "max": after.last ?? 0, "restP50": pct(before, 0.5)],
                "longBusy": busy.filter { $0.1 - $0.0 > 0.008 }.map { [ms($0.0 - tapAt), ms($0.1 - $0.0)] },
                "named": named.map { "\($0.0) at \(ms($0.1 - tapAt)) took \(ms($0.2 - $0.1))" },
                "counts": counts, "events": Dictionary(grouping: events, by: \.0).mapValues { $0.map { Int(ms($0.1 - tapAt)) } },
                "values": Dictionary(grouping: values, by: \.0).mapValues { $0.map { [ms($0.1 - tapAt), ($0.2 * 10000).rounded() / 10000] } }, "series": perFrame.map { [ms($0.0), ms($0.1)] },
                "ticks": ticks.map { [ms($0.at - tapAt), ms($0.at + $0.period - tapAt)] }]
    }
}

/// `-naviaFakeWordTiming YES`: spreads each synced line's words evenly, on a server without word timing. never in release.
enum WordTimingCheck {
    private static let on = UserDefaults.standard.bool(forKey: "naviaFakeWordTiming")

    static func lines(_ lines: [LyricLine]) -> [LyricLine] {
        guard on else { return lines }
        return lines.enumerated().map { i, line in
            guard let start = line.start, line.words.isEmpty else { return line }
            let end = i + 1 < lines.count ? (lines[i + 1].start ?? start + 3000) : start + 3000
            var words: [LyricWord] = []
            var offset = 0
            let parts = line.text.split(separator: " ", omittingEmptySubsequences: false)
            let step = Double(end - start) / Double(max(1, parts.count))
            for (k, part) in parts.enumerated() {
                let bytes = part.utf8.count
                let from = UInt32(start) + UInt32(Double(k) * step), to = UInt32(start) + UInt32(Double(k + 1) * step)
                words.append(LyricWord(start: UInt32(offset), end: UInt32(offset + bytes), startMs: from, endMs: to))
                offset += bytes + 1
            }
            var timed = line
            timed.words = words
            timed.endMs = end
            return timed
        }
    }
}

#endif
