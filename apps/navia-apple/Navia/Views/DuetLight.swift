import SwiftUI

@MainActor @Observable final class DuetLight {
    var inks: DuetInks?
    var full: [Int]?
    var dock: [Int]?

    func voices(dock: Bool) -> [Int]? { dock ? self.dock : full }

    func show(_ voices: [Int]?, dock: Bool) {
        if dock { if self.dock != voices { self.dock = voices } } else if full != voices { full = voices }
    }
}

struct DuetInks: Equatable, Sendable {
    let hues: [Double]
    let singers: Int

    init?(palette: [RGBA], singers: Int) {
        guard !palette.isEmpty else { return nil }
        hues = palette.map { OKLCH.from($0).h }
        self.singers = max(1, singers)
    }

    func glow(_ voice: Int) -> RGBA { ink(voice).mixed(with: RGBA(1, 1, 1), amount: T.duetGlowTint) }

    func ink(_ voice: Int) -> RGBA {
        guard voice != LyricWord.everyVoice else {
            let all = (0..<singers).map(ink), n = Double(singers)
            return RGBA(all.map(\.r).reduce(0, +) / n, all.map(\.g).reduce(0, +) / n, all.map(\.b).reduce(0, +) / n)
        }
        let h = hues[voice % hues.count]
        return OKLCH.fit(l: T.duetInkL, c: T.duetInkC, h: h)
    }

    func side(_ voice: Int) -> Double { singers > 1 ? Double(voice) / Double(singers - 1) : 0 }
}

extension [LyricLine] {
    var singers: Int {
        1 + reduce(0) { most, line in line.words.reduce(most) { $1.voice == LyricWord.everyVoice ? $0 : Swift.max($0, $1.voice) } }
    }

    var isDuet: Bool {
        var first: Int?
        for line in self {
            for word in line.words where word.voice != LyricWord.everyVoice {
                guard let seen = first else { first = word.voice; continue }
                if word.voice != seen { return true }
            }
        }
        return false
    }

    func singing(_ lit: [Int], atMs ms: Int, singers: Int) -> [Int] {
        var voices = Set<Int>()
        for index in lit where indices.contains(index) {
            guard let word = self[index].words.last(where: { Int($0.startMs) <= ms }) else { continue }
            if word.voice == LyricWord.everyVoice { voices.formUnion(0..<singers) } else { voices.insert(word.voice) }
        }
        return voices.sorted()
    }
}

struct DuetLightFeed: ViewModifier {
    let light: DuetLight
    let dock: Bool
    let duet: Bool
    let singing: [Int]
    let singers: Int
    let cover: URL?

    private struct Source: Equatable { let cover: URL; let singers: Int }

    func body(content: Content) -> some View {
        content
            .onChange(of: singing, initial: true) { show(duet, $1) }
            .onChange(of: duet) { show($1, singing) }
            .task(id: duet ? cover.map { Source(cover: $0, singers: singers) } : nil) {
                guard duet else { return }
                guard let cover else { light.inks = nil; return }
                var palette = PlaylistTints.shared.cachedPalette(cover)
                if palette == nil { palette = await PlaylistTints.shared.readPalette(cover) }
                if !Task.isCancelled { light.inks = palette.flatMap { DuetInks(palette: $0, singers: singers) } }
            }
            .onDisappear { light.show(nil, dock: dock) }
    }

    private func show(_ duet: Bool, _ singing: [Int]) {
        light.show(duet ? singing.isEmpty ? light.voices(dock: dock) ?? [0] : singing : nil, dock: dock)
    }
}

struct DuetWash: View {
    let light: DuetLight
    var dock = false

    private struct Light: Equatable {
        struct Spot: Equatable { let x: Double; let color: RGBA }
        let stops: [Gradient.Stop]
        let spots: [Spot]
    }

    private var lit: Light? {
        guard let inks = light.inks, let voices = light.voices(dock: dock), !voices.isEmpty else { return nil }
        let all = 0..<inks.singers
        let stops = all.map { voice -> Gradient.Stop in
            let near = voices.min { abs(inks.side($0) - inks.side(voice)) < abs(inks.side($1) - inks.side(voice)) } ?? voice
            let color = voices.contains(voice) ? inks.ink(voice) : inks.ink(near).opacity(T.duetLightFar)
            return Gradient.Stop(color: color.color, location: inks.side(voice))
        }
        let spots = all.map { voice in
            Light.Spot(x: 1 - T.duetLightSpot.x + (2 * T.duetLightSpot.x - 1) * inks.side(voice), color: inks.ink(voice).opacity(voices.contains(voice) ? 1 : 0))
        }
        return Light(stops: stops, spots: spots)
    }

    var body: some View {
        let lit = lit
        let strength = dock ? T.duetLight * T.duetLightDockShare : T.duetLight
        ZStack {
            if let lit {
                GeometryReader { geo in
                    LinearGradient(stops: lit.stops, startPoint: .leading, endPoint: .trailing)
                        .blendMode(.softLight)
                        .opacity(strength * 2)
                        .overlay {
                            ForEach(lit.spots.indices, id: \.self) { i in
                                RadialGradient(colors: [lit.spots[i].color.opacity(lit.spots[i].color.a * strength).color, .clear],
                                               center: UnitPoint(x: lit.spots[i].x, y: T.duetLightSpot.y), startRadius: 0,
                                               endRadius: geo.size.width * T.duetLightReach)
                            }
                        }
                }
                .transition(.opacity)
            }
        }
        .animation(.easeInOut(duration: T.duetLightMove), value: lit)
        .allowsHitTesting(false)
    }
}
