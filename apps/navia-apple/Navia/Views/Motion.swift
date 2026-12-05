import AppKit
import SwiftUI

struct PanelShown: Equatable {
    var dock: CGFloat
    var bar: CGFloat

    static let none = PanelShown(dock: 0, bar: 0)

    /// these flags with `coming`'s added, cleared for each panel `target` leaves out.
    func keeping(_ coming: PanelShown, in target: PanelShown) -> PanelShown {
        PanelShown(dock: target.dock > 0 ? max(dock, coming.dock) : 0, bar: target.bar > 0 ? max(bar, coming.bar) : 0)
    }
}

extension View {
    /// a panel waiting to slide in sits in place nearly transparent, so its first draw happens before the slide; at 0 it wouldn't be drawn at all.
    func panelWarming(_ warming: CGFloat) -> some View {
        opacity(warming > 0 ? T.panelWarmOpacity : 1).allowsHitTesting(warming == 0)
    }
}

/// lays out its content for panels that are partly in: SwiftUI interpolates `shown` under an animation (`T.panelSlide`)
/// and builds the content at each step, so the page resizes with the slide and a change mid-way turns back from where it is.
struct PanelSlide<Content: View>: View, Animatable {
    var shown: PanelShown
    @ViewBuilder let content: (PanelShown) -> Content

    var animatableData: AnimatablePair<CGFloat, CGFloat> {
        get { AnimatablePair(shown.dock, shown.bar) }
        set { shown = PanelShown(dock: newValue.first, bar: newValue.second) }
    }

    var body: some View {
        // each step is already in place; the content's own frames mustn't animate toward it again.
        content(shown).transaction(value: shown) { $0.animation = nil }
    }
}

/// slides `PanelSlide` toward `target` over `T.panelSlide`. a panel coming in from 0 is first built and drawn in place
/// but unseen (`staged` and `warming` 1, see `panelWarming`), and slides once the app keeps up with the display again,
/// since its first build and first draw take longer than a frame and would eat the start of the slide.
struct PanelStage<Content: View>: View {
    let target: PanelShown
    /// false while the window isn't shown: everything lands at once.
    let live: Bool
    @ViewBuilder let content: (_ shown: PanelShown, _ staged: PanelShown, _ warming: PanelShown) -> Content
    @State private var shown: PanelShown
    @State private var staged = PanelShown.none
    @State private var warming = PanelShown.none
    @State private var drawn = Drawn()
    @State private var ticket = 0

    init(target: PanelShown, live: Bool, @ViewBuilder content: @escaping (_ shown: PanelShown, _ staged: PanelShown, _ warming: PanelShown) -> Content) {
        self.target = target
        self.live = live
        self.content = content
        _shown = State(initialValue: target)
    }

    var body: some View {
        PanelSlide(shown: shown) { step in
            let _ = drawn.shown = step
            content(step, staged, warming)
        }
        .onChange(of: target) { _, new in move(to: new) }
    }

    private func move(to new: PanelShown) {
        ticket += 1
        let animation = live ? T.ease(T.panelSlide) : nil
        // only a panel that's fully out now; one still sliding turns back from where it is.
        let now = drawn.shown
        let coming = PanelShown(dock: now.dock == 0 && new.dock > 0 ? 1 : 0,
                                bar: now.bar == 0 && new.bar > 0 ? 1 : 0)
        var settle = Transaction(animation: nil)
        settle.disablesAnimations = true
        let slides = animation != nil && coming != .none
        withTransaction(settle) {
            staged = staged.keeping(coming, in: new)
            warming = slides ? warming.keeping(coming, in: new) : .none
        }
        guard slides else {
            withAnimation(animation) { shown = new }
            return
        }
        let mine = ticket
        SteadyFrame.wait {
            guard mine == ticket else { return }
            withTransaction(settle) { warming = .none }
            withAnimation(animation) { shown = new }
        }
    }
}

/// the step last drawn, as the slide's position isn't readable from its state.
private final class Drawn {
    var shown = PanelShown.none
}

