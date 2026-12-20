import AVFoundation
import AppKit
import NaviaCoreFFI
import SwiftUI

/// a motion video, muted and looping. it plays only while its window is key and can be seen and the view is on screen,
/// and holds its frame otherwise. its place lives in `MotionPlayers` under `key`: a view leaving lets the player go and
/// keeps only where it was, and coming back opens the file again on that frame, with `still` under it meanwhile. the
/// first time it streams and the core keeps the file after it, later it plays the kept file. the first time it shows, or each
/// time with `reveal`, it fades in over what's under it `wait` seconds after it was shown, or at its first frame if that
/// comes later, and `onReveal` runs as it starts to.
struct MotionVideo: View {
    /// the player's place: one album in the side player, one album page or one artist page.
    let key: String
    let video: AppleMotionVideo
    let core: NaviaCore
    var still: URL? = nil
    var wait: Double = 0
    var fade: Double = T.motionReveal
    var reveal = false
    /// points under the picture its last row is stretched down, as `StretchedFoot` does.
    var foot: CGFloat = 0
    /// the song it goes with is playing. false holds its frame, its first one if it hasn't shown yet.
    var playing = true
    /// another place showing the same loop in another shape: it starts at that one's moment instead of its own.
    var joins: String? = nil
    var onReveal: () -> Void = {}

