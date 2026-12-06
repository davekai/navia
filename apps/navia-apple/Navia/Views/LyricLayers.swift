import QuartzCore
import SwiftUI

/// the sweep, word lifts and held-word glow are layer animations on the song's time, so the window server runs them
/// and the app draws nothing while the line is sung. text and glow images come from `LyricSweepRenderer`.
struct LyricFill: NSViewRepresentable {
    let text: String
    let size: CGFloat
    /// the text's visual lines as laid out on screen.
    let lines: [LyricFillLine]
    /// the text's top left in this view.
    let origin: CGPoint
    /// the width the text was offered.
    let width: CGFloat
    var alignment = TextAlignment.leading
    var rtl = false
    let timing: LyricTiming
    let lift: CGFloat
    /// counted from the end of the text.
    let lastWord: Int
    /// spaces after the last word.
    let trailing: Int

    func makeNSView(context: Context) -> LyricFillView { LyricFillView() }

    func updateNSView(_ view: LyricFillView, context: Context) {
        view.environment = context.environment
        view.show(content(scale: context.environment.displayScale))
        view.follow(timing)
    }

    func content(scale: CGFloat) -> LyricFillView.Content {
        LyricFillView.Content(text: text, size: size, lines: lines, origin: origin, width: width, alignment: alignment, rtl: rtl, lift: lift, lastWord: lastWord,
                              trailing: trailing, scale: scale, start: timing.start, span: timing.span, line: timing.line, hold: timing.hold, wave: timing.wave,
                              whole: timing.whole, glow: timing.glow)
    }
}

/// animated by Core Animation on the song's time; `GapMarker` draws the same bars until the row has settled.
struct LyricGapBars: NSViewRepresentable {
    let timing: LyricTiming
    /// the marker scales with it.
    let size: CGFloat
    var rtl = false

    func makeNSView(context: Context) -> LyricGapView { LyricGapView() }

    func updateNSView(_ view: LyricGapView, context: Context) {
        view.show(LyricGapView.Content(size: size, start: timing.start, span: timing.span, rtl: rtl))
        view.follow(timing)
    }
}

/// `clock`'s time is the song position in seconds, so animations inside begin at song time, stop on pause and jump
/// with a seek.
class LyricLayerView: NSView {
    let clock = CALayer()
    private var timing: LyricTiming?

    init() {
        super.init(frame: .zero)
        wantsLayer = true
        layer?.addSublayer(clock)
    }

    required init?(coder: NSCoder) { nil }
    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    #if DEBUG
    /// lets check runs see where the layers are drawn, each time AppKit moves them.
    override func setFrameOrigin(_ newOrigin: NSPoint) {
        super.setFrameOrigin(newOrigin)
        if window != nil { MotionCheck.note(probe, convert(NSPoint.zero, to: nil).y) }
    }
    var probe: String { "layerY" }
    #endif

    func follow(_ timing: LyricTiming) {
        if self.timing?.clock !== timing.clock { self.timing?.clock?.unfollow(self) }
        self.timing = timing
        timing.clock?.follow(self)
        sync()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { timing?.clock?.unfollow(self) } else { timing?.clock?.follow(self); rebuild(); sync() }
    }

    // built as soon as it's in a window and sized, not on AppKit's layout pass: in a split view's column that pass never
    // reaches these views, and the hidden text would leave an empty line.
    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        rebuild()
    }

    override func layout() {
        super.layout()
        rebuild()
    }

    func rebuild() {}

    /// running while the song plays, held while it doesn't.
    func sync() {
        guard let timing, let parent = clock.superlayer else { return }
        let runs = timing.playing && timing.clock != nil
        let song = runs ? timing.clock?.estimate() ?? 0 : timing.nowMs() / 1000
        if runs, clock.speed == 1, abs(clock.convertTime(CACurrentMediaTime(), from: nil) - song) < T.lyricLayerDrift { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        clock.speed = runs ? 1 : 0
        clock.beginTime = parent.convertTime(CACurrentMediaTime(), from: nil)
        clock.timeOffset = song
        CATransaction.commit()
    }

    /// spread evenly from `from` to `to` (song ms), holding its first value before and its last after.
    static func animation(_ keyPath: String, _ values: [CGFloat], from: Double, to: Double) -> CAKeyframeAnimation {
        let animation = CAKeyframeAnimation(keyPath: keyPath)
        animation.values = values.count > 1 ? values : values + values
        animation.calculationMode = .linear
        // A begin time of zero means "now" to Core Animation.
        animation.beginTime = max(0.001, from / 1000)
        animation.duration = max(0.001, (to - from) / 1000)
        animation.fillMode = .both
        animation.isRemovedOnCompletion = false
        return animation
    }

    /// `lyricLayerRate` a second between `from` and `to` ms, both ends included.
    static func times(from: Double, to: Double) -> [Double] {
        let steps = max(1, Int(((to - from) / 1000 * T.lyricLayerRate).rounded(.up)))
        return (0...steps).map { from + (to - from) * Double($0) / Double(steps) }
    }
}

