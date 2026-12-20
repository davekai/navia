import AppKit
import NaviaCoreFFI
import SwiftUI
import Synchronization

/// an animated cover read from the core's cached file a frame at a time. only the first frame stays decoded.
nonisolated final class AnimatedFrames: @unchecked Sendable {
    let first: CGImage
    /// seconds per frame.
    let delays: [Double]
    let aspect: CGFloat
    var count: Int { delays.count }
    private let art: NaviaAnimatedArt
    private let space: CGColorSpace?
    private let width: Int
    private let height: Int
    private let info: CGBitmapInfo

    init?(_ art: NaviaAnimatedArt, space: CGColorSpace? = nil) {
        width = Int(art.width())
        height = Int(art.height())
        delays = art.delaysMs().map { Double($0) / 1000 }
        guard width > 0, height > 0, delays.count > 1, delays.reduce(0, +) > 0 else { return nil }
        aspect = CGFloat(width) / CGFloat(height)
        self.art = art
        self.space = space
        // the core's frames are straight (not premultiplied) RGBA.
        info = CGBitmapInfo(rawValue: (art.opaque() ? CGImageAlphaInfo.noneSkipLast : CGImageAlphaInfo.last).rawValue)
        guard let data = try? art.frame(index: 0), let first = Self.image(data, width: width, height: height, info: info, space: space) else { return nil }
        self.first = first
        #if DEBUG
        AnimatedArtProbe.live.add(1, ordering: .relaxed)
        #endif
    }

    /// decodes frame `index` from disk, off the main thread.
    func image(_ index: Int) -> CGImage? {
        guard index > 0 else { return first }
        return (try? art.frame(index: UInt32(index))).flatMap { Self.image($0, width: width, height: height, info: info, space: space) }
    }

    private static func image(_ data: Data, width: Int, height: Int, info: CGBitmapInfo, space: CGColorSpace?) -> CGImage? {
        guard data.count == width * height * 4, let provider = CGDataProvider(data: data as CFData),
              let image = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: info, provider: provider, decode: nil,
                                  shouldInterpolate: true, intent: .defaultIntent)
        else { return nil }
        return space.map { ArtworkLoader.forDisplay(image, space: $0) } ?? image
    }

    #if DEBUG
    deinit { AnimatedArtProbe.live.subtract(1, ordering: .relaxed) }
    #endif
}

#if DEBUG
enum AnimatedArtProbe {
    nonisolated static let live = Atomic<Int>(0)
    @MainActor static let views = NSHashTable<AnimatedArtNSView>.weakObjects()

    @MainActor static func report() -> [String: Any] {
        ["liveFrameSets": live.load(ordering: .relaxed),
         "views": views.allObjects.map { $0.probe }]
    }
}
#endif

/// on its own layer, so SwiftUI isn't redrawn per frame. frames are decoded `ahead` of time, rests on the first frame
/// while unseen or under Reduce Motion.
struct AnimatedArtLayer: NSViewRepresentable {
    let frames: AnimatedFrames
    var alignment: Alignment = .center

    func makeNSView(context: Context) -> AnimatedArtNSView { AnimatedArtNSView(frames: frames, alignment: alignment) }

    func updateNSView(_ view: AnimatedArtNSView, context: Context) {
        view.alignment = alignment
        if view.frames !== frames { view.frames = frames }
    }
}

final class AnimatedArtNSView: NSView {
    var frames: AnimatedFrames { didSet { restart() } }
    var alignment: Alignment { didSet { needsLayout = true } }
    private let art = CALayer()
    private var observers: [NSObjectProtocol] = []
    private var playing = false
    private var shown = 0
    private var due: CFTimeInterval = 0
    private var ready: [Int: CGImage] = [:]
    private var asked = Set<Int>()
    private var waiting = false
    private var timer: Timer?
    private static let ahead = 2
    private static let decoder = DispatchQueue(label: "navia.animated-art", qos: .userInitiated)

    init(frames: AnimatedFrames, alignment: Alignment) {
        self.frames = frames
        self.alignment = alignment
        super.init(frame: .zero)
        wantsLayer = true
        layer?.masksToBounds = true
        art.contentsGravity = .resize
        art.actions = ["contents": NSNull(), "bounds": NSNull(), "position": NSNull()]
        layer?.addSublayer(art)
        art.contents = frames.first
        setAccessibilityElement(false)
        #if DEBUG
        AnimatedArtProbe.views.add(self)
        #endif
    }