    var body: some View {
        MotionVideoLayer(key: key, video: video, core: core, still: still, wait: wait, fade: fade, reveal: reveal, released: HiddenMemory.shared.released,
                         foot: foot, playing: playing, joins: joins, onReveal: onReveal)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

private struct MotionVideoLayer: NSViewRepresentable {
    let key: String
    let video: AppleMotionVideo
    let core: NaviaCore
    let still: URL?
    let wait: Double
    let fade: Double
    let reveal: Bool
    let released: Bool
    let foot: CGFloat
    let playing: Bool
    let joins: String?
    let onReveal: () -> Void

    func makeNSView(context: Context) -> MotionVideoView { MotionVideoView(wait: wait, fade: fade, reveal: reveal) }

    func updateNSView(_ view: MotionVideoView, context: Context) {
        view.onReveal = onReveal
        view.stillURL = still
        view.foot = foot
        view.playing = playing
        let player = MotionPlayers.shared.entry(key, core: core)
        player.joined = joins.map { MotionPlayers.shared.entry($0, core: core) }
        view.attach(player)
        view.released = released
        view.show(video)
    }

    static func dismantleNSView(_ view: MotionVideoView, coordinator: ()) { view.detach() }
}

/// the motion videos by place. a place no view shows holds no player, only where it was, so a video continues there
/// when it comes back. the oldest of those are forgotten past `keptUnseen`.
@MainActor final class MotionPlayers {
    static let shared = MotionPlayers()
    private var entries: [String: MotionPlayer] = [:]
    private static let keptUnseen = 8

    func entry(_ key: String, core: NaviaCore) -> MotionPlayer {
        if let known = entries[key] { return known }
        let made = MotionPlayer(core: core)
        entries[key] = made
        return made
    }

    /// drops the oldest players no view shows, past `keptUnseen`.
    func trim() {
        let unseen = entries.filter { $0.value.viewers == 0 }.sorted { $0.value.used < $1.value.used }
        for (key, player) in unseen.dropLast(Self.keptUnseen) {
            player.letGo()
            entries.removeValue(forKey: key)
        }
    }

    /// how many places hold a loaded player.
    var loaded: Int { entries.values.count { $0.loaded } }
}

/// one video's player and where it is: streaming or the kept file, its held frame, whether it has shown. another size of
/// the video opens beside the one playing and takes over on the same frame.
@MainActor final class MotionPlayer {
    private(set) var player = MotionPlayer.silent()
    private let core: NaviaCore
    /// the one item, streamed or the kept file, looped by seeking back at its end.
    private var item: AVPlayerItem?
    private var looping: NSObjectProtocol?
    private var itemWatch: NSKeyValueObservation?
    private var statusWatch: NSKeyValueObservation?
    private(set) var video: AppleMotionVideo?
    private(set) var file: URL?
    /// the variant the core was last asked to keep.
    private var keeping: String?
    /// set while a stream is still coming in, whose file is kept once it's here.
    private var unkept: NSKeyValueObservation?
    /// where it was when the player was let go, to come back on that frame.
    private var heldAt: CMTime?
    /// the same loop in another shape, whose moment it starts at.
    weak var joined: MotionPlayer?
    /// it has faded in once, so coming back shows it at once.
    var revealed = false
    /// let go while motion wasn't allowed, so it fades back in over its picture.
    var fadesBack = false
    /// the held frame it's on its way back to.
    private var heading: CMTime?
    var seeking: Bool { heading != nil }
    private var incoming: Incoming?
    var shownAt = Date()
    var used = Date()
    /// only views in a window and laid out: a copy built to measure a page must not keep the player or steer it.
    private let watchers = NSHashTable<MotionVideoView>.weakObjects()

    /// another size of the video, not shown yet.
    private final class Incoming {
        let video: AppleMotionVideo
        let file: URL?
        let player = MotionPlayer.silent()
        let item: AVPlayerItem
        var status: NSKeyValueObservation?
        var looping: NSObjectProtocol?
        /// counts the times it was lined up, so an older one's answer is dropped.
        var turn = 0
        /// when it was first due on screen.
        var due: Date?

        init(video: AppleMotionVideo, file: URL?, item: AVPlayerItem) {
            self.video = video
            self.file = file
            self.item = item
        }
    }

    init(core: NaviaCore) {
        self.core = core
    }

    private static func silent() -> AVQueuePlayer {
        let player = AVQueuePlayer()
        player.isMuted = true
        player.volume = 0
        player.preventsDisplaySleepDuringVideoPlayback = false
        player.actionAtItemEnd = .none
        return player
    }

    var loaded: Bool { item != nil }
    var viewers: Int { watchers.allObjects.count }

    func watch(_ view: MotionVideoView) {
        watchers.add(view)
        used = Date()
    }

    func unwatch(_ view: MotionVideoView) {
        watchers.remove(view)
        used = Date()
    }

    /// the player of a size about to take over.
    var incomingPlayer: AVQueuePlayer? { incoming?.player }

    private var position: CMTime { heading ?? player.currentTime() }

    /// a new variant (another size) carries on from the same moment.
    func show(_ next: AppleMotionVideo) {
        guard next.playlistUrl != (incoming?.video ?? video)?.playlistUrl else { return }
        dropIncoming()
        guard next.playlistUrl != video?.playlistUrl else { return }
        if loaded, revealed, !seeking {
            open(beside: next)
            return
        }
        // a player let go keeps only its held time, which the new variant carries on from too.
        let carried = loaded ? position : heldAt
        if video == nil { shownAt = Date() }
        dropItem()
        video = next
        file = nil
        heldAt = carried
        // clear over the picture until it's on the held frame, never black.
        if revealed { watchers.allObjects.forEach { $0.clear() } }
    }

    /// loads (the core keeps the variant only once it plays, so nothing is fetched for a view no one sees) and plays while
    /// any of its views is seen, or holds its frame where one can be seen.
    func follow() {
        let views = watchers.allObjects
        let play = views.contains(where: \.plays)
        guard let video else { player.pause(); return }
        if !loaded {
            guard views.contains(where: \.seen) || (heldAt != nil && views.contains(where: \.visible)) else { return }
            guard let opened = open(video) else { return }
            file = opened.file
            self.play(opened.item)
            keepOnceLoaded()
        }
        guard play != (player.rate != 0) else { return }
        if play { player.play() } else { player.pause() }
        lineUp()
    }

    /// holds its frame loaded while its views are put away.
    func hold() {
        player.pause()
        dropIncoming()
    }

    func release() {
        guard loaded else { return }
        heldAt = position
        keepIfShown()
        dropItem()
    }

    func letGo() {
        keepIfShown()
        dropItem()
        video = nil
    }

    var holding: Bool { heldAt != nil }

    /// opens `next` without showing it.
    private func open(beside next: AppleMotionVideo) {
        guard let opened = open(next) else { return }
        let item = opened.item
        let coming = Incoming(video: next, file: opened.file, item: item)
        incoming = coming
        coming.player.automaticallyWaitsToMinimizeStalling = false
        coming.player.insert(item, after: nil)
        coming.looping = loop(item, on: coming.player)
        watchers.allObjects.forEach { $0.prepare(coming.player) }
        coming.status = item.observe(\.status, options: [.initial, .new]) { [weak self, weak coming] item, _ in
            let status = item.status
            DispatchQueue.main.async {
                guard let self, let coming, self.incoming === coming, status != .unknown else { return }
                coming.status = nil
                if status == .readyToPlay { self.lineUp() } else { self.dropIncoming() }
            }
        }
    }

    /// puts the new size on the frame the old one is about to show, started at the moment the old one gets there.
    private func lineUp() {
        guard let coming = incoming, coming.item.status == .readyToPlay else { return }
        coming.turn += 1
        let turn = coming.turn
        pair(coming.player, coming.item, lead: T.motionSwapLead) { [weak self, weak coming] in
            self?.incoming === coming && coming?.turn == turn
        } met: { [weak self, weak coming] in
            if let coming { self?.takeOver(coming, turn) }
        }
    }

    /// puts `next` on the frame this one shows `lead` seconds from now and starts it as this one gets there, or on the held
    /// frame. `met` runs at that moment, unless `wanted` has said no.
    private func pair(_ next: AVQueuePlayer, _ item: AVPlayerItem, lead: Double, wanted: @escaping @MainActor () -> Bool, met: @escaping @MainActor () -> Void) {
        next.pause()
        let playing = player.rate != 0
        let length = item.duration
        let ahead = playing ? position + CMTime(seconds: lead, preferredTimescale: 600) : position
        let at = length.isNumeric && ahead >= length ? ahead - length : ahead
        item.seek(to: at, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
            DispatchQueue.main.async {
                guard wanted() else { return }
                guard playing, let self else { met(); return }
                var left = at - self.player.currentTime()
                // the old one is still before its end and the frame is after its start.
                if length.isNumeric, left.seconds < -length.seconds / 2 { left = left + length }
                next.setRate(1, time: at, atHostTime: CMClockGetTime(CMClockGetHostTimeClock()) + left)
                DispatchQueue.main.asyncAfter(deadline: .now() + max(0, left.seconds)) { if wanted() { met() } }
            }
        }
    }

    /// shows the new size in every view at once, when each has a frame of it, and lets the old one go. a view off screen
    /// may never get one, so they wait no longer than `motionSwapLimit`.
    private func takeOver(_ coming: Incoming, _ turn: Int) {
        guard incoming === coming, coming.turn == turn else { return }
        let views = watchers.allObjects
        let due = coming.due ?? Date()
        coming.due = due
        guard views.allSatisfy(\.isPrepared) || Date().timeIntervalSince(due) > T.motionSwapLimit else {
            DispatchQueue.main.asyncAfter(deadline: .now() + T.motionSwapPoll) { [weak self, weak coming] in
                guard let self, let coming else { return }
                self.takeOver(coming, turn)
            }
            return
        }
        incoming = nil
        views.forEach { $0.takePrepared() }
        dropItem()
        coming.player.automaticallyWaitsToMinimizeStalling = true
        player = coming.player
        item = coming.item
        looping = coming.looping
        video = coming.video
        file = coming.file
        follow()
        keepOnceLoaded()
    }

    private func dropIncoming() {
        guard let coming = incoming else { return }
        incoming = nil
        coming.looping.map(NotificationCenter.default.removeObserver)
        coming.player.pause()
        coming.player.removeAllItems()
        watchers.allObjects.forEach { $0.dropPrepared() }
    }

    /// the variant's kept file, else its stream.
    private func open(_ video: AppleMotionVideo) -> (item: AVPlayerItem, file: URL?)? {
        if let file = core.appleMotionKept(playlistUrl: video.playlistUrl).map({ URL(fileURLWithPath: $0) }) { return (AVPlayerItem(url: file), file) }
        guard let url = URL(string: video.playlistUrl) else { return nil }
        let item = AVPlayerItem(url: url)
        item.preferredMaximumResolution = CGSize(width: CGFloat(video.width), height: CGFloat(video.height))
        return (item, nil)
    }

    /// the core keeps a streamed video for next time, but only once the stream holds all of it: side by side the two
    /// share the network, and the video starts late.
    private func keepOnceLoaded() {
        unkept = nil
        guard file == nil, let item, keeping != video?.playlistUrl else { return }
        unkept = item.observe(\.loadedTimeRanges, options: [.initial, .new]) { [weak self] item, _ in
            guard item.duration.isNumeric, item.loadedTimeRanges.contains(where: { $0.timeRangeValue.end.seconds > item.duration.seconds - T.motionSwapLead }) else { return }
            DispatchQueue.main.async { if let self, self.item === item { self.keep() } }
        }
    }

    /// let go before all of it came: kept if it was seen, unless motion has to stop.
    private func keepIfShown() {
        if revealed, AppleArt.motionAllowed { keep() }
    }

    private func keep() {
        guard unkept != nil, let video else { return }
        unkept = nil
        keeping = video.playlistUrl
        let core = core
        Task.detached(priority: .utility) { _ = try? await core.appleMotionFile(video: video) }
    }

    /// one player and one item: the loop seeks back to the start at its end.
    private func play(_ item: AVPlayerItem) {
        self.item = item
        player.insert(item, after: nil)
        looping = loop(item, on: player)
        started()
    }

    private func loop(_ item: AVPlayerItem, on player: AVQueuePlayer) -> NSObjectProtocol {
        NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification, object: item, queue: .main) { [weak self, weak player] _ in
            MainActor.assumeIsolated {
                guard let player else { return }
                let playing = player.rate != 0
                player.seek(to: .zero, toleranceBefore: .zero, toleranceAfter: .zero)
                if playing { player.play() }
                // a long one the stream never held whole.
                if let self, player === self.player { self.keep() }
            }
        }
    }

    /// a video that has shown comes back through its views' `resumed`, from its held time or else its start, since their
    /// layers were cleared over the picture while it opened.
    private func started() {
        if let joined, joined.loaded {
            heldAt = nil
            meet(joined)
        } else if let heldAt {
            self.heldAt = nil
            resume(at: heldAt)
        } else if revealed {
            resume(at: .zero)
        }
    }

    /// the item seeks once it's ready, then each view's `resumed` shows its layer again on the held frame.
    private func resume(at time: CMTime) {
        heading = time
        whenReady { item in
            item.seek(to: time, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
                DispatchQueue.main.async { self?.arrived() }
            }
        }
    }

    /// starts beside `other` on the same moment of the loop, then shows.
    private func meet(_ other: MotionPlayer) {
        heading = other.position
        whenReady { [weak self, weak other] item in
            guard let self else { return }
            guard let other, other.loaded else { self.arrived(); return }
            self.player.automaticallyWaitsToMinimizeStalling = false
            other.pair(self.player, item, lead: T.coverJoinLead) { [weak self] in
                self?.item === item
            } met: { [weak self] in
                self?.player.automaticallyWaitsToMinimizeStalling = true
                self?.arrived()
                self?.follow()
            }
        }
    }

    /// on the frame it was headed for, so its views show it.
    private func arrived() {
        heading = nil
        watchers.allObjects.forEach { $0.resumed() }
    }

    private func whenReady(_ then: @escaping @MainActor (AVPlayerItem) -> Void) {
        itemWatch = player.observe(\.currentItem, options: [.initial, .new]) { [weak self] player, _ in
            guard let item = player.currentItem else { return }
            DispatchQueue.main.async {
                guard let self, self.player.currentItem === item else { return }
                self.itemWatch = nil
                self.statusWatch = item.observe(\.status, options: [.initial, .new]) { [weak self] item, _ in
                    guard item.status == .readyToPlay else { return }
                    DispatchQueue.main.async {
                        guard let self else { return }
                        self.statusWatch = nil
                        then(item)
                    }
                }
            }
        }
    }

    private func dropItem() {
        itemWatch = nil
        statusWatch = nil
        heading = nil
        unkept = nil
        dropIncoming()
        item = nil
        looping.map(NotificationCenter.default.removeObserver)
        looping = nil
        player.pause()
        player.removeAllItems()
    }
}

/// shows a `MotionPlayer` and tells it when it may play: the window key and seen, the view on screen. it watches its
/// place's player only while it's in a window and has a size.
final class MotionVideoView: NSView {
    var onReveal: () -> Void = {}
    var released = false { didSet { if released != oldValue { follow() } } }
    var stillURL: URL?
    var foot: CGFloat = 0 { didSet { if foot != oldValue { needsLayout = true } } }
    var playing = true { didSet { if playing != oldValue { follow() } } }
    private let wait: Double
    private let fade: Double
    /// fades in each time this view shows it, not only the first time its place does.
    private let revealsAgain: Bool
    /// this showing fades in: `revealsAgain`, or a player let go while motion wasn't allowed.
    private var fadesIn = false
    private var revealedHere = false
    private var attachedAt = Date()
    private var layers = Layers()
    private var shown: AVPlayerLayer { layers.shown }
    /// over `layers` and clear until a new size of the video takes over.
    private var prepared: Layers?
    /// the still under the video while a player opens again, let go once the video is back on its frame.
    private let underneath = CALayer()
    /// its place's player, watched while `entry` is set.
    private var place: MotionPlayer?
    private var entry: MotionPlayer?
    private var video: AppleMotionVideo?
    private var ready: NSKeyValueObservation?
    private var observers: [NSObjectProtocol] = []
    private var revealing: DispatchWorkItem?
    private var looking: DispatchWorkItem?