final class LyricFillView: LyricLayerView {
    struct Content: Equatable {
        var text: String
        var size: CGFloat
        var lines: [LyricFillLine]
        var origin: CGPoint
        var width: CGFloat
        var alignment: TextAlignment
        var rtl: Bool
        var lift: CGFloat
        var lastWord: Int
        var trailing: Int
        var scale: CGFloat
        var start: Int
        var span: Int
        var line: LyricLine?
        var hold: Range<Int>?
        var wave: Range<Int>?
        var whole: Bool
        var glow: RGBA?
    }

    var environment = EnvironmentValues()
    private var content: Content?
    private(set) var built: Content?

    func show(_ content: Content) {
        #if DEBUG
        Self.alive.add(self)
        #endif
        guard content != self.content else { return }
        // SwiftUI reuses one view from line to line: clear another line's layers now, or the old line shows for a frame.
        if content.start != self.content?.start || content.text != self.content?.text { clear() }
        self.content = content
        rebuild()
    }

    private func clear() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        clock.sublayers = nil
        CATransaction.commit()
        built = nil
    }

    override func rebuild() {
        guard window != nil, let content, content != built else { return }
        built = content
        #if DEBUG
        let started = CACurrentMediaTime()
        defer { FrameCheck.span("fillBuild", since: started) }
        #endif
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        build(content)
        CATransaction.commit()
        sync()
    }

    #if DEBUG
    /// check runs: what each fill view built, and the views alive now.
    static var builds: [String] = []
    static let alive = NSHashTable<LyricFillView>.weakObjects()
    static func census() -> [String] {
        alive.allObjects.map { v in
            "\(ObjectIdentifier(v).hashValue % 100000) inWindow \(v.window != nil) hidden \(v.isHiddenOrHasHiddenAncestor) frame \(v.window.map { _ in v.convert(v.bounds, to: nil) } ?? .zero) layers \(v.clock.sublayers?.count ?? 0) built '\(v.built?.text ?? "-")' super \(v.superview.map { String(describing: type(of: $0)) } ?? "nil")"
        }
    }
    #endif

    private func build(_ c: Content) {
        #if DEBUG
        Self.builds.append("\(ObjectIdentifier(self).hashValue % 100000) start \(c.start) span \(c.span) lines \(c.lines.count) text '\(c.text)'")
        #endif
        let aligned = backingAlignedRect(CGRect(origin: c.origin, size: CGSize(width: 1, height: 1)), options: .alignAllEdgesNearest).origin
        LyricFillPainter.build(c, into: clock, aligned: aligned, environment: environment)
    }
}

@MainActor enum LyricFillPainter {
    typealias Content = LyricFillView.Content

    static func image(_ c: Content, environment: EnvironmentValues, glow: Bool, pad: CGFloat, shift: CGPoint, drawn: ((Int) -> Bool)? = nil) -> CGImage? {
        let renderer = ImageRenderer(content: LyricSweepRenderer.text(c.text, size: c.size)
            .textRenderer(LyricSweepRenderer(progress: 1, active: glow, timed: c.line != nil, hold: glow ? 1 : 0, lastWord: c.lastWord,
                                             part: glow ? .glow : .all, drawn: drawn, text: c.text, rtl: c.rtl, glow: c.glow))
            .multilineTextAlignment(c.alignment)
            .frame(width: c.width, alignment: .leading)
            .padding(.leading, pad + shift.x).padding(.top, pad + shift.y).padding(.trailing, pad).padding(.bottom, pad)
            .environment(\.self, environment)
            // a new identity each time: a render that draws nothing otherwise hands back the previous render's picture.
            .id(UUID()))
        renderer.scale = c.scale
        #if DEBUG
        FrameCheck.count("fillImage")
        #endif
        return renderer.cgImage
    }