/// runs `then` once a display frame has come on time again, so an animation started there has its first frame drawn
/// at its start; at most `T.panelBuildWait` later.
@MainActor private final class SteadyFrame: NSObject {
    private let then: () -> Void
    private let since = CACurrentMediaTime()
    private var last: CFTimeInterval?
    private var link: CADisplayLink?

    private init(_ then: @escaping () -> Void) { self.then = then }

    static func wait(_ then: @escaping () -> Void) {
        guard let screen = NSScreen.main else { DispatchQueue.main.async(execute: then); return }
        let waiter = SteadyFrame(then)
        // the link keeps its target alive until it's invalidated.
        let link = screen.displayLink(target: waiter, selector: #selector(tick(_:)))
        waiter.link = link
        link.add(to: .main, forMode: .common)
    }

    @objc private func tick(_ link: CADisplayLink) {
        let now = CACurrentMediaTime()
        // one frame after the last, give or take half: not late, and not a catch-up tick after a late one.
        let frame = link.targetTimestamp - link.timestamp
        let onTime = last.map { now - $0 > frame / 2 && now - $0 < frame * 1.5 } ?? false
        last = now
        guard onTime || now - since >= T.panelBuildWait else { return }
        link.invalidate()
        self.link = nil
        then()
    }
}

enum SwapKind {
    case song, view

    var animation: Animation? {
        guard !Motion.isReduced else { return nil }
        return self == .song ? T.ease(T.songFade) : .smooth(duration: T.viewFade)
    }
    var insertion: AnyTransition { self == .song ? .opacity : .opacity.combined(with: .scale(scale: T.viewZoom)) }
}

struct LiveSeconds: TimelineSchedule {
    let live: Bool

    func entries(from start: Date, mode: TimelineScheduleMode) -> AnyIterator<Date> {
        var next: Date? = start
        let live = live
        return AnyIterator {
            let now = next
            next = live ? now?.addingTimeInterval(1) : nil
            return now
        }
    }
}

extension TimelineSchedule where Self == LiveSeconds {
    static func seconds(live: Bool) -> LiveSeconds { LiveSeconds(live: live) }
}

/// cross-fades its content when `key` changes: the old one fades out over the new one, which fades in.
struct Swap<Key: Hashable, Content: View>: View {
    let key: Key
    let kind: SwapKind
    var alignment: Alignment = .top
    @ViewBuilder let content: () -> Content
    @Environment(\.motionLive) private var live

    var body: some View {
        ZStack(alignment: alignment) {
            content()
                .id(key)
                .transition(.asymmetric(insertion: kind.insertion, removal: .opacity))
        }
        .animation(live ? kind.animation : nil, value: key)
    }
}

struct PageEntrance: ViewModifier {
    let entry: CGFloat?
    @State private var entered: Bool
    @Environment(\.motionLive) private var live

    init(entry: CGFloat?) {
        self.entry = entry
        _entered = State(initialValue: entry == nil || Motion.isReduced)
    }

    func body(content: Content) -> some View {
        content
            .opacity(entered ? 1 : 0)
            .offset(y: entered ? 0 : T.pageRise * (entry ?? 0))
            .onAppear { if !entered { withAnimation(live ? T.ease(T.pageFade) : nil) { entered = true } } }
    }
}

/// the heart's pop as a song is liked: up to `T.likePopScale` at `T.likePopPeak` of `T.likePop` and back, the whole
/// timeline on `--ease`.
enum LikePop {
    static let ease = UnitCurve.bezier(startControlPoint: UnitPoint(x: 0.2, y: 0.7), endControlPoint: UnitPoint(x: 0.2, y: 1))

    static func scale(_ progress: Double) -> CGFloat {
        let e = ease.value(at: min(max(progress, 0), 1))
        let k = e < T.likePopPeak ? e / T.likePopPeak : (1 - e) / (1 - T.likePopPeak)
        return 1 + (T.likePopScale - 1) * k
    }
}

/// pops its content each time `trigger` changes (see `LikePop`).
struct LikePopEffect: ViewModifier {
    let trigger: Int

