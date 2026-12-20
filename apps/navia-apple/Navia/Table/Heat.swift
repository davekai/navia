import AppKit
import QuartzCore
import NaviaCoreFFI

/// the album table's Heat column: Deezer's `rank` as five thin bars against the
/// table's own range, the hottest song full and tinted, with a light passing across it while hovered or playing.
struct HeatScale {
    nonisolated static let bars = Int(heatBars())

    private let places: [String: HeatPlace]

    init(ranks: [String: UInt64] = [:]) {
        places = ranks.isEmpty ? [:] : heatPlaces(ranks: ranks)
    }

    var isEmpty: Bool { places.isEmpty }

    /// bars lit for a song.
    func lit(_ song: String) -> Int? { places[song].map { Int($0.lit) } }

    /// "#2 of 10 on this album · Very popular on Deezer".
    func tip(_ song: String) -> String? {
        guard let p = places[song] else { return nil }
        let level = switch p.level {
        case .veryPopular: L("Very popular on Deezer")
        case .popular: L("Popular on Deezer")
        case .fairlyPopular: L("Fairly popular on Deezer")
        case .lessPopular: L("Less popular on Deezer")
        case .littleKnown: L("Little known on Deezer")
        }
        return L("#{place} of {count} on this album · {level}", ["place": "\(p.place)", "count": "\(p.count)", "level": level])
    }
}

/// every bar on whole device pixels, so the thin bars stay crisp and even at any scale. the sweep is a
/// Core Animation keyframe animation, so the app doesn't redraw while the light moves.
final class HeatMeterView: NSView {
    private var bars: [CAGradientLayer] = []
    private var lights: [CALayer] = []
    private var lit = 0
    private var hot: RGBA?
    private var now = false
    private var sweeping = false

    override var isFlipped: Bool { true }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        setAccessibilityElement(true)
        setAccessibilityRole(.image)
        for _ in 0..<HeatScale.bars {
            let bar = CAGradientLayer()
            let light = CALayer()
            light.backgroundColor = T.popularityHeatTop.ns.cgColor
            light.opacity = 0
            layer?.addSublayer(bar)
            layer?.addSublayer(light)
            bars.append(bar)
            lights.append(light)
        }
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    /// `hot` is the cover's tint for the hottest song, whose bars run from it to white.
    func configure(lit: Int, hot: RGBA?, now: Bool, tip: String, accentSoft: RGBA) {
        self.lit = lit
        self.hot = hot
        self.now = now
        toolTip = tip
        setAccessibilityLabel(tip)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for (i, bar) in bars.enumerated() {
            if let hot {
                bar.colors = [hot.ns.cgColor, T.popularityHeatTop.ns.cgColor]
            } else {
                let color = i < lit ? (now ? accentSoft : T.popularityOn) : T.popularityOff
                bar.colors = [color.ns.cgColor, color.ns.cgColor]
            }
            // bottom to top.
            bar.startPoint = CGPoint(x: 0.5, y: 1)
            bar.endPoint = CGPoint(x: 0.5, y: 0)
        }
        CATransaction.commit()
        needsLayout = true
    }

    /// the light passes on the hottest song while its row is hovered or playing, and never under Reduce Motion.
    func setSweeping(_ on: Bool) {
        let on = on && hot != nil && !Motion.isReduced
        guard on != sweeping else { return }
        sweeping = on
        let start = CACurrentMediaTime()
        for (i, light) in lights.enumerated() {
            light.removeAllAnimations()
            guard on else { continue }
            let flash = CAKeyframeAnimation(keyPath: "opacity")
            flash.values = [0, 1, 0, 0]
            flash.keyTimes = [0, NSNumber(value: T.heatFlashPeak), NSNumber(value: T.heatFlashEnd), 1]
            let ease = CAMediaTimingFunction(controlPoints: Float(T.ease.0), Float(T.ease.1), Float(T.ease.2), Float(T.ease.3))
            flash.timingFunctions = [ease, ease, CAMediaTimingFunction(name: .linear)]
            flash.duration = T.popularityHeatSweep
            flash.repeatCount = .infinity
            flash.beginTime = layer.map { $0.convertTime(start, from: nil) } ?? start
            flash.beginTime += Double(i) * T.popularityHeatSweepStep
            light.add(flash, forKey: "sweep")
        }
    }

    override func layout() {
        super.layout()
        // sizes in whole device pixels, then every bar from one snapped origin, so bars and gaps all match.
        let scale = window?.backingScaleFactor ?? 2
        let device = { (v: CGFloat) in max(1, (v * scale).rounded()) / scale }
        let w = device(T.popularityBarW), gap = device(T.popularityBarGap), h = device(T.popularityBarH)
        let top = convert(NSPoint(x: 0, y: (bounds.height - h) / 2), to: nil)
        let origin = convert(NSPoint(x: (top.x * scale).rounded() / scale, y: (top.y * scale).rounded() / scale), from: nil)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for i in 0..<HeatScale.bars {
            let rect = NSRect(x: origin.x + CGFloat(i) * (w + gap), y: origin.y, width: w, height: h)
            for layer in [bars[i], lights[i]] {
                layer.frame = rect
                layer.cornerRadius = w / 2
                layer.contentsScale = scale
            }
        }
        CATransaction.commit()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        needsLayout = true
    }

    /// the meter's own width.
    static var width: CGFloat { CGFloat(HeatScale.bars) * (T.popularityBarW + T.popularityBarGap) - T.popularityBarGap }
}