    static func build(_ c: Content, into root: CALayer, aligned: CGPoint, environment: EnvironmentValues) {
        root.sublayers = nil
        guard !c.lines.isEmpty, c.width > 0 else { return }
        let scale = c.scale
        let pad = (c.size * 0.75).rounded(.up)
        // the image starts on a whole pixel and the text sits as far off the grid as on screen, so glyphs land on the same
        // pixels as the text they replace.
        let shift = CGPoint(x: c.origin.x - aligned.x, y: c.origin.y - aligned.y)
        // A rolling last word's letters come from two images of their own, even and odd letters, so a letter reaching over
        // its neighbor (a kerned pair) is never cut, the line's image leaves them out.
        let count = c.text.count
        let letters = c.lift > 0 && c.wave != nil ? LyricWave.letters(in: c.text) : 0
        let rolling = count - c.trailing - letters..<count - c.trailing
        func parity(_ p: Int) -> (Int) -> Bool { { rolling.contains($0) && ($0 - rolling.lowerBound) % 2 == p } }
        guard let plain = image(c, environment: environment, glow: false, pad: pad, shift: shift, drawn: letters > 0 ? { !rolling.contains($0) } : nil) else { return }
        let letterImages = letters > 0 ? [0, 1].compactMap { image(c, environment: environment, glow: false, pad: pad, shift: shift, drawn: parity($0)) } : []
        let glowImages = letters > 0 && c.hold != nil ? [0, 1].compactMap { image(c, environment: environment, glow: true, pad: pad, shift: shift, drawn: parity($0)) } : []
        let size = CGSize(width: CGFloat(plain.width) / scale, height: CGFloat(plain.height) / scale)
        root.frame = CGRect(origin: CGPoint(x: aligned.x - pad, y: aligned.y - pad), size: size)
        let offset = CGPoint(x: pad + shift.x, y: pad + shift.y)
        func snap(_ value: CGFloat) -> CGFloat { (value * scale).rounded() / scale }

        let timing = LyricTiming(start: c.start, span: c.span, line: c.line, hold: c.hold, wave: c.wave, whole: c.whole)
        let words = c.lift > 0 ? timing.words(in: c.text) : []
        func liftSpan(_ word: LyricWordSpan) -> (from: Double, to: Double) {
            let from = word.startMs.map { $0 - T.lyricWordLiftLead * 1000 } ?? Double(c.start)
            return (from, word.startMs == nil ? Double(c.start + c.span) : from + T.lyricWordLiftTime * 1000)
        }
        let lifts: [CAKeyframeAnimation?] = words.map { word in
            let (from, to) = liftSpan(word)
            let values = LyricLayerView.times(from: from, to: to).map { -c.lift * CGFloat(timing.rise(of: word, count: count, at: $0) ?? 0) }
            return values.contains { $0 != 0 } ? LyricLayerView.animation("transform.translation.y", values, from: from, to: to) : nil
        }
        // each letter rises with its word and rolls on top.
        func roll(_ k: Int, of word: LyricWordSpan?) -> CAKeyframeAnimation {
            let wave = c.wave ?? 0..<0
            let lift = word.map(liftSpan) ?? (from: Double(wave.lowerBound), to: Double(wave.lowerBound))
            let from = min(lift.from, Double(wave.lowerBound)), to = max(lift.to, Double(wave.upperBound))
            let values = LyricLayerView.times(from: from, to: to).map { ms in
                -c.lift * CGFloat(word.flatMap { timing.rise(of: $0, count: count, at: ms) } ?? 0)
                    - c.size * CGFloat(LyricWave.rise(letter: k, at: (ms - Double(wave.lowerBound)) / 1000, held: Double(wave.count) / 1000))
            }
            return LyricLayerView.animation("transform.translation.y", values, from: from, to: to)
        }
        var letterFrames: [(letter: Int, frame: CGRect, roll: CAKeyframeAnimation)] = []

        let base = CALayer()
        base.frame = CGRect(origin: .zero, size: size)
        base.opacity = Float(T.lyricUnsung.a)
        root.addSublayer(base)

        let total = c.lines.reduce(0) { $0 + $1.count }
        let fillEnd = max(Double(c.start + c.span), c.line?.words.last.map { Double($0.endMs ?? $0.startMs) } ?? 0)
        let fillTimes = LyricLayerView.times(from: Double(c.start), to: fillEnd)
        let progress = fillTimes.map { timing.progress(at: $0) }
        let positions = c.line == nil ? [] : progress.map { LyricFillLine.position($0, in: c.text) }
        var lastWordLift: CAKeyframeAnimation?
        var lit: [CALayer] = []

        for (row, line) in c.lines.enumerated() {
            let top = row == 0 ? 0 : snap((c.lines[row - 1].bounds.maxY + line.bounds.minY) / 2 + offset.y)
            let bottom = row == c.lines.count - 1 ? size.height : snap((line.bounds.maxY + c.lines[row + 1].bounds.minY) / 2 + offset.y)

            // one piece per word, split in the middle of the spaces, so each word can rise by itself.
            var pieces: [(word: Int, box: CGRect)] = []
            for (index, word) in words.enumerated() {
                let glyphs = line.glyphs.indices.filter { word.chars.contains(line.chars[$0]) && !rolling.contains(line.chars[$0]) }
                guard !glyphs.isEmpty else { continue }
                pieces.append((index, glyphs.map { line.glyphs[$0] }.reduce(CGRect.null) { $0.union($1) }))
            }
            pieces.sort { $0.box.minX < $1.box.minX }
            var cuts: [CGFloat] = [0]
            for (a, b) in zip(pieces, pieces.dropFirst()) { cuts.append(snap((a.box.maxX + b.box.minX) / 2 + offset.x)) }
            cuts.append(size.width)

            let sung = CALayer()
            sung.frame = CGRect(origin: .zero, size: size)
            for index in 0..<cuts.count - 1 {
                let frame = CGRect(x: cuts[index], y: top, width: cuts[index + 1] - cuts[index], height: bottom - top)
                guard frame.width > 0, frame.height > 0,
                      let piece = plain.cropping(to: CGRect(x: frame.minX * scale, y: frame.minY * scale, width: frame.width * scale, height: frame.height * scale).integral) else { continue }
                let lift = pieces.indices.contains(index) ? lifts[pieces[index].word] : nil
                for parent in [base, sung] {
                    let layer = CALayer()
                    layer.frame = frame
                    layer.contents = piece
                    if let lift { layer.add(lift, forKey: "lift") }
                    parent.addSublayer(layer)
                }
                if let lift, pieces[index].word == words.count - 1 { lastWordLift = lift }
            }

            // each rolling letter on this row, from its own image, between the middles of the letters beside it.
            let mine = line.glyphs.indices.filter { rolling.contains(line.chars[$0]) }.sorted { line.glyphs[$0].minX < line.glyphs[$1].minX }
            for (j, glyph) in mine.enumerated() where letterImages.count == 2 {
                let box = line.glyphs[glyph], k = line.chars[glyph] - rolling.lowerBound
                let left = max(0, snap((j == 0 ? box.minX - pad : line.glyphs[mine[j - 1]].midX) + offset.x))
                let right = min(size.width, snap((j == mine.count - 1 ? box.maxX + pad : line.glyphs[mine[j + 1]].midX) + offset.x))
                let frame = CGRect(x: left, y: top, width: right - left, height: bottom - top)
                guard frame.width > 0, frame.height > 0,
                      let piece = letterImages[k % 2].cropping(to: CGRect(x: frame.minX * scale, y: frame.minY * scale, width: frame.width * scale, height: frame.height * scale).integral) else { continue }
                let rolled = roll(k, of: words.first { $0.chars.contains(line.chars[glyph]) })
                letterFrames.append((k, frame, rolled))
                for parent in [base, sung] {
                    let layer = CALayer()
                    layer.frame = frame
                    layer.contents = piece
                    layer.add(rolled, forKey: "lift")
                    parent.addSublayer(layer)
                }
            }

            let timed = c.line != nil
            let before = c.lines[..<row].reduce(0) { $0 + $1.count }
            let fronts: [(rtl: Bool, soft: CGFloat, region: ClosedRange<CGFloat>, edges: [CGFloat])] = timed
                ? line.runs.indices.map { run in
                    (line.runs[run].rtl, line.timedSoft, line.runs.count == 1 ? -CGFloat.infinity...CGFloat.infinity : line.region(run),
                     positions.map { line.timedEdge(run, at: $0) + offset.x })
                }
                : [{
                    let soft = line.edge(reached: 0).soft
                    let hidden = line.rtl ? line.band.maxX + soft + 1 : line.band.minX - soft - 1
                    return (line.rtl, soft, -CGFloat.infinity...CGFloat.infinity, progress.map { progress in
                        let reached = max(0, min(Double(line.count), progress * Double(max(1, total)) - Double(before)))
                        return (reached > 0 ? line.edge(reached: reached).edge : hidden) + offset.x
                    })
                }()]
            let mask = CALayer()
            mask.frame = CGRect(origin: .zero, size: size)
            let far = size.width + line.bounds.width * 4
            for front in fronts {
                let room = CALayer()
                let low = max(0, front.region.lowerBound + offset.x), high = min(size.width, front.region.upperBound + offset.x)
                room.frame = CGRect(x: low, y: 0, width: max(0, high - low), height: size.height)
                room.masksToBounds = front.region != -CGFloat.infinity...CGFloat.infinity
                let mover = CALayer()
                let full = CALayer()
                full.backgroundColor = NSColor.black.cgColor
                full.frame = CGRect(x: front.rtl ? 0 : -far, y: top, width: far, height: bottom - top)
                let fade = CAGradientLayer()
                fade.colors = front.rtl ? [NSColor.clear.cgColor, NSColor.black.cgColor] : [NSColor.black.cgColor, NSColor.clear.cgColor]
                fade.startPoint = CGPoint(x: 0, y: 0.5)
                fade.endPoint = CGPoint(x: 1, y: 0.5)
                fade.frame = CGRect(x: front.rtl ? -front.soft : 0, y: top, width: front.soft, height: bottom - top)
                mover.addSublayer(full)
                mover.addSublayer(fade)
                mover.position = CGPoint(x: (front.edges.first ?? 0) - low, y: 0)
                mover.add(LyricLayerView.animation("position.x", front.edges.map { $0 - low }, from: Double(c.start), to: fillEnd), forKey: "fill")
                room.addSublayer(mover)
                mask.addSublayer(room)
            }
            sung.mask = mask
            lit.append(sung)
        }

        // under the sung text and over the unsung, rising with its word.
        if let hold = c.hold, c.lastWord > 0 {
            let from = Double(hold.lowerBound), to = Double(hold.upperBound)
            let strength = LyricLayerView.animation("opacity", LyricLayerView.times(from: from, to: to).map { CGFloat(timing.holdStrength(at: $0)) }, from: from, to: to)
            // rolling, each letter's halo comes from its own image and rides its letter.
            let halos: [(image: CGImage?, frame: CGRect, lift: CAKeyframeAnimation?)] = glowImages.count == 2 && !letterFrames.isEmpty
                ? letterFrames.map { (glowImages[$0.letter % 2], CGRect(x: $0.frame.minX, y: 0, width: $0.frame.width, height: size.height), $0.roll) }
                : [(image(c, environment: environment, glow: true, pad: pad, shift: shift), CGRect(origin: .zero, size: size), lastWordLift)]
            for halo in halos {
                guard let piece = halo.image?.cropping(to: CGRect(x: halo.frame.minX * scale, y: 0, width: halo.frame.width * scale, height: size.height * scale).integral) else { continue }
                let glow = CALayer()
                glow.frame = halo.frame
                glow.contents = piece
                glow.opacity = 0
                glow.add(strength, forKey: "hold")
                if let lift = halo.lift { glow.add(lift, forKey: "lift") }
                root.addSublayer(glow)
            }
        }
        for layer in lit { root.addSublayer(layer) }
    }
}