    func body(content: Content) -> some View {
        content.keyframeAnimator(initialValue: 1.0, trigger: trigger) { view, progress in
            view.scaleEffect(LikePop.scale(progress))
        } keyframes: { _ in
            MoveKeyframe(0.0)
            LinearKeyframe(1.0, duration: T.likePop)
        }
    }
}

extension NSView {
    func likePop() {
        guard !Motion.isReduced else { return }
        wantsLayer = true
        guard let layer else { return }
        let steps = 12
        let c = CGPoint(x: bounds.midX, y: bounds.midY)
        let animation = CAKeyframeAnimation(keyPath: "transform")
        animation.values = (0...steps).map { i in
            let s = LikePop.scale(Double(i) / Double(steps))
            return NSValue(caTransform3D: CATransform3DConcat(CATransform3DConcat(CATransform3DMakeTranslation(-c.x, -c.y, 0), CATransform3DMakeScale(s, s, 1)), CATransform3DMakeTranslation(c.x, c.y, 0)))
        }
        animation.duration = T.likePop
        layer.add(animation, forKey: "likePop")
    }
}

/// songs just queued or added to a playlist: their rows light with `--row-flash-fill` and fade back over `T.rowFlash`.
@Observable final class RowFlash {
    static let shared = RowFlash()
    static let didFlash = Notification.Name("naviaRowFlash")
    private(set) var songs: Set<String> = []
    /// counts flashes, so a second one on the same songs lights them again.
    private(set) var count = 0
    @ObservationIgnored private(set) var since = Date.distantPast

    func flash(_ ids: some Sequence<String>) {
        songs = Set(ids)
        since = Date()
        count += 1
        NotificationCenter.default.post(name: Self.didFlash, object: nil)
    }
}

/// A row's flash, behind its content; under reduced motion it holds, then drops.
struct RowFlashFill: View {
    let id: String
    let radius: CGFloat
    @Environment(\.theme) private var theme
    @Environment(\.motionLive) private var live
    @State private var lit = 0.0
    @State private var drop: Task<Void, Never>?

    var body: some View {
        let flash = RowFlash.shared
        RoundedRectangle(cornerRadius: radius, style: .continuous)
            .fill((theme?.rowFlashFill ?? Theme.rowFlashFill(Theme.defaultAccent)).color)
            .opacity(lit)
            .allowsHitTesting(false)
            .onChange(of: flash.count) { light(flash) }
            // A row the change itself added (in the queue) lights as it appears.
            .onAppear { if Date().timeIntervalSince(flash.since) < T.rowFlash { light(flash) } }
    }

    private func light(_ flash: RowFlash) {
        guard flash.songs.contains(id), live else { return }
        drop?.cancel()
        lit = 1
        if Motion.isReduced {
            drop = Task { try? await Task.sleep(for: .seconds(T.rowFlash)); if !Task.isCancelled { lit = 0 } }
        } else {
            withAnimation(.easeOut(duration: T.rowFlash)) { lit = 0 }
        }
    }
}

extension CALayer {
    /// `RowFlashFill` for an AppKit row: lights `rect` and fades it back, or holds then drops under reduced motion.
    func rowFlash(_ fill: RGBA, rect: CGRect, radius: CGFloat) {
        let layer = sublayers?.first { $0.name == "rowFlash" } ?? {
            let new = CALayer()
            new.name = "rowFlash"
            new.opacity = 0
            insertSublayer(new, at: 0)
            return new
        }()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer.frame = rect
        layer.cornerRadius = radius
        layer.backgroundColor = fill.ns.cgColor
        CATransaction.commit()
        let animation = CAKeyframeAnimation(keyPath: "opacity")
        animation.values = [1, 0]
        animation.duration = T.rowFlash
        if Motion.isReduced {
            animation.calculationMode = .discrete
        } else {
            animation.timingFunction = CAMediaTimingFunction(name: .easeOut)
        }
        layer.add(animation, forKey: "rowFlash")
    }
}

/// A page section that arrives after the page's entrance (`T.pageFade`) fades in over `T.landFade`, each one
/// `T.landStagger` after the one before; those past `T.landStaggerMax` share its delay.
struct LandSection: ViewModifier {
    let index: Int
    @State private var shown: Bool
    @Environment(\.motionLive) private var live

