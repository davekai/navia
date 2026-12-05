import Foundation
import NaviaCoreFFI

@MainActor @Observable final class RoundupSound {
    private(set) var song: SongRow?
    var muted = false { didSet { aim() } }
    @ObservationIgnored private let player: NaviaPlayer
    @ObservationIgnored private let level: () -> Float
    @ObservationIgnored private let chorus: (SongRow) async -> UInt32?
    @ObservationIgnored private var starts: [String: UInt64] = [:]
    #if DEBUG
    @ObservationIgnored private var from = "-"
    #endif
    @ObservationIgnored private var next: SongRow??
    @ObservationIgnored private var paused = false
    @ObservationIgnored private var gain: Float = 0
    @ObservationIgnored private var target: Float = 0
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var stopped = false

    init(player: NaviaPlayer, level: @escaping () -> Float, chorus: @escaping (SongRow) async -> UInt32?) {
        self.player = player
        self.level = level
        self.chorus = chorus
        player.setRepeat(mode: .one)
        player.setVolume(volume: 0)
    }

    func play(_ song: SongRow?) {
        guard !stopped else { return }
        if song != nil, song?.id == self.song?.id {
            next = nil
            return aim()
        }
        guard song?.id != (next ?? self.song)?.id else { return }
        next = .some(song)
        if self.song == nil || gain <= 0 { swap() } else { aim() }
    }

    func prepare(_ songs: [SongRow]) {
        Task { [weak self] in
            for song in songs {
                guard let self, !self.stopped else { return }
                if let ms = await self.chorus(song) { self.starts[song.id] = UInt64(ms) }
            }
        }
    }

    func setPaused(_ on: Bool) {
        paused = on
        if on { player.pause() } else if song != nil { player.play() }
    }

    func stop() {
        guard !stopped else { return }
        stopped = true
        timer?.invalidate()
        timer = nil
        let player = player, from = gain * level(), steps = max(1, Int(T.roundupSnippetFade * 30))
        Task { @MainActor in
            for i in stride(from: steps - 1, through: 0, by: -1) {
                player.setVolume(volume: from * Float(i) / Float(steps))
                try? await Task.sleep(for: .milliseconds(33))
            }
            Task.detached(priority: .utility) { player.stop() }
        }
    }

    #if DEBUG
    var report: String {
        let s = player.snapshot()
        return "song=\(song?.id ?? "-") from=\(from) status=\(s.status) gain=\(gain) level=\(level()) muted=\(muted)"
    }
    #endif

    private func swap() {
        guard let wanted = next else { return }
        next = nil
        song = wanted
        guard let wanted else {
            player.clear()
            aim()
            return
        }
        let chorusMs = starts[wanted.id]
        let startMs = chorusMs ?? (wanted.duration > 0 ? UInt64(Double(wanted.duration) * T.roundupSnippetAt * 1000) : 0)
        #if DEBUG
        from = chorusMs != nil ? "chorus \(startMs)" : "share \(startMs)"
        #endif
        let item = QueueItem(id: wanted.id, durationMs: wanted.duration > 0 ? UInt64(wanted.duration) * 1000 : nil)
        player.setQueue(items: [item], startIndex: 0, startMs: startMs, paused: paused)
        aim()
    }

    private func aim() {
        target = next != nil || muted || song == nil ? 0 : 1
        guard timer == nil, gain != target else { return apply() }
        let step = Float(1 / (T.roundupSnippetFade * 30))
        timer = Timer.scheduledTimer(withTimeInterval: 1.0 / 30, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.fade(step) }
        }
    }

    private func fade(_ step: Float) {
        gain = gain < target ? min(target, gain + step) : max(target, gain - step)
        apply()
        guard gain == target else { return }
        timer?.invalidate()
        timer = nil
        if next != nil && gain == 0 { swap() }
    }

    private func apply() {
        player.setVolume(volume: gain * level())
    }
}