final class LyricGapView: LyricLayerView {
    struct Content: Equatable {
        var size: CGFloat
        var start: Int
        var span: Int
        var rtl: Bool
    }

    private var content: Content?
    private var built: (content: Content, size: CGSize)?

    func show(_ content: Content) {
        guard content != self.content else { return }
        // another gap's bars go at once (see `LyricFillView.show`).
        if content.start != self.content?.start {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            clock.sublayers = nil
            CATransaction.commit()
            built = nil
        }
        self.content = content
        rebuild()
    }

    override func rebuild() {
        guard window != nil, !bounds.isEmpty, let content, built.map({ $0.content != content || $0.size != bounds.size }) ?? true else { return }
        built = (content, bounds.size)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        build(content)
        CATransaction.commit()
        sync()
    }

    private func build(_ c: Content) {
        clock.sublayers = nil
        clock.frame = bounds
        let count = T.lyricGapBars, bar = c.size * T.lyricGapWidth, quiet = c.size * T.lyricGapBarMin, full = c.size * T.lyricGapHeight
        let gap = c.size * T.lyricGapBarGap
        let from = Double(c.start), to = Double(c.start + c.span)
        let states = Self.times(from: from, to: to).map {
            LyricGapState(progress: max(0, min(1, ($0 - from) / max(1, to - from))), start: from / 1000, seconds: (to - from) / 1000)
        }
        func animate(_ layer: CALayer, _ keyPath: String, _ value: (LyricGapState) -> Double) {
            layer.add(Self.animation(keyPath, states.map { CGFloat(value($0)) }, from: from, to: to), forKey: keyPath)
        }

        // outermost first, as `GapMarker` stacks them.
        let whole = CALayer(), swell = CALayer(), rest = CALayer()
        for layer in [whole, swell, rest] { layer.frame = bounds }
        animate(whole, "transform.scale", \.scale)
        animate(whole, "opacity", \.opacity)
        swell.shadowColor = NSColor(T.tOnArt.color).cgColor
        swell.shadowOffset = .zero
        animate(swell, "shadowOpacity") { T.lyricGapSwellGlow * $0.swell }
        animate(swell, "shadowRadius") { bar * T.lyricGapGlow * (1 + $0.swell) }
        let glow = T.lyricGlow[T.lyricGlow.count - 1].color
        rest.shadowColor = NSColor(glow.color).cgColor
        rest.shadowOffset = .zero
        rest.shadowOpacity = 1
        rest.shadowRadius = bar * T.lyricGapGlow
        clock.addSublayer(whole)
        whole.addSublayer(swell)
        swell.addSublayer(rest)

        let left = (bounds.width - (CGFloat(count) * bar + CGFloat(count - 1) * gap)) / 2
        let scale = window?.backingScaleFactor ?? 1
        // bar sides sit on whole pixels, as SwiftUI lays the same bars out.
        func snap(_ value: CGFloat) -> CGFloat { (value * scale).rounded() / scale }
        for index in 0..<count {
            let place = c.rtl ? count - 1 - index : index
            let from = snap(left + CGFloat(place) * (bar + gap)), to = snap(left + CGFloat(place) * (bar + gap) + bar)
            for lit in [false, true] {
                let layer = CALayer()
                layer.backgroundColor = NSColor((lit ? T.tOnArt : T.lyricGapUnlit).color).cgColor
                layer.cornerRadius = (to - from) / 2
                layer.bounds = CGRect(x: 0, y: 0, width: to - from, height: quiet)
                layer.position = CGPoint(x: (from + to) / 2, y: bounds.midY)
                animate(layer, "bounds.size.height") { quiet + $0.level(index) * (full - quiet) }
                if lit { animate(layer, "opacity") { $0.light(index) } }
                rest.addSublayer(layer)
            }
        }
    }
}