    init(index: Int, pageSince: Date) {
        self.index = index
        _shown = State(initialValue: Motion.isReduced || Date().timeIntervalSince(pageSince) < T.pageFade)
    }

    func body(content: Content) -> some View {
        content
            .opacity(shown ? 1 : 0)
            .onAppear {
                guard !shown else { return }
                withAnimation(live ? T.ease(T.landFade)?.delay(Double(min(index, T.landStaggerMax)) * T.landStagger) : nil) { shown = true }
            }
    }
}

struct GlideCapsule: ViewModifier {
    let lit: Int?
    let cell: CGFloat
    let height: CGFloat
    let fill: RGBA
    let pressed: Bool
    var lead: GlideLead? = nil
    var dips = false
    @Environment(\.isSnapshot) private var isSnapshot

    func body(content: Content) -> some View {
        content.background(alignment: .leading) {
            if isSnapshot {
                Capsule().fill(fill.color).frame(width: cell, height: height).offset(x: CGFloat(lit ?? 0) * cell).opacity(lit == nil ? 0 : 1)
            } else {
                GlideLayer(lit: lit, cell: cell, height: height, fill: fill, pressed: pressed, dips: dips, lead: lead).allowsHitTesting(false)
            }
        }
    }
}

@MainActor final class GlideLead {
    fileprivate weak var view: GlideLayerView?

    func go(to cell: Int) {
        guard let view else { return }
        view.move(to: cell)
        CATransaction.flush()
    }
}

private struct GlideLayer: NSViewRepresentable {
    let lit: Int?
    let cell: CGFloat
    let height: CGFloat
    let fill: RGBA
    let pressed: Bool
    let dips: Bool
    let lead: GlideLead?

    func makeNSView(context: Context) -> GlideLayerView { GlideLayerView() }

    func updateNSView(_ view: GlideLayerView, context: Context) {
        lead?.view = view
        view.dips = dips
        view.update(lit: lit, cell: cell, height: height, fill: fill, pressed: pressed && !Motion.isReduced)
    }
}

final class GlideLayerView: NSView {
    var dips = false
    private let root = CALayer()
    private let mover = CALayer()
    private let dip = CALayer()
    private let press = CALayer()
    private let capsule = CALayer()
    private var at: Int?
    private var shown = false
    private var pressed = false
    private var cell: CGFloat = 0
    private var height: CGFloat = 0

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.addSublayer(root)
        root.addSublayer(mover)
        mover.addSublayer(dip)
        dip.addSublayer(press)
        press.addSublayer(capsule)
        capsule.cornerCurve = .circular
        root.opacity = 0
    }