    /// the picture, and the same player flipped about its foot and scaled so its last pixel fills `foot`. inside `shown`,
    /// so it fades with it.
    private struct Layers {
        let shown = AVPlayerLayer()
        let stretched = AVPlayerLayer()

        init() {
            shown.videoGravity = .resizeAspectFill
            shown.opacity = 0
            shown.actions = ["bounds": NSNull(), "position": NSNull()]
            stretched.videoGravity = .resizeAspectFill
            stretched.anchorPoint = CGPoint(x: 0.5, y: 0)
            stretched.actions = ["bounds": NSNull(), "position": NSNull(), "transform": NSNull(), "hidden": NSNull()]
            shown.addSublayer(stretched)
        }

        func set(_ player: AVPlayer?) {
            shown.player = player
            stretched.player = player
        }

        func place(_ box: CGRect, foot: CGFloat, scale: CGFloat) {
            shown.frame = box
            stretched.isHidden = foot <= 0
            stretched.bounds = CGRect(origin: .zero, size: box.size)
            stretched.position = CGPoint(x: box.width / 2, y: 0)
            stretched.transform = CATransform3DMakeScale(1, -foot * scale, 1)
        }
    }

    init(wait: Double, fade: Double, reveal: Bool) {
        self.wait = wait
        self.fade = fade
        revealsAgain = reveal
        super.init(frame: .zero)
        #if DEBUG
        MotionVideoProbe.views.add(self)
        #endif
        wantsLayer = true
        layer?.masksToBounds = true
        underneath.contentsGravity = .resizeAspectFill
        underneath.actions = ["contents": NSNull(), "bounds": NSNull(), "position": NSNull()]
        layer?.addSublayer(underneath)
        layer?.addSublayer(shown)
        setAccessibilityElement(false)
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func layout() {
        super.layout()
        still {
            let box = NSRect(x: 0, y: self.foot, width: self.bounds.width, height: max(0, self.bounds.height - self.foot))
            self.underneath.frame = box
            for layers in [self.layers, self.prepared].compactMap({ $0 }) { layers.place(box, foot: self.foot, scale: self.window?.backingScaleFactor ?? 2) }
        }
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        watchIfShown()
    }

    func attach(_ next: MotionPlayer) {
        guard next !== place else { return }
        unwatch()
        place = next
        watchIfShown()
    }

    func detach() {
        unwatch()
        place = nil
    }

    private var canShow: Bool { window != nil && bounds.width > 0 && bounds.height > 0 }

    private func watchIfShown() {
        if canShow, entry == nil, let place { watch(place) } else if !canShow { unwatch() }
    }

    private func watch(_ next: MotionPlayer) {
        entry = next
        attachedAt = Date()
        revealedHere = false
        fadesIn = revealsAgain || next.fadesBack
        next.watch(self)
        layers.set(next.player)
        next.incomingPlayer.map(prepare)
        // back to a video that has shown: on at once, on its frame, no fade and no cover first.
        if next.revealed, !fadesIn {
            revealedHere = true
            still { self.shown.opacity = next.seeking ? 0 : 1 }
        }
        if let video { show(video) }
    }

    private func unwatch() {
        revealing?.cancel()
        looking?.cancel()
        looking = nil
        ready = nil
        guard let entry else { return }
        self.entry = nil
        entry.unwatch(self)
        entry.follow()
        if !AppleArt.motionAllowed { entry.fadesBack = true }
        layers.set(nil)
        dropPrepared()
        still {
            self.shown.opacity = 0
            self.underneath.contents = nil
        }
        // a view taking its place in the same pass keeps it, as the side player's next song of the album does.
        // otherwise the player goes and only its frame's time is kept.
        DispatchQueue.main.async {
            if entry.viewers == 0 { entry.release() }
            MotionPlayers.shared.trim()
        }
    }

    /// puts a new size's player over the picture, not seen yet.
    fileprivate func prepare(_ player: AVPlayer) {
        dropPrepared()
        let next = Layers()
        next.set(player)
        prepared = next
        still { self.layer?.addSublayer(next.shown) }
        needsLayout = true
    }

    /// has a frame of the new size, or can't be seen.
    fileprivate var isPrepared: Bool { prepared.map(\.shown.isReadyForDisplay) ?? true }

    fileprivate func takePrepared() {
        guard let next = prepared, let entry else { return }
        prepared = nil
        let old = layers
        layers = next
        if !revealedHere { ready = nil }
        still {
            next.shown.opacity = entry.revealed ? 1 : 0
            old.shown.removeFromSuperlayer()
        }
        old.set(nil)
    }

    fileprivate func dropPrepared() {
        guard let next = prepared else { return }
        prepared = nil
        still { next.shown.removeFromSuperlayer() }
        next.set(nil)
    }

    /// the player is back on the held frame after a reload, so the layer can show again.
    fileprivate func resumed() {
        if fadesIn, !revealedHere { reveal(); return }
        still {
            self.shown.opacity = 1
            self.underneath.contents = nil
        }
    }

    func show(_ next: AppleMotionVideo) {
        video = next
        guard let entry else { return }
        entry.show(next)
        follow()
    }

    fileprivate func clear() { still { self.shown.opacity = 0 } }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        observers.forEach(NotificationCenter.default.removeObserver)
        observers.removeAll()
        watchIfShown()
        guard let window else { return }
        let center = NotificationCenter.default
        let watched: [(Notification.Name, AnyObject?)] = [
            (NSWindow.didBecomeKeyNotification, window), (NSWindow.didResignKeyNotification, window),
            (NSWindow.didMiniaturizeNotification, window), (NSWindow.didDeminiaturizeNotification, window),
            (NSWindow.didChangeOcclusionStateNotification, window),
            (NSApplication.didHideNotification, nil), (NSApplication.didUnhideNotification, nil)]
        for (name, object) in watched {
            observers.append(center.addObserver(forName: name, object: object, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.follow() }
            })
        }
        if let clip = enclosingScrollView?.contentView {
            clip.postsBoundsChangedNotifications = true
            observers.append(center.addObserver(forName: NSView.boundsDidChangeNotification, object: clip, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.follow() }
            })
        }
        follow()
    }

    private var isKey: Bool {
        #if DEBUG
        if let key = MotionVideoProbe.key { return key }
        #endif
        return window?.isKeyWindow == true
    }

    /// can be seen at all. read straight from the window and `HiddenMemory`, since `released` arrives a pass later than
    /// the notices that call this.
    fileprivate var visible: Bool {
        guard let window, !released, !HiddenMemory.shared.released, !window.isMiniaturized, !NSApp.isHidden else { return false }
        #if DEBUG
        if MotionVideoProbe.key != nil { return !visibleRect.isEmpty }
        #endif
        return window.occlusionState.contains(.visible) && !visibleRect.isEmpty
    }

    fileprivate var seen: Bool { visible && isKey }
    fileprivate var plays: Bool { seen && playing }

    private func follow() {
        guard let entry, entry.video != nil else { return }
        // put away, the player holds its frame loaded, so it's back on screen the moment the window is.
        guard !released, !HiddenMemory.shared.released else { entry.hold(); return }
        if entry.holding || entry.seeking, visible, entry.revealed {
            still { self.shown.opacity = 0 }
            showStill()
        }
        entry.follow()
        if entry.loaded, ready == nil, !entry.seeking, !revealedHere { watchReady() }
        if !entry.loaded { lookAgain() }
    }

    /// a player sliding in starts outside the window, and nothing tells when it has come inside.
    private func lookAgain() {
        guard looking == nil, window != nil, visibleRect.isEmpty, Date().timeIntervalSince(attachedAt) < T.motionEntrance else { return }
        let look = DispatchWorkItem { [weak self] in
            self?.looking = nil
            self?.follow()
        }
        looking = look
        DispatchQueue.main.asyncAfter(deadline: .now() + T.motionSwapPoll, execute: look)
    }

    /// the still under the video while it opens again, decoded at this view's size.
    private func showStill() {
        guard let stillURL, underneath.contents == nil, bounds.width > 0 else { return }
        let pixels = Int((max(bounds.width, bounds.height) * (window?.backingScaleFactor ?? 2)).rounded(.up))
        let space = ArtworkLoader.shared.displaySpace
        Task { [weak self] in
            let image = await Task.detached(priority: .userInitiated) { ArtworkLoader.decode(stillURL, pixels: pixels, space: space) }.value
            guard let self, let entry = self.entry, entry.holding || self.shown.opacity == 0 else { return }
            self.still { self.underneath.contents = image?.cgImage(forProposedRect: nil, context: nil, hints: nil) }
        }
    }

    private func watchReady() {
        ready = shown.observe(\.isReadyForDisplay, options: [.initial, .new]) { [weak self] layer, _ in
            guard layer.isReadyForDisplay else { return }
            DispatchQueue.main.async { self?.reveal() }
        }
    }

    private func still(_ change: () -> Void) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        change()
        CATransaction.commit()
    }

    private func reveal() {
        // a player coming back reveals once it's on its held frame.
        guard let entry, !entry.seeking, !revealedHere else { return }
        entry.revealed = true
        entry.fadesBack = false
        revealedHere = true
        ready = nil
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.onReveal()
            CATransaction.begin()
            CATransaction.setAnimationDuration(Motion.isReduced ? 0 : self.fade)
            CATransaction.setAnimationTimingFunction(CAMediaTimingFunction(controlPoints: Float(T.hoverEase.0), Float(T.hoverEase.1), Float(T.hoverEase.2), Float(T.hoverEase.3)))
            CATransaction.setCompletionBlock { [weak self] in self?.underneath.contents = nil }
            self.shown.opacity = 1
            CATransaction.commit()
        }
        revealing = work
        let since = fadesIn ? attachedAt : entry.shownAt
        DispatchQueue.main.asyncAfter(deadline: .now() + max(0, wait - Date().timeIntervalSince(since)), execute: work)
    }
}