@MainActor final class LyricRows {
    private struct Held { weak var view: LyricRowView? }
    private var views: [Int: Held] = [:]

    func register(_ view: LyricRowView, at index: Int) { views[index] = Held(view: view) }

    func drawn() -> [Int: LyricRowView] {
        views.compactMapValues { $0.view.flatMap { $0.shown && $0.window != nil ? $0 : nil } }
    }

    func view(at index: Int) -> LyricRowView? { views[index]?.view }
}

struct LyricRowFill: Equatable {
    var backing: Bool
    var content: LyricFillView.Content
    var timing: LyricTiming
}

struct LyricRowFillKey: PreferenceKey {
    static var defaultValue: [LyricRowFill] { [] }
    static func reduce(value: inout [LyricRowFill], nextValue: () -> [LyricRowFill]) { value += nextValue() }
}

struct LyricRowFall: Equatable {
    var lift: CGFloat
    var dip: CGFloat

    func offset(at t: Double) -> CGFloat {
        let bounce = Double(T.lyricLiftBounce)
        let risen = t < T.lyricWordFall ? 1 - (1 + bounce) * UnitCurve.easeOut.value(at: max(0, t) / T.lyricWordFall)
                                         : -bounce + bounce * UnitCurve.easeInOut.value(at: min(1, (t - T.lyricWordFall) / T.lyricLiftSettle))
        return risen >= 0 ? -lift * CGFloat(risen) : dip * CGFloat(-risen / bounce)
    }
}