    #if DEBUG
    var probe: [String: Any] {
        ["running": playing, "speed": art.speed, "frames": frames.count, "decodedAhead": ready.count,
         "inWindow": window != nil, "occludedVisible": window?.occlusionState.contains(.visible) ?? false,
         "miniaturized": window?.isMiniaturized ?? false, "visibleRectEmpty": visibleRect.isEmpty,
         "size": [Int(bounds.width), Int(bounds.height)]]
    }
    #endif

    required init?(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func layout() {
        super.layout()
        // fill like `object-fit: cover`, placed by the alignment.
        let box = bounds.size
        guard box.width > 0, box.height > 0 else { return }
        let aspect = frames.aspect
        var size = CGSize(width: box.width, height: box.width / aspect)
        if size.height < box.height { size = CGSize(width: box.height * aspect, height: box.height) }
        let x = (box.width - size.width) / 2
        let y: CGFloat = switch alignment.vertical {
        case .top: 0
        case .bottom: box.height - size.height
        default: (box.height - size.height) / 2
        }
        art.frame = CGRect(origin: CGPoint(x: x, y: y), size: size)
        art.contentsScale = window?.backingScaleFactor ?? 2
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        observers.forEach { NotificationCenter.default.removeObserver($0) }
        observers.removeAll()
        NSWorkspace.shared.notificationCenter.removeObserver(self)
        guard let window else { stop(); return }
        let center = NotificationCenter.default
        for name in [NSWindow.didChangeOcclusionStateNotification, NSWindow.didMiniaturizeNotification, NSWindow.didDeminiaturizeNotification] {
            observers.append(center.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.update() }
            })
        }
        if let clip = enclosingScrollView?.contentView {
            clip.postsBoundsChangedNotifications = true
            observers.append(center.addObserver(forName: NSView.boundsDidChangeNotification, object: clip, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.update() }
            })
        }
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(motionChanged),
                                                          name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil)
        update()
    }

    @objc private func motionChanged() { update() }

    private var shouldPlay: Bool {
        guard let window, !Motion.isReduced, !window.isMiniaturized, window.occlusionState.contains(.visible) else { return false }
        return !visibleRect.isEmpty
    }

    private func update() {
        if shouldPlay { play() } else { stop() }
    }

    private func restart() {
        stop()
        art.contents = frames.first
        needsLayout = true
        update()
    }

    private func play() {
        guard !playing else { return }
        playing = true
        shown = 0
        art.contents = frames.first
        due = CACurrentMediaTime() + frames.delays[0]
        fetchAhead()
        schedule()
    }

    private func fetchAhead() {
        for step in 1...Self.ahead {
            let index = (shown + step) % frames.count
            guard index > 0, ready[index] == nil, asked.insert(index).inserted else { continue }
            let frames = self.frames
            Self.decoder.async {
                let image = frames.image(index)
                DispatchQueue.main.async { [weak self] in
                    MainActor.assumeIsolated {
                        guard let self, self.playing, self.frames === frames else { return }
                        self.asked.remove(index)
                        guard let image else { return }
                        self.ready[index] = image
                        if self.waiting { self.advance() }
                    }
                }
            }
        }
    }

    private func schedule() {
        let timer = Timer(fire: Date(timeIntervalSinceNow: max(0, due - CACurrentMediaTime())), interval: 0, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.advance() }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    private func advance() {
        guard playing else { return }
        let next = (shown + 1) % frames.count
        guard let image = next == 0 ? frames.first : ready.removeValue(forKey: next) else {
            waiting = true
            fetchAhead()
            return
        }
        waiting = false
        art.contents = image
        shown = next
        let now = CACurrentMediaTime()
        // a late frame starts its own time from now, so the loop doesn't rush to catch up.
        due = max(due, now - frames.delays[shown]) + frames.delays[shown]
        fetchAhead()
        schedule()
    }

    private func stop() {
        guard playing else { return }
        playing = false
        timer?.invalidate()
        timer = nil
        waiting = false
        ready.removeAll()
        asked.removeAll()
        art.contents = frames.first
    }
}