#if DEBUG
extension MotionVideoView {
    func recheck() { follow() }

    var probe: [String: Any] {
        let player = entry?.player
        let time = player?.currentTime().seconds ?? -1
        return ["video": entry?.video.map { "\($0.codec) \($0.width)x\($0.height) \($0.bitrate)" } ?? "", "file": entry?.file?.lastPathComponent ?? "",
                "loaded": entry?.loaded ?? false, "rate": Double(player?.rate ?? 0), "time": time.isFinite ? time : -1,
                "opacity": Double(shown.opacity), "swapping": entry?.incomingPlayer != nil, "revealed": entry?.revealed ?? false, "released": released, "inWindow": window != nil, "watching": entry != nil,
                "visibleRectEmpty": visibleRect.isEmpty, "size": [Int(bounds.width), Int(bounds.height)], "streaming": entry?.loaded == true && entry?.file == nil]
    }
}

@MainActor enum MotionVideoProbe {
    static let views = NSHashTable<MotionVideoView>.weakObjects()
    static var key: Bool?

    static func report() -> [[String: Any]] { views.allObjects.map(\.probe) }

    static func players() -> [String: Any] { MotionPlayers.shared.probe }
}

extension MotionPlayers {
    var probe: [String: Any] { entries.mapValues(\.probe) }
}

extension MotionPlayer {
    var probe: [String: Any] {
        func seconds(_ time: CMTime?) -> Double { time.map(\.seconds).flatMap { $0.isFinite ? $0 : nil } ?? -1 }
        return ["loaded": loaded, "held": seconds(heldAt), "time": loaded ? seconds(player.currentTime()) : -1,
                "length": seconds(player.currentItem?.duration), "viewers": viewers, "rate": Double(player.rate)]
    }
}
#endif