struct LyricRowLayer: NSViewRepresentable {
    static let space = "lyricRow"
    let index: Int
    let rows: LyricRows
    let key: LyricRowKey
    let rest: AnyView
    let extra: AnyView?
    let shown: Bool
    let current: Bool
    let fills: [LyricRowFill]
    let fall: LyricRowFall?
    let opacity: Double
    let blur: CGFloat
    let hovering: Bool

    func makeNSView(context: Context) -> LyricRowView { LyricRowView() }

    func updateNSView(_ view: LyricRowView, context: Context) {
        view.environment = context.environment
        rows.register(view, at: index)
        #if DEBUG
        view.index = index
        #endif
        view.update(key: key, rest: rest, extra: extra, shown: shown, current: current, fills: fills, fall: fall, opacity: opacity, blur: blur,
                    hovering: hovering, scale: context.environment.displayScale)
    }
}

struct LyricRowKey: Equatable {
    var line: LyricParts
    var second: String?
    var showsBacking: Bool
    var fontSize: CGFloat
    var rtl: Bool
}

final class LyricRowView: LyricLayerView {
    static let available = NSClassFromString("CAFilter") != nil
    private let glider = CALayer()
    private let face = CALayer()
    private let mainFill = CALayer()
    private let backingFill = CALayer()
    var environment = EnvironmentValues()
    private(set) var shown = false
    private var current = false
    private var key: LyricRowKey?
    private var rest: AnyView?
    private var extra: AnyView?
    private var fills: [LyricRowFill] = []
    private var scale: CGFloat = 2

    private struct Drawn: Equatable {
        var key: LyricRowKey
        var current: Bool
        var size: CGSize
        var scale: CGFloat
        var origin: CGPoint
    }
    private var drawn: Drawn?
    private var built: [Bool: (content: LyricFillView.Content, aligned: CGPoint)] = [:]
    private var target: (opacity: Double, blur: CGFloat, hovering: Bool)?
    private var eases = 0
    #if DEBUG
    var index = 0
    static let alive = NSHashTable<LyricRowView>.weakObjects()
    #endif

    override init() {
        super.init()
        glider.anchorPoint = .zero
        face.anchorPoint = .zero
        glider.isHidden = true
        clock.removeFromSuperlayer()
        layer?.addSublayer(glider)
        glider.addSublayer(face)
        face.addSublayer(clock)
        clock.addSublayer(mainFill)
        clock.addSublayer(backingFill)
        #if DEBUG
        Self.alive.add(self)
        #endif
    }

    required init?(coder: NSCoder) { nil }

    #if DEBUG
    override var probe: String { "rowY" }
    #endif

    func update(key: LyricRowKey, rest: AnyView, extra: AnyView?, shown: Bool, current: Bool, fills: [LyricRowFill], fall: LyricRowFall?,
                opacity: Double, blur: CGFloat, hovering: Bool, scale: CGFloat) {
        let showing = shown && !self.shown
        let leaving = self.current && !current
        self.key = key
        self.rest = rest
        self.extra = extra
        self.fills = current ? fills : []
        self.scale = scale
        self.shown = shown
        self.current = current
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if shown { draw() }
        glider.isHidden = !shown
        if current || !shown {
            face.removeAnimation(forKey: "fall")
        } else if leaving, let fall, !Motion.isReduced {
            face.add(Self.falling(fall, at: face.convertTime(CACurrentMediaTime(), from: nil)), forKey: "fall")
            #if DEBUG
            if RowCheck.probes.contains(index) { FrameCheck.value("caFall\(index)", Double(fall.lift)) }
            #endif
        }
        CATransaction.commit()
        if let timing = (fills.first { !$0.backing } ?? fills.first)?.timing, current { follow(timing) }
        let duration = showing || !shown || target == nil ? nil : target?.hovering != hovering ? T.fast : target?.opacity != opacity || target?.blur != blur ? T.med : nil
        if target.map({ $0.opacity != opacity || $0.blur != blur }) ?? true || showing {
            ease(opacity: opacity, blur: blur, duration: Motion.isReduced ? nil : duration)
        }
        target = (opacity, blur, hovering)
    }