    required init?(coder: NSCoder) { fatalError() }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func update(lit: Int?, cell: CGFloat, height: CGFloat, fill: RGBA, pressed: Bool) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        capsule.backgroundColor = CGColor(srgbRed: fill.r, green: fill.g, blue: fill.b, alpha: fill.a)
        if cell != self.cell || height != self.height {
            self.cell = cell
            self.height = height
            place()
        }
        CATransaction.commit()
        move(to: lit)
        squeeze(pressed)
    }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        place()
        CATransaction.commit()
    }

    private func place() {
        root.frame = bounds
        for layer in [mover, dip, press, capsule] { layer.bounds = CGRect(x: 0, y: 0, width: cell, height: height) }
        mover.position = CGPoint(x: x(at), y: bounds.midY)
        dip.position = CGPoint(x: cell / 2, y: height / 2)
        press.position = CGPoint(x: cell / 2, y: height / 2)
        capsule.position = CGPoint(x: capsule.anchorPoint.x * cell, y: height / 2)
        capsule.cornerRadius = height / 2
    }

    private func x(_ index: Int?) -> CGFloat { (CGFloat(index ?? 0) + 0.5) * cell }

    func move(to lit: Int?) {
        guard let lit else {
            if shown { shown = false; fade(to: 0) }
            return
        }
        if shown, let from = at {
            guard from != lit else { return }
            at = lit
            glide(from: from, to: lit)
        } else {
            at = lit
            shown = true
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            mover.removeAnimation(forKey: "glide")
            mover.position.x = x(lit)
            CATransaction.commit()
            fade(to: 1)
        }
    }

    private func fade(to opacity: Float) {
        let from = root.presentation()?.opacity ?? root.opacity
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        root.opacity = opacity
        CATransaction.commit()
        guard !Motion.isReduced else { root.removeAnimation(forKey: "fade"); return }
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = from
        fade.toValue = opacity
        fade.duration = T.pillFade
        fade.timingFunction = Self.curve(T.ease)
        root.add(fade, forKey: "fade")
    }

    private func glide(from: Int, to: Int) {
        let start = mover.presentation()?.position.x ?? mover.position.x
        let forward = to > from
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        mover.position.x = x(to)
        capsule.anchorPoint = CGPoint(x: forward ? 0 : 1, y: 0.5)
        capsule.position = CGPoint(x: capsule.anchorPoint.x * cell, y: height / 2)
        CATransaction.commit()
        guard !Motion.isReduced else {
            mover.removeAnimation(forKey: "glide")
            capsule.removeAnimation(forKey: "stretch")
            dip.removeAnimation(forKey: "dip")
            return
        }
        let glide = CABasicAnimation(keyPath: "position.x")
        glide.fromValue = start
        glide.toValue = x(to)
        glide.duration = T.pillSlide
        glide.timingFunction = Self.curve(T.pillEase)
        mover.add(glide, forKey: "glide")
        let stretch = CAKeyframeAnimation(keyPath: "transform")
        let steps = Self.stretchSteps
        stretch.values = (0...steps).map { i in
            let k = GlideStretch.amount(Double(i) / Double(steps))
            return CATransform3DMakeScale(1 + (T.pillStretch - 1) * k, 1 + (T.pillStretchY - 1) * k, 1)
        }
        stretch.duration = T.pillSlide
        capsule.add(stretch, forKey: "stretch")
        if dips { dip.add(SwitchDip.animation(), forKey: "dip") }
    }

    private func squeeze(_ on: Bool) {
        guard on != pressed else { return }
        pressed = on
        let from = press.presentation()?.transform ?? press.transform
        let to = on ? CATransform3DMakeScale(T.pillPress, T.pillPress, 1) : CATransform3DIdentity
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        press.transform = to
        CATransaction.commit()
        guard !Motion.isReduced else { press.removeAnimation(forKey: "press"); return }
        let squeeze = CABasicAnimation(keyPath: "transform")
        squeeze.fromValue = from
        squeeze.toValue = to
        squeeze.duration = on ? T.pressIn : T.pillSlide
        squeeze.timingFunction = on ? CAMediaTimingFunction(name: .easeOut) : Self.curve(T.pillEase)
        press.add(squeeze, forKey: "press")
    }

    private static let stretchSteps = 30

    private static func curve(_ c: (Double, Double, Double, Double)) -> CAMediaTimingFunction {
        CAMediaTimingFunction(controlPoints: Float(c.0), Float(c.1), Float(c.2), Float(c.3))
    }
}

enum GlideStretch {
    static func amount(_ progress: Double) -> CGFloat {
        let e = UnitCurve.easeInOut.value(at: min(max(progress, 0), 1))
        return e < T.pillStretchPeak ? e / T.pillStretchPeak : (1 - e) / (1 - T.pillStretchPeak)
    }
}

enum SwitchDip {
    private static let rate = 120.0
    private static let back = Spring.smooth(duration: T.switchDipBack)

    static func scale(at t: Double) -> CGFloat {
        let depth = 1 - T.switchDip
        if t <= T.switchDipIn { return 1 - depth * UnitCurve.easeOut.value(at: t / T.switchDipIn) }
        return T.switchDip + CGFloat(back.value(target: Double(depth), time: t - T.switchDipIn))
    }

    static func animation() -> CAKeyframeAnimation {
        let steps = Int((T.switchDipIn + back.settlingDuration) * rate)
        let dip = CAKeyframeAnimation(keyPath: "transform")
        dip.values = (0...steps).map { i in
            let s = scale(at: Double(i) / rate)
            return CATransform3DMakeScale(s, s, 1)
        } + [CATransform3DIdentity]
        dip.duration = Double(steps + 1) / rate
        return dip
    }
}