    override func rebuild() {
        guard shown else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        draw()
        CATransaction.commit()
    }

    private func draw() {
        guard let key, window != nil, bounds.width > 0 else { return }
        let aligned = backingAlignedRect(CGRect(x: 0, y: 0, width: 1, height: 1), options: .alignAllEdgesNearest).origin
        let now = Drawn(key: key, current: current, size: bounds.size, scale: scale, origin: aligned)
        if drawn != now {
            drawn = now
            let pad = (key.fontSize * 0.75).rounded(.up)
            var image: CGImage?
            if let content = current ? extra : rest {
                let renderer = ImageRenderer(content: content
                    .frame(width: bounds.width)
                    .padding(.leading, pad - aligned.x).padding(.top, pad - aligned.y).padding(.trailing, pad).padding(.bottom, pad)
                    .environment(\.self, environment)
                    // a new identity each time: a render that draws nothing otherwise hands back the previous render's picture.
                    .id(UUID()))
                renderer.scale = scale
                #if DEBUG
                FrameCheck.count("rowImage")
                #endif
                image = renderer.cgImage
            }
            face.contents = image
            face.contentsScale = scale
            face.frame = CGRect(x: aligned.x - pad, y: aligned.y - pad, width: image.map { CGFloat($0.width) / scale } ?? bounds.width + 2 * pad,
                                height: image.map { CGFloat($0.height) / scale } ?? bounds.height + 2 * pad)
            clock.frame = CGRect(x: pad - aligned.x, y: pad - aligned.y, width: bounds.width, height: bounds.height)
        }
        for (backing, root) in [(false, mainFill), (true, backingFill)] {
            guard let fill = fills.first(where: { $0.backing == backing }) else {
                if built[backing] != nil { root.sublayers = nil; built[backing] = nil }
                continue
            }
            let at = backingAlignedRect(CGRect(origin: fill.content.origin, size: CGSize(width: 1, height: 1)), options: .alignAllEdgesNearest).origin
            if let was = built[backing], was.content == fill.content, was.aligned == at { continue }
            built[backing] = (fill.content, at)
            #if DEBUG
            let started = CACurrentMediaTime()
            defer { FrameCheck.span("rowFillBuild", since: started) }
            #endif
            LyricFillPainter.build(fill.content, into: root, aligned: at, environment: environment)
        }
        if current { sync() }
    }

    private static func blurFilter() -> NSObject? {
        guard let type = NSClassFromString("CAFilter") as? NSObject.Type,
              let filter = type.perform(NSSelectorFromString("filterWithType:"), with: "gaussianBlur")?.takeUnretainedValue() as? NSObject else { return nil }
        filter.setValue(false, forKey: "inputNormalizeEdges")
        filter.setValue(false, forKey: "inputDither")
        return filter
    }

    private static let radius = "filters.gaussianBlur.inputRadius"

    private var easing: (dim: Bool, blur: Bool) {
        let keys = face.animationKeys() ?? []
        return (keys.contains { $0.hasPrefix("dim") }, keys.contains { $0.hasPrefix("blur") })
    }

    private func ease(opacity: Double, blur: CGFloat, duration: Double?) {
        let old = target
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let animated = duration != nil && old != nil
        if blur > 0 || animated && (old?.blur ?? 0) > 0 || easing.blur, face.filters?.isEmpty != false, let filter = Self.blurFilter() {
            face.filters = [filter]
        }
        face.opacity = Float(opacity)
        let blurs = face.filters?.isEmpty == false
        if blurs { face.setValue(blur, forKeyPath: Self.radius) }
        if let duration, let old {
            eases += 1
            func add(_ keyPath: String, _ from: Double, _ key: String) {
                let change = CABasicAnimation(keyPath: keyPath)
                change.fromValue = from
                change.toValue = 0
                change.isAdditive = true
                change.duration = duration
                change.timingFunction = CAMediaTimingFunction(name: .easeOut)
                face.add(change, forKey: "\(key)\(eases)")
            }
            #if DEBUG
            if RowCheck.probes.contains(index) { FrameCheck.value("caEase\(index)", duration) }
            #endif
            if old.opacity != opacity { add("opacity", old.opacity - opacity, "dim") }
            if blurs, old.blur != blur { add(Self.radius, Double(old.blur - blur), "blur") }
            if blur == 0 {
                CATransaction.setCompletionBlock { [weak self] in
                    MainActor.assumeIsolated { if let self, self.target?.blur == 0, !self.easing.blur { self.face.filters = nil } }
                }
            }
        } else {
            for key in face.animationKeys() ?? [] where key.hasPrefix("dim") || key.hasPrefix("blur") { face.removeAnimation(forKey: key) }
            if blur == 0 { face.filters = nil }
        }
        CATransaction.commit()
    }

    private static func falling(_ fall: LyricRowFall, at now: CFTimeInterval) -> CAKeyframeAnimation {
        let duration = T.lyricWordFall + T.lyricLiftSettle
        let steps = Int((duration * T.lyricLayerRate).rounded(.up))
        let animation = CAKeyframeAnimation(keyPath: "transform.translation.y")
        animation.values = (0...steps).map { fall.offset(at: duration * Double($0) / Double(steps)) }
        animation.calculationMode = .linear
        animation.beginTime = now
        animation.duration = duration
        return animation
    }

    var offset: CGFloat {
        ((glider.presentation() ?? glider).value(forKeyPath: "transform.translation.y") as? NSNumber).map { CGFloat($0.doubleValue) } ?? 0
    }

    #if DEBUG
    var presented: (glide: CGFloat, fall: CGFloat, opacity: Double, blur: CGFloat) {
        let shown = face.presentation() ?? face
        let fall = (shown.value(forKeyPath: "transform.translation.y") as? NSNumber).map { CGFloat($0.doubleValue) } ?? 0
        let blur = face.filters?.isEmpty == false ? (shown.value(forKeyPath: Self.radius) as? NSNumber).map { CGFloat($0.doubleValue) } ?? 0 : 0
        return (offset, fall, Double(shown.opacity), blur)
    }
    #endif

    func glide(from start: CGFloat, delay: Double, plain: Bool) {
        glider.removeAnimation(forKey: "glide")
        guard start != 0 else { return }
        let spring = Spring(duration: T.lyricMove, bounce: plain ? 0 : T.lyricBounce)
        let move = CASpringAnimation(keyPath: "transform.translation.y")
        move.mass = spring.mass
        move.stiffness = spring.stiffness
        move.damping = spring.damping
        move.initialVelocity = 0
        move.fromValue = start
        move.toValue = 0
        move.duration = T.lyricMoveSettle
        move.beginTime = glider.convertTime(CACurrentMediaTime(), from: nil) + (plain ? T.lyricMoveDelayMin : max(delay, T.lyricMoveDelayMin))
        move.fillMode = .backwards
        glider.add(move, forKey: "glide")
        #if DEBUG
        if RowCheck.probes.contains(index) {
            FrameCheck.value("caGlideBegin\(index)", move.beginTime - glider.convertTime(CACurrentMediaTime(), from: nil))
            FrameCheck.value("caGlideFrom\(index)", Double(start))
            if let clip = enclosingScrollView?.contentView { FrameCheck.atCommit("scroll\(index)", before: clip.bounds.minY) { clip.bounds.minY } }
        }
        #endif
    }
}

enum RowCheck {
    #if DEBUG
    static let probes = Set((UserDefaults.standard.string(forKey: "naviaRowProbe") ?? "").split(separator: ",").compactMap { Int($0) })
    static let dual = !probes.isEmpty

    static func note(_ row: Int, _ name: String, _ sw: Double, _ view: LyricRowView?, _ ca: (LyricRowView) -> Double) {
        guard probes.contains(row) else { return }
        FrameCheck.value("sw.\(name)\(row)", sw)
        if let view, view.shown { FrameCheck.value("ca.\(name)\(row)", ca(view)) }
    }
    #else
    static let dual = false
    #endif

    struct Dim: ViewModifier {
        let opacity: Double
        let blur: CGFloat
        let row: Int
        let view: LyricRowView?

        @ViewBuilder func body(content: Content) -> some View {
            #if DEBUG
            if dual { content.modifier(DimProbe(value: AnimatablePair(opacity, blur), row: row, view: view)) } else { content.blur(radius: blur).opacity(opacity) }
            #else
            content.blur(radius: blur).opacity(opacity)
            #endif
        }
    }

    struct Fall: ViewModifier {
        let y: CGFloat
        let row: Int
        let view: LyricRowView?

        @ViewBuilder func body(content: Content) -> some View {
            #if DEBUG
            if dual { content.modifier(FallProbe(y: y, row: row, view: view)) } else { content.offset(y: y) }
            #else
            content.offset(y: y)
            #endif
        }
    }

    #if DEBUG
    private struct DimProbe: ViewModifier, Animatable {
        var value: AnimatablePair<Double, CGFloat>
        let row: Int
        let view: LyricRowView?
        var animatableData: AnimatablePair<Double, CGFloat> { get { value } set { value = newValue } }

        func body(content: Content) -> some View {
            let _ = RowCheck.note(row, "O", value.first, view) { $0.presented.opacity }
            let _ = RowCheck.note(row, "B", Double(value.second), view) { Double($0.presented.blur) }
            content.blur(radius: value.second).opacity(value.first)
        }
    }

    private struct FallProbe: ViewModifier, Animatable {
        var y: CGFloat
        let row: Int
        let view: LyricRowView?
        var animatableData: CGFloat { get { y } set { y = newValue } }

        func body(content: Content) -> some View {
            let _ = RowCheck.note(row, "F", Double(y), view) { Double($0.presented.fall) }
            content.offset(y: y)
        }
    }
    #endif
}
