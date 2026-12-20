import QuartzCore
import NaviaCoreFFI
import SwiftUI

/// lines blur and fade with distance from the current one; clicking a line seeks to it.
struct LyricsView: View {
    let shell: ShellModel
    var large = false
    /// The window's width in token pixels, which picks the large type size.
    var cssWidth: CGFloat = 0
    @State private var didJump = false
    /// interpolates between the player's reports, so the sweep moves at the display's rate.
    @State private var clock = LyricClock()
    @State private var tops = LyricTops()
    /// held while the window is resized, so the lines don't re-shape on every frame of the drag.
    @State private var heldFont: CGFloat?
    @State private var reflowing = false
    /// nil when the song credits no lyricist or composer.
    @State private var writers: String?
    /// how far every line starts back from its place, and a count that starts the move.
    @State private var glide = LyricGlide()
    @State private var rows = LyricRows()
    /// nil means the current row. A gap row folds or opens in the move's own update, because in the update that changed
    /// the current line every row's dimming animation would also carry the rows' new places.
    @State private var openGap: Int?

    @Environment(\.isSnapshot) private var isSnapshot
    private var player: any PlayerViewModel { shell.player }

    private var playingNow: Bool { Self.playing(shell) }

    private static func playing(_ shell: ShellModel) -> Bool { shell.player.isPlaying && !shell.player.isWaitingForServer && shell.windowShown }

    fileprivate func fontSize() -> CGFloat {
        heldFont ?? (large ? T.px(min(T.lyricExpandedMax, max(T.lyricExpandedMin, cssWidth * T.lyricExpandedShare))) : T.textSection)
    }

    /// room outside the large text column for the blur and glow; the scroll view and mask widen and the text is inset to
    /// match. the dock's side padding already gives this room.
    private var blurRoom: CGFloat { large ? T.px(T.lyricBlurRoom) : 0 }

    private var lineGap: CGFloat { large ? T.px(44) : T.px(20) }

    private var duetShown: Bool { shell.lyricEffects }

    /// as tall as its tallest bar while its gap is on; it folds to nothing otherwise.
    private var gapRowHeight: CGFloat { fontSize() * T.lyricGapHeight }

    /// `--lyric-peek` of the type size.
    private var peek: CGFloat { shell.lyricEffects ? fontSize() * T.lyricPeek : 0 }

    /// the current line scrolls to this far below the top; the line before it ends `lineGap` higher, so `peek` of it shows.
    private var lead: CGFloat { lineGap + peek }

    /// clear for `lyricTopClear` of the peek, full where the line before the current one ends.
    fileprivate func edgeFade(_ height: CGFloat) -> LinearGradient {
        let top = min(0.5, peek / max(1, height))
        return LinearGradient(stops: [.init(color: .clear, location: 0), .init(color: .clear, location: top * T.lyricTopClear),
                                      .init(color: .black, location: top), .init(color: .black, location: 0.88), .init(color: .clear, location: 1)],
                              startPoint: .top, endPoint: .bottom)
    }

    /// A unit point on a zero-height target lines up with the same point of the scroll view, so this is an exact distance.
    fileprivate func leadAnchor(_ height: CGFloat) -> UnitPoint { UnitPoint(x: 0, y: min(0.5, lead / max(1, height))) }

    var body: some View {
        lyricsBody
            .task(id: player.current?.id) {
            writers = player.current.flatMap { shell.writers(of: $0.id) }
            #if DEBUG
            VisualStats.writers = "\(player.current?.id ?? "-"): \(writers ?? "nil")"
            #endif
        }
    }

    @ViewBuilder private var lyricsBody: some View {
        #if DEBUG
        let _ = VisualStats.lyricsBodies += 1
        let _ = FrameCheck.count("lyricsBody")
        #endif
        #if DEBUG
        let lines = WordTimingCheck.lines(player.lyrics)
        #else
        let lines = player.lyrics
        #endif
        if lines.isEmpty && player.lyricsPending {
            // still being asked for: the space stays empty rather than saying there are none.
            Color.clear
        } else if lines.isEmpty {
            EmptyStateView(symbol: "quote.bubble", title: L("No lyrics for this song"), compact: true)
                .frame(maxHeight: .infinity, alignment: .top)
                .foregroundStyle(T.tOnArt.color)
        } else if !player.lyricsAreSynced(lines) {
            plainLyrics(lines)
        } else {
            let paceOn = shell.lyricPaceOn
            let lines = lines.withGaps(paced: paceOn)
            let directions = lyricLineDirections(texts: lines.map(\.text))
            let layer = shell.shownLyricLayer(in: lines.layers)
            let playing = playingNow
            let duet = duetShown && lines.isDuet
            let singers = duet ? lines.singers : 1
            let _ = clock.follow(player.playhead) { [shell] in Self.playing(shell) }
            GeometryReader { geo in
                ScrollViewReader { proxy in
                    PlayheadReader(playhead: player.playhead, key: { LyricMoment(lines, at: $0, paced: paceOn, playing: playingNow, singers: duet ? singers : nil) }) { position in
                        let ms = Int(position * 1000)
                        let shown = lines.shownIndex(atMs: ms, paced: paceOn)
                        let active = lines.focusIndex(shown: shown, atMs: ms)
                        let coLit = lines.coLit(focus: active, shown: shown, atMs: ms)
                        let activeStart = lines[active].start ?? 0
                        let end = lines.endMs(active)
                        let pause = lines.pauseSpan(active)
                        let inGap = pause != nil
                        let markerMs = pause.map { $0.to - $0.from } ?? 1
                        let paced = lines.paced(active, on: paceOn)
                        let span = paced ? max(1, lines.fillMs(active, until: end, paced: true)) : 1
                        let lineSpan = inGap ? markerMs : span
                        let sweeps = lines.sweeps(active, on: shell.lyricSweepOn)
                        let whole = !sweeps && !paced && !inGap
                        let parts = lines[active].parts(split: shell.backingVocalsLine)
                        let alone = parts.main.text.isEmpty && parts.backing != nil
                        let glowPart = alone ? parts.backing ?? parts.main : parts.main
                        let backingPart = alone ? nil : parts.backing
                        let timed = sweeps ? glowPart : nil
                        let holdFrom = paced ? activeStart + span : glowPart.words.last.map { Int($0.startMs) + Int(T.lyricHoldMin * 1000) }
                        let leave = lines.heldUntilMs(active) ?? min(end, lines.leaveMs(active, paced: paceOn) ?? end)
                        let hold: Range<Int>? = inGap ? nil : paced ? holdFrom.flatMap { leave - $0 >= Int(T.lyricHoldMin * 1000) ? $0..<leave : nil }
                                                                    : holdFrom.flatMap { $0 < leave ? $0..<leave : nil }
                        let waveFrom = hold == nil ? nil : timed?.words.last.map { Int($0.startMs) }
                        let wave = waveFrom.flatMap { from in leave > from ? from..<leave : nil }
                        let sung = timed.map { line in hold.map { line.filled(by: $0.upperBound - Int(T.lyricGlowFade * 1000)) } ?? line }
                        let sweep = paced ? max(0, min(1, Double(ms - activeStart) / Double(span))) : sung?.sungFraction(atMs: ms) ?? 1
                        let lineSweep = inGap ? max(0, min(1, Double(ms - activeStart) / Double(markerMs))) : sweep
                        let lineTiming = playing ? LyricTiming(clock: clock, start: activeStart, span: lineSpan, playing: true, line: sung, hold: hold, wave: wave, whole: whole)
                                                 : LyricTiming(start: activeStart, span: lineSpan, fixedProgress: lineSweep, line: sung, fixedMs: ms, hold: hold, wave: wave, whole: whole)
                        let backingTimed = sweeps ? backingPart : nil
                        let pacedParts = paced ? backingPart.map { lineTiming.split(main: parts.main.text, backing: $0.text, backingFirst: parts.backingFirst) } : nil
                        let timing = (pacedParts?.main ?? lineTiming).glowing(duet ? shell.duetLight.inks?.glow(glowPart.words.last?.voice ?? lines[active].voice) : nil)
                        let singing = duet ? lines.singing([active] + coLit, atMs: ms, singers: singers) : []
                        let backingTiming = pacedParts?.backing ?? backingPart.map { _ in
                            playing ? LyricTiming(clock: clock, start: activeStart, playing: true, line: backingTimed, whole: whole)
                                    : LyricTiming(start: activeStart, fixedProgress: backingTimed?.sungFraction(atMs: ms) ?? 1,
                                                  line: backingTimed, fixedMs: ms, whole: whole)
                        }
                        let coTimings = Dictionary(uniqueKeysWithValues: coLit.map { index in
                            let parts = lines[index].parts(split: shell.backingVocalsLine)
                            let alone = parts.main.text.isEmpty && parts.backing != nil
                            let sweeps = lines.sweeps(index, on: shell.lyricSweepOn)
                            let timed = sweeps ? (alone ? parts.backing ?? parts.main : parts.main) : nil
                            let backing = sweeps && !alone ? parts.backing : nil
                            let start = lines[index].start ?? 0
                            let timing = { (line: LyricLine?) in
                                playing ? LyricTiming(clock: clock, start: start, playing: true, line: line, whole: !sweeps)
                                        : LyricTiming(start: start, fixedProgress: line?.sungFraction(atMs: ms) ?? 1, line: line, fixedMs: ms, whole: !sweeps)
                            }
                            return (index, (main: timing(timed), backing: alone || parts.backing == nil ? nil : timing(backing)))
                        })
                        let lineRange = isSnapshot ? active..<min(active + 9, lines.count) : lines.startIndex..<lines.endIndex
                        let gapRows = shell.lyricEffects ? lines.gapRows() : []
                        let song = lines.reduce(into: Hasher()) { $0.combine($1.text); $0.combine($1.start); $0.combine($1.seconds) }.finalize()
                        Group {
                            if isSnapshot {
                                snapshotBody(lines, directions, lineRange, active: active, sweep: lineSweep, inGap: inGap)
                            } else {
                        ScrollView(.vertical) {
                            VStack(alignment: .leading, spacing: 0) {
                                let openGap = openGap ?? active
                                ForEach(lines.indices, id: \.self) { index in
                                    LyricLineView(line: lines[index].parts(split: shell.backingVocalsLine), distance: coLit.contains(index) ? 0 : LyricLineView.shown(abs(index - active)),
                                                  isActive: index == active || coLit.contains(index), showsBacking: index <= shown, gap: index == active && inGap,
                                                  gapRow: gapRows.contains(index) ? gapRowHeight : nil,
                                                  timing: index == active ? timing : coTimings[index]?.main,
                                                  backingTiming: index == active ? backingTiming : coTimings[index]?.backing, fontSize: fontSize(), blurByDistance: shell.lyricBlur && !reflowing,
                                                  effects: shell.lyricEffects, sweep: LyricLineView.sweeps(lines, index, sweep: shell.lyricSweepOn, pace: paceOn), still: !reflowing,
                                                  rtl: directions[index], second: lines[index].text(in: layer), index: index, rows: rows, glideRun: glide.trigger(index)) {
                                        if let start = lines[index].start { player.seek(to: Double(start) / 1000) }
                                    }
                                    .equatable()
                                    // the move's offset only places the row, without its own geometry every moving row redraws its text each frame.
                                    .geometryGroup()
                                    .frame(height: gapRows.contains(index) && index != openGap ? 0 : nil, alignment: .top)
                                    .transaction { $0.animation = nil }
                                    .padding(.bottom, gapRows.contains(index) && index != openGap ? 0 : lineGap)
                                    .keyframeAnimator(initialValue: CGFloat(0), trigger: glide.trigger(index)) { content, y in
                                        let _ = tops.offset[index] = y
                                        #if DEBUG
                                        let _ = RowCheck.note(index, "G", Double(y), rows.view(at: index)) { Double($0.offset) }
                                        #endif
                                        content.offset(y: LyricGlide.noted(y, index == active ? "lyricActive" : index == active + 3 ? "lyricBelow3" : nil, row: index, near: abs(index - active) <= 2))
                                    } keyframes: { _ in
                                        glide.track(index: index, delay: index > active ? Double(min(index - active, T.lyricStaggerLines)) * T.lyricStagger : 0)
                                    }
                                    // outside the move's offset, so they're the line's own place. the anchor id has its own type, since a bare index
                                    // would match the ForEach row and `scrollTo` would take the row.
                                    .background(alignment: .top) { Color.clear.frame(height: 0).id(LyricAnchor(index: index)) }
                                    .onGeometryChange(for: CGFloat.self, of: { $0.frame(in: .named(LyricTops.space)).minY }) { [tops] top in
                                        tops.at[index] = top
                                        LyricGlide.notedTop(top, row: index)
                                    }
                                }
                                writtenBy
                                    .keyframeAnimator(initialValue: CGFloat(0), trigger: glide.trigger(lines.count)) { content, y in
                                        let _ = tops.offset[lines.count] = y
                                        content.offset(y: y)
                                    } keyframes: { _ in
                                        glide.track(index: lines.count, delay: Double(min(max(lines.count - active, 0), T.lyricStaggerLines)) * T.lyricStagger)
                                    }
                                    .onGeometryChange(for: CGFloat.self, of: { $0.frame(in: .named(LyricTops.space)).minY }) { [tops] top in tops.at[lines.count] = top }
                            }
                            .id(song)
                            .coordinateSpace(.named(LyricTops.space))
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.top, lead)
                            .padding(.horizontal, large ? blurRoom : T.px(32))
                            .padding(.bottom, max(geo.size.width * (large ? 0.70 : 0.62), geo.size.height - lead))
                        }
                        .scrollIndicators(.never)
                        .scrollClipDisabled()
                        .contentShape(Rectangle())
                            }
                        }
                        .mask { edgeFade(geo.size.height).padding(.horizontal, -fontSize() * T.lyricGapGlowRoom) }
                        .padding(.horizontal, -blurRoom) // outside the mask, so the mask gets the wider frame too.
                        .modifier(DuetLightFeed(light: shell.duetLight, dock: !large, duet: duet, singing: singing, singers: singers, cover: player.current?.artworkURL))
                        .onChange(of: playing, initial: true) { _, now in clock.report(player.playhead.seconds, playing: now) }
                        .onChange(of: active) { old, line in
                            #if DEBUG
                            MotionCheck.note("switch", Double(line))
                            FrameCheck.count("switch")
                            #endif
                            if CACurrentMediaTime() - shell.shownAt < 0.5 {
                                #if DEBUG
                                VisualStats.lyricJumps += 1
                                #endif
                                withTransaction(Transaction(animation: nil)) { openGap = line }
                                proxy.scrollTo(LyricAnchor(index: line), anchor: leadAnchor(geo.size.height))
                                return
                            }
                            #if DEBUG
                            VisualStats.lyricGlides += 1
                            #endif
                            var jump = Transaction(animation: nil)
                            jump.disablesAnimations = true
                            withTransaction(jump) {
                                openGap = line
                                if !Motion.isReduced, let from = tops.at[old], let to = tops.at[line], from != to {
                                    let fold = gapRowHeight + lineGap
                                    var changes: [(after: Int, by: CGFloat)] = []
                                    if gapRows.contains(old) { changes.append((old, -((tops.at[old + 1]).map { $0 - (tops.at[old] ?? $0) } ?? fold))) }
                                    if gapRows.contains(line) { changes.append((line, fold)) }
                                    let drawn = rows.drawn()
                                    let layered = drawn.filter { $0.key != line && !coLit.contains($0.key) || LyricLineView.sweeps(lines, $0.key, sweep: shell.lyricSweepOn, pace: paceOn) }
                                    var carry = tops.offset
                                    for (index, view) in drawn { carry[index] = view.offset }
                                    var next = LyricGlide(count: glide.count + 1, shift: to - from, current: line, changes: changes, plain: !shell.lyricEffects, carry: carry,
                                                          runs: glide.runs)
                                    next.take(rows: lines.count, tops: tops.at, view: geo.size.height, lead: lead, reach: fontSize() * T.lyricGapGlowRoom, skip: (RowCheck.dual ? [] : Set(layered.keys)).union(gapRows.subtracting([line])))
                                    glide = next
                                    for (index, view) in layered {
                                        view.glide(from: next.start(index), delay: index > line ? Double(min(index - line, T.lyricStaggerLines)) * T.lyricStagger : 0, plain: next.plain)
                                    }
                                }
                                proxy.scrollTo(LyricAnchor(index: line), anchor: leadAnchor(geo.size.height))
                            }
                        }
                        .onChange(of: song) { DispatchQueue.main.async { settle(proxy, active, geo.size.height) } }
                        .onChange(of: layer) { DispatchQueue.main.async { settle(proxy, active, geo.size.height) } }
                        .onChange(of: geo.size) { old, new in
                            guard shell.liveResizing else { settle(proxy, active, geo.size.height); return }
                            if old.width != new.width && !reflowing { reflowing = true }
                            if let top = tops.at[active], abs(top - (tops.settled ?? top)) > T.lyricResizeDrift { settle(proxy, active, geo.size.height) }
                        }
                        .onChange(of: shell.liveResizing) { _, resizing in
                            heldFont = nil
                            if !resizing { reflowing = false }
                            if resizing { heldFont = fontSize() } else { DispatchQueue.main.async { settle(proxy, active, geo.size.height) } }
                        }
                        .onAppear {
                            guard !didJump else { return }
                            didJump = true
                            proxy.scrollTo(LyricAnchor(index: active), anchor: leadAnchor(geo.size.height)) // jumps into place when the view opens, then glides between lines.
                        }
                    }
                }
            }
        }
    }
}

extension LyricsView {
    /// smaller and dimmer after the last line.
    @ViewBuilder var writtenBy: some View {
        if let writers {
            Text("\(Text(L("Written By:")).fontWeight(T.lyricWeight)) \(writers)")
                .font(.navia(fontSize() * T.lyricsCreditScale))
                .foregroundStyle(T.tOnArt.color)
                .opacity(T.lyricsCreditOpacity)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

extension LyricsView {
    /// after the lines re-wrapped for a new window size.
    func settle(_ proxy: ScrollViewProxy, _ active: Int, _ height: CGFloat) {
        tops.settled = tops.at[active]
        var still = Transaction(animation: nil)
        still.disablesAnimations = true
        withTransaction(still) { proxy.scrollTo(LyricAnchor(index: active), anchor: leadAnchor(height)) }
    }
}

private struct LyricAnchor: Hashable { let index: Int }

/// every line starts `shift` below its place and springs into it (`--lyric-bounce`).
private struct LyricGlide {
    var count = 0
    var shift: CGFloat = 0
    var current = 0
    /// every row after `after` moved by `by` in the layout.
    var changes: [(after: Int, by: CGFloat)] = []
    /// lyric effects off: every line moves together in a plain ease.
    var plain = false
    /// A new move starts from where the previous one got to, so a running move carries on.
    var carry: [Int: CGFloat] = [:]
    var runs: [Int: Int] = [:]

    func trigger(_ index: Int) -> Int { runs[index] ?? 0 }

    mutating func take(rows: Int, tops: [Int: CGFloat], view: CGFloat, lead: CGFloat, reach: CGFloat, skip: Set<Int> = []) {
        func moved(_ row: Int) -> CGFloat { changes.reduce(0) { $0 + (row > $1.after ? $1.by : 0) } }
        guard let anchor = tops[current] else { (0...rows).forEach { runs[$0] = count }; return }
        let damping = 1 - (plain ? 0 : T.lyricBounce)
        let overshoot = damping < 1 ? exp(-damping * .pi / (1 - damping * damping).squareRoot()) : 0
        let top = anchor + moved(current) - lead
        for index in 0...rows where !skip.contains(index) {
            guard let at = tops[index] else { if index < rows { runs[index] = count }; continue }
            let start = self.start(index)
            let room = abs(start) * overshoot + reach + ((tops[index + 1] ?? at + view) - at)
            let y = at + moved(index) - top
            if y + max(0, start) + room > 0 && y + min(0, start) - room < view { runs[index] = count }
        }
        #if DEBUG
        for (_, run) in runs where run == count { FrameCheck.count("glideRow") }
        #endif
    }

    /// the scroll's move, less what the layout already moved the row.
    func start(_ index: Int) -> CGFloat {
        func moved(_ row: Int) -> CGFloat { changes.reduce(0) { $0 + (row > $1.after ? $1.by : 0) } }
        return shift + moved(current) - moved(index) + (carry[index] ?? 0)
    }

    func track(index: Int, delay: Double) -> KeyframeTrack<CGFloat, CGFloat, some KeyframeTrackContent<CGFloat>> {
        let shift = start(index)
        return KeyframeTrack {
            MoveKeyframe(shift)
            // never zero long: the spring takes its starting speed from this hold, and 0/0 sends the line off screen.
            LinearKeyframe(shift, duration: plain ? T.lyricMoveDelayMin : max(delay, T.lyricMoveDelayMin))
            // given time to really come to rest so it lands exactly on the line; cut at `lyricMove` it stopped short.
            SpringKeyframe(0, duration: T.lyricMoveSettle, spring: Spring(duration: T.lyricMove, bounce: plain ? 0 : T.lyricBounce))
            LinearKeyframe(0, duration: T.lyricMoveDelayMin)
        }
    }
    /// check runs: each frame's offset of the current line and one lower down (`motionSample`).
    static func noted(_ y: CGFloat, _ key: String?, row: Int, near: Bool) -> CGFloat {
        #if DEBUG
        if let key { MotionCheck.note(key, y) }
        if near { MotionCheck.note("offset\(row)", y) }
        #endif
        return y
    }
    /// check runs: each line's place in the column as the layout changes.
    static func notedTop(_ top: CGFloat, row: Int) {
        #if DEBUG
        MotionCheck.note("top\(row)", top)
        #endif
    }
}

/// not observed: read only when the current line changes.
@MainActor private final class LyricTops {
    static let space = "lyricsColumn"
    var at: [Int: CGFloat] = [:]
    var offset: [Int: CGFloat] = [:]
    var settled: CGFloat?
}

private extension LyricsView {
    /// Offscreen check images can't draw a scroll view, so they show the current line and those after it.
    func snapshotBody(_ lines: [LyricLine], _ directions: [Bool], _ range: Range<Int>, active: Int, sweep: Double, inGap: Bool) -> some View {
        VStack(alignment: .leading, spacing: lineGap) {
            ForEach(range, id: \.self) { index in
                LyricLineView(line: lines[index].parts(split: shell.backingVocalsLine), distance: abs(index - active), isActive: index == active,
                              showsBacking: index <= active, gap: index == active && inGap,
                              timing: index == active ? .fixed(sweep) : nil, backingTiming: index == active ? .fixed(sweep) : nil, fontSize: fontSize(), blurByDistance: shell.lyricBlur,
                              effects: shell.lyricEffects, sweep: lines.sweeps(index, on: shell.lyricSweepOn) || lines.paced(index, on: shell.lyricPaceOn), rtl: directions[index],
                              second: lines[index].text(in: shell.shownLyricLayer(in: lines.layers)), action: {})
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, lead)
        .padding(.horizontal, large ? blurRoom : T.px(32))
    }

    /// Unsynced lyrics as plain text, with no blur, highlight or seeking.
    func plainLyrics(_ lines: [LyricLine]) -> some View {
        GeometryReader { geo in
            ScrollView(.vertical) {
                VStack(alignment: .leading, spacing: large ? T.px(T.lyricPlainGap) : T.px(10)) {
                    let directions = lyricLineDirections(texts: lines.map(\.text))
                    let layer = shell.shownLyricLayer(in: lines.layers)
                    let size = large ? fontSize() * T.lyricPlainScale : fontSize()
                    ForEach(lines.indices, id: \.self) { index in
                        VStack(alignment: directions[index] ? .trailing : .leading, spacing: 0) {
                            Text(lines[index].text).font(.navia(size, T.lyricPlainWeight)).foregroundStyle(T.tOnArt.color).opacity(T.lyricPlain)
                            if let second = lines[index].text(in: layer) {
                                Text(verbatim: second).font(.navia(size * T.lyricSecondScale, T.lyricSecondWeight)).foregroundStyle(T.tOnArt.color)
                                    .opacity(T.lyricPlain * T.lyricSecondInk)
                                    .padding(.top, T.lyricSecondGap)
                                    .transition(.opacity)
                            }
                        }
                        .multilineTextAlignment(directions[index] ? .trailing : .leading)
                        .frame(maxWidth: .infinity, alignment: directions[index] ? .trailing : .leading)
                    }
                    writtenBy
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, lead)
                .padding(.horizontal, large ? blurRoom : T.px(32))
                .padding(.bottom, T.px(40))
            }
            .scrollIndicators(.never)
            .mask(edgeFade(geo.size.height))
            .padding(.horizontal, -blurRoom)
        }
    }
}

/// Playback position between the player's reports, which come a few times a second. The sweep reads this every
/// display frame so it moves smoothly.
@MainActor final class LyricClock {
    private var anchor: Double = 0
    private var anchorTime: CFTimeInterval = 0
    private var playing = false
    /// each report re-times them.
    private let followers = NSHashTable<LyricLayerView>.weakObjects()

    func follow(_ view: LyricLayerView) { followers.add(view) }

    private var watch: PlayheadWatch?
    private weak var watched: Playhead?

    func follow(_ playhead: Playhead, playing: @escaping () -> Bool) {
        guard watched !== playhead else { return }
        watched = playhead
        watch = playhead.watch { [weak self] in self?.report($0, playing: playing()) }
    }
    func unfollow(_ view: LyricLayerView) { followers.remove(view) }

    func report(_ position: Double, playing: Bool) {
        #if DEBUG
        FrameCheck.count("report")
        #endif
        let now = CACurrentMediaTime()
        let predicted = estimate(at: now)
        // Reports jitter a little against the clock. Blend small differences so the sweep never steps back, but take
        // seeks and track changes at once.
        if playing, self.playing, abs(position - predicted) < 0.25 {
            anchor = predicted + (position - predicted) * 0.3
        } else {
            anchor = position
        }
        anchorTime = now
        self.playing = playing
        for view in followers.allObjects { view.sync() }
    }

    /// Never runs more than 0.75 s past the last report, so a stalled player can't run the sweep ahead.
    func estimate(at now: CFTimeInterval = CACurrentMediaTime()) -> Double {
        playing ? anchor + min(max(0, now - anchorTime), 0.75) : anchor
    }
}

private struct LyricMoment: Equatable {
    var shown = 0, active = 0
    var coLit: [Int] = []
    var singing: [Int] = []
    var pausedMs: Int?

    init(_ lines: [LyricLine], at seconds: Double, paced: Bool, playing: Bool, singers: Int?) {
        let ms = Int(seconds * 1000)
        guard playing else { pausedMs = ms; return }
        shown = lines.shownIndex(atMs: ms, paced: paced)
        active = lines.focusIndex(shown: shown, atMs: ms)
        coLit = lines.coLit(focus: active, shown: shown, atMs: ms)
        if let singers { singing = lines.singing([active] + coLit, atMs: ms, singers: singers) }
    }
}

/// from the clock, or a fixed value for check images.
struct LyricTiming: Equatable {
    var clock: LyricClock?
    var start = 0
    var span = 1
    var playing = false
    var fixedProgress: Double? = nil
    /// The line, when it has word timing to follow instead of the span.
    var line: LyricLine? = nil
    /// ms, while paused.
    var fixedMs: Int? = nil
    /// ms of the song.
    var hold: Range<Int>? = nil
    /// ms of the song: the held last word's letters roll from its start until the line is left.
    var wave: Range<Int>? = nil
    /// lit whole, with no rising words.
    var whole = false
    var glow: RGBA? = nil

    /// A part of the line filled after another, as its own timing; only the part sung `last` keeps the held-word glow.
    func part(_ from: Double, _ to: Double, last: Bool) -> LyricTiming {
        var part = self
        part.start = start + Int(from * Double(span))
        part.span = max(1, Int((to - from) * Double(span)))
        part.fixedProgress = fixedProgress.map { max(0, min(1, ($0 - from) / max(0.0001, to - from))) }
        if !last { part.hold = nil; part.wave = nil }
        return part
    }

    func split(main: String, backing: String, backingFirst: Bool) -> (main: LyricTiming, backing: LyricTiming) {
        let mainCount = Double(max(1, main.count)), backingCount = Double(max(1, backing.count))
        let split = backingFirst ? backingCount / (mainCount + backingCount) : mainCount / (mainCount + backingCount)
        let first = part(0, split, last: false), second = part(split, 1, last: true)
        return backingFirst ? (second, first) : (first, second)
    }

    /// ms.
    func nowMs() -> Double { Double(fixedMs ?? Int((clock?.estimate() ?? 0) * 1000)) }

    /// 0 to 1, fading over `lyricGlowFade`; `at` is in ms.
    func holdStrength(at time: Double? = nil) -> Double {
        guard let hold else { return 0 }
        let ms = time ?? nowMs()
        let fade = T.lyricGlowFade * 1000
        return max(0, min(1, (ms - Double(hold.lowerBound)) / fade, (Double(hold.upperBound) - ms) / fade))
    }

    static func fixed(_ progress: Double) -> LyricTiming { LyricTiming(fixedProgress: progress) }

    func glowing(_ color: RGBA?) -> LyricTiming {
        var timing = self
        timing.glow = color
        return timing
    }

    private nonisolated static func sameGlow(_ a: RGBA?, _ b: RGBA?) -> Bool {
        switch (a, b) {
        case (nil, nil): true
        case let (a?, b?): a.r == b.r && a.g == b.g && a.b == b.b && a.a == b.a
        default: false
        }
    }

    /// each letter of the text's last word raised as a share of the type size while it rolls; empty when it doesn't.
    func waves(in text: String, at time: Double? = nil) -> [Double] {
        guard let wave, !Motion.isReduced, !whole else { return [] }
        let since = ((time ?? nowMs()) - Double(wave.lowerBound)) / 1000
        return (0..<LyricWave.letters(in: text)).map { LyricWave.rise(letter: $0, at: since, held: Double(wave.count) / 1000) }
    }

    func words(in text: String) -> [LyricWordSpan] {
        if let line {
            let utf8 = line.text.utf8
            func chars(_ offset: UInt32) -> Int? {
                String.Index(utf8.index(utf8.startIndex, offsetBy: min(Int(offset), utf8.count)), within: line.text)
                    .map { line.text.distance(from: line.text.startIndex, to: $0) }
            }
            return line.words.compactMap { word in
                guard let from = chars(word.start), let to = chars(word.end), from < to else { return nil }
                return LyricWordSpan(chars: from..<to, startMs: Double(word.startMs))
            }
        }
        var words: [LyricWordSpan] = [], from: Int?
        for (index, character) in text.enumerated() {
            if character.isWhitespace {
                if let start = from { words.append(LyricWordSpan(chars: start..<index, startMs: nil)) }
                from = nil
            } else if from == nil {
                from = index
            }
        }
        if let start = from { words.append(LyricWordSpan(chars: start..<text.count, startMs: nil)) }
        return words
    }

    /// 0 to 1, nil before it starts; `at` is in ms. A word rises whole over `lyricWordLiftTime` however long it's sung,
    /// starting as the glow ahead of the fill reaches it, and stays up. `count` is the text's length in characters.
    func rise(of word: LyricWordSpan, count: Int, at time: Double? = nil) -> Double? {
        let since: Double
        if let start = word.startMs {
            since = (time ?? nowMs()) - start
        } else {
            // before the line starts the time to go counts too, so nothing rises early.
            let early = min(0, (time ?? nowMs()) - Double(start))
            since = early + (progress(at: time) - Double(word.chars.lowerBound) / Double(max(1, count))) * Double(span)
        }
        let ms = since + T.lyricWordLiftLead * 1000
        return ms > 0 ? T.lyricWordLiftCurve.value(at: min(1, ms / (T.lyricWordLiftTime * 1000))) : nil
    }

    func wordLifts(in text: String) -> [LyricWordLift] {
        guard !Motion.isReduced, !whole else { return [] }
        let count = text.count
        return words(in: text).compactMap { word in rise(of: word, count: count).map { LyricWordLift(chars: word.chars, rise: $0) } }
    }

    /// 0 to 1; `at` is in ms of the song.
    func progress(at time: Double? = nil) -> Double {
        if whole { return 1 }
        if time == nil, let fixedProgress { return fixedProgress }
        guard let ms = time ?? clock.map({ $0.estimate() * 1000 }) else { return 0 }
        if let line, let sung = line.sungFraction(atMs: Int(ms)) { return sung }
        return max(0, min(1, (ms - Double(start)) / Double(span)))
    }

    nonisolated static func == (a: Self, b: Self) -> Bool {
        a.clock === b.clock && a.start == b.start && a.span == b.span && a.playing == b.playing && a.fixedProgress == b.fixedProgress && a.line == b.line
            && a.fixedMs == b.fixedMs && a.hold == b.hold && a.wave == b.wave && a.whole == b.whole && sameGlow(a.glow, b.glow)
    }
}

/// Draws a lyric line, and on the current line the sweep. The sweep fills wrapped text one visual line at a time,
/// in reading order.
struct LyricSweepRenderer: TextRenderer, Animatable {
    var progress: Double
    var active: Bool
    var timed = false
    var lifts: [LyricWordLift] = []
    /// whole device pixels; 0 under Reduce Motion.
    var lift: CGFloat = 0
    /// in points.
    var pixel: CGFloat = 1
    /// 0 to 1.
    var hold: Double = 0
    /// counted from the end of the text.
    var lastWord = 0
    /// trailing spaces after the last word, in glyphs.
    var trailing = 0
    /// points each letter of the last word rolls up (`LyricTiming.waves`), in text order.
    var wave: [CGFloat] = []
    /// the whole line, or only the held word's glow (the layer-drawn fill's glow image).
    var part = Part.all
    var drawn: ((Int) -> Bool)? = nil
    var text = ""
    var rtl = false
    var glow: RGBA? = nil

    enum Part { case all, glow }

    var animatableData: Double {
        get { progress }
        set { progress = newValue }
    }

    /// the context puts glyphs on whole device pixels, so a word between two pixels is drawn on both, weighted, in a
    /// layer where the two add up: it moves smoothly and rests sharp. `box` says which character each glyph is, `total`
    /// is the text's characters before its trailing spaces, where the rolling letters end.
    private func draw(_ line: Text.Layout.Line, box: LyricFillLine, total: Int, in context: GraphicsContext) {
        guard lift > 0 && !lifts.isEmpty || !wave.isEmpty || drawn != nil else { context.draw(line); return }
        var glyph = 0
        var raised: [(slice: Text.Layout.RunSlice, pixels: CGFloat)] = []
        let rolling = total - wave.count
        for run in line {
            for slice in run {
                let char = box.chars[min(glyph, box.chars.count - 1)]
                glyph += 1
                if let drawn, !drawn(char) { continue }
                let roll = char >= rolling && char < total ? wave[char - rolling] : 0
                raised.append((slice, (lift * (lifts.first { $0.chars.contains(char) }?.rise ?? 0) + roll) / pixel))
            }
        }
        func pass(_ target: GraphicsContext, upper: Bool) {
            for (slice, pixels) in raised {
                let whole = pixels.rounded(.down), part = pixels - whole
                if upper && part == 0 { continue }
                var glyph = target
                glyph.opacity = target.opacity * (upper ? part : 1 - part)
                let up = whole + (upper ? 1 : 0)
                if up != 0 { glyph.translateBy(x: 0, y: -(up + Self.pixelNudge) * pixel) }
                glyph.draw(slice)
            }
        }
        guard raised.contains(where: { $0.pixels != $0.pixels.rounded(.down) }) else { pass(context, upper: false); return }
        context.drawLayer { layer in
            pass(layer, upper: false)
            var added = layer
            added.blendMode = .plusLighter
            pass(added, upper: true)
        }
    }

    /// shared by the renderer and the layer-drawn fill, so both lay it out the same.
    static func text(_ text: String, size: CGFloat) -> Text {
        Text(verbatim: text).font(.navia(size, T.lyricWeight)).tracking(-0.01 * size).foregroundStyle(T.tOnArt.color)
    }

    /// a hair added to pixel edges, so rounding error can't leave a glyph one pixel short.
    private static let pixelNudge: CGFloat = 0.01

    func draw(layout: Text.Layout, in context: inout GraphicsContext) {
        #if DEBUG
        let active = active, shown = progress
        MainActor.assumeIsolated {
            FrameCheck.count(active ? "drawActive" : "drawOther")
            if active { FrameCheck.value("shown", shown) }
        }
        #endif
        let boxes = LyricFillLine.lines(of: layout, text: text, rtl: rtl)
        guard active else {
            for (line, box) in zip(layout, boxes) {
                if drawn == nil { context.draw(line) } else { draw(line, box: box, total: .max, in: context) }
            }
            return
        }
        let total = boxes.reduce(0) { $0 + $1.count }
        // where the last word ends, past any trailing spaces, as the glow counts it.
        let lettered = text.count - trailing
        let lastWordChars = lettered - lastWord..<lettered
        var filled = progress * Double(max(1, total))
        let at = LyricFillLine.position(progress, in: text)
        for (line, box) in zip(layout, boxes) {
            let reached = max(0, min(Double(box.count), filled))
            let fraction = box.count == 0 ? 1 : reached / Double(box.count)
            filled -= Double(box.count)
            let bounds = box.bounds, band = box.band
            if part == .all {
                var base = context
                base.opacity = T.lyricUnsung.a
                draw(line, box: box, total: lettered, in: base)
            }
            guard timed ? box.runs.indices.contains(where: { at > Double(box.chars(of: $0).lowerBound) }) : fraction > 0 else { continue }
            // the word is drawn into its own layer and only that layer's shadow shows, so the halo follows the letters.
            let word = box.glyphs.indices.filter { lastWordChars.contains(box.chars[$0]) }.reduce(CGRect.null) { $0.union(box.glyphs[$1]) }
            if hold > 0, lastWord > 0, !word.isNull {
                let area = word.insetBy(dx: 0, dy: -bounds.height * 0.5)
                for halo in T.lyricGlow {
                    var glow = context
                    glow.opacity = hold
                    glow.addFilter(.shadow(color: (self.glow?.opacity(halo.color.a) ?? halo.color).color, radius: bounds.height * halo.radius, options: .shadowOnly))
                    glow.drawLayer { layer in
                        layer.clip(to: Path(area))
                        draw(line, box: box, total: lettered, in: layer)
                    }
                }
            }
            guard part == .all else { continue }
            let estimated = box.edge(reached: reached)
            let fronts = timed ? box.runs.indices.map { (region: box.region($0), edge: box.timedEdge($0, at: at), soft: box.timedSoft, rtl: box.runs[$0].rtl) }
                               : [(region: -CGFloat.infinity...CGFloat.infinity, edge: estimated.edge, soft: estimated.soft, rtl: box.rtl)]
            var lit = context
            lit.clipToLayer { mask in
                for front in fronts {
                    let (edge, soft, rtl) = (front.edge, front.soft, front.rtl)
                    let room = CGRect(x: max(band.minX, front.region.lowerBound), y: band.minY, width: min(band.maxX, front.region.upperBound) - max(band.minX, front.region.lowerBound), height: band.height)
                    let full = rtl ? CGRect(x: edge, y: band.minY, width: band.maxX - edge, height: band.height)
                                   : CGRect(x: band.minX, y: band.minY, width: edge - band.minX, height: band.height)
                    mask.fill(Path(full.intersection(room)), with: .color(.black))
                    let fade = CGRect(x: rtl ? edge - soft : edge, y: band.minY, width: soft, height: band.height)
                    mask.fill(Path(fade.intersection(room)), with: .linearGradient(Gradient(colors: [.black, .clear]),
                                                                                   startPoint: CGPoint(x: edge, y: 0),
                                                                                   endPoint: CGPoint(x: rtl ? edge - soft : edge + soft, y: 0)))
                }
            }
            draw(line, box: box, total: lettered, in: lit)
        }
    }
}

struct LyricFillLine: Equatable {
    var bounds: CGRect
    var rtl: Bool
    var glyphs: [CGRect]
    var chars: [Int]
    var runs: [LyricFillRun]

    var count: Int { glyphs.count }
    /// generous vertical room so ascenders, descenders and accents aren't clipped.
    var band: CGRect { bounds.insetBy(dx: -bounds.height, dy: -bounds.height * 0.5) }
    var timedSoft: CGFloat { max(1, bounds.height * T.lyricWordSoftEdge) }

    static func lines(of layout: Text.Layout, text: String, rtl: Bool) -> [LyricFillLine] {
        // the layout counts UTF-16 code units, the timing and the renderer count `Character`s.
        var character = [Int](repeating: 0, count: text.utf16.count + 1)
        var unit = 0
        for (k, c) in text.enumerated() {
            for j in unit..<unit + c.utf16.count { character[j] = k }
            unit += c.utf16.count
        }
        character[unit] = text.count
        return layout.map { line in
            var glyphs: [CGRect] = [], chars: [Int] = [], runs: [LyricFillRun] = []
            for run in line {
                let from = glyphs.count, runRtl = run.layoutDirection == .rightToLeft
                for i in run.indices {
                    glyphs.append(run[i].typographicBounds.rect)
                    chars.append(run[i].characterIndices.first.map { character[max(0, min(offset($0), character.count - 1))] } ?? chars.last ?? 0)
                }
                if let last = runs.last, last.rtl == runRtl { runs[runs.count - 1].glyphs = last.glyphs.lowerBound..<glyphs.count }
                else if glyphs.count > from { runs.append(LyricFillRun(rtl: runRtl, glyphs: from..<glyphs.count)) }
            }
            return LyricFillLine(bounds: line.typographicBounds.rect, rtl: rtl, glyphs: glyphs, chars: chars, runs: runs)
        }
    }

    private static func offset(_ index: Text.Layout.CharacterIndex) -> Int { unsafeBitCast(index, to: Int.self) }

    static func position(_ progress: Double, in text: String) -> Double {
        var scalarChar: [Int] = []
        for (k, c) in text.enumerated() { scalarChar += Array(repeating: k, count: c.unicodeScalars.count) }
        scalarChar.append(text.count)
        let at = max(0, min(1, progress)) * Double(scalarChar.count - 1)
        let s = min(Int(at), scalarChar.count - 1)
        return Double(scalarChar[s]) + (at - Double(s)) * Double((s + 1 < scalarChar.count ? scalarChar[s + 1] : scalarChar[s]) - scalarChar[s])
    }

    func chars(of run: Int) -> Range<Int> {
        let found = chars[runs[run].glyphs]
        return (found.min() ?? 0)..<((found.max() ?? -1) + 1)
    }

    private func extent(of run: Int) -> (CGFloat, CGFloat) {
        runs[run].glyphs.reduce((CGFloat.infinity, -CGFloat.infinity)) { (min($0.0, glyphs[$1].minX), max($0.1, glyphs[$1].maxX)) }
    }

    func region(_ run: Int) -> ClosedRange<CGFloat> {
        let low = run == 0 ? -CGFloat.infinity : (extent(of: run - 1).1 + extent(of: run).0) / 2
        let high = run == runs.count - 1 ? CGFloat.infinity : (extent(of: run).1 + extent(of: run + 1).0) / 2
        return low...max(low, high)
    }

    func timedEdge(_ run: Int, at: Double) -> CGFloat {
        let r = runs[run], (low, high) = extent(of: run), range = chars(of: run), soft = timedSoft
        if at <= Double(range.lowerBound) { return r.rtl ? high + soft : low - soft }
        if at >= Double(range.upperBound) { return r.rtl ? low - soft : high + soft }
        let char = Int(at.rounded(.down))
        guard let g = r.glyphs.filter({ chars[$0] <= char }).max(by: { (chars[$0], glyphs[$0].width) < (chars[$1], glyphs[$1].width) }) else { return r.rtl ? high + soft : low - soft }
        let next = r.glyphs.map { chars[$0] }.filter { $0 > chars[g] }.min() ?? range.upperBound
        let part = (at - Double(chars[g])) / Double(max(1, next - chars[g]))
        let box = glyphs[g]
        return r.rtl ? box.maxX - part * box.width : box.minX + part * box.width
    }

    func edge(reached: Double) -> (edge: CGFloat, soft: CGFloat) {
        let fraction = count == 0 ? 1 : reached / Double(count)
        let edge = fraction >= 1 ? (rtl ? band.minX : band.maxX)
            : rtl ? bounds.maxX - fraction * bounds.width : bounds.minX + fraction * bounds.width
        return (edge, max(1, bounds.width * 0.14))
    }
}

struct LyricFillRun: Equatable {
    var rtl: Bool
    var glyphs: Range<Int>
}

nonisolated struct LyricParts: Equatable, Sendable {
    var main: LyricLine
    var backing: LyricLine?
    /// true when the backing line starts before the main one, so it's sung first.
    var backingFirst = false
}

extension LyricLine {
    /// unsplit (backing line switch off), the line exactly as written.
    func parts(split: Bool) -> LyricParts { split ? parts : LyricParts(main: self, backing: nil) }

    var parts: LyricParts {
        guard text.contains("("), let p = lyricParts(line: row) else { return LyricParts(main: self, backing: nil) }
        return LyricParts(main: LyricLine(row: p.main), backing: LyricLine(row: p.backing), backingFirst: p.backingFirst)
    }
}

extension LyricLine {
    /// the same line with its word timing cut to end by `ms` (song ms), so its fill is complete then.
    func filled(by ms: Int) -> LyricLine {
        var line = LyricLine(row: lyricFilledBy(line: row, ms: UInt32(max(0, ms))))
        line.layers = layers
        line.seconds = seconds
        return line
    }
}

/// the core's timing rules for one set of lines, made again only when the lines change.
@MainActor private enum LyricTimelines {
    static var last: (lines: [LyricLine], timeline: LyricTimeline)?
    static let pace = LyricPaceRow(fillCharsPerS: Float(T.lyricFillPace), lineMaxS: Float(T.lyricLineMax), moveLeadS: Float(T.lyricMoveLead),
                                   overlapMinS: Float(T.lyricOverlapMin), gapMinS: Float(T.lyricGapMin))

    static func of(_ lines: [LyricLine]) -> LyricTimeline {
        if let last, last.lines == lines { return last.timeline }
        let timeline = LyricTimeline(lines: lines.map(\.row), pace: pace)
        last = (lines, timeline)
        return timeline
    }
}

extension [LyricLine] {
    private var timeline: LyricTimeline { LyricTimelines.of(self) }

    func sweeps(_ index: Int, on: Bool) -> Bool { on && indices.contains(index) && !self[index].words.isEmpty }

    /// Where line `index` gives way: the next line's start, or a few seconds on for the last.
    func endMs(_ index: Int) -> Int {
        let start = self[index].start ?? 0
        return index + 1 < count ? (self[index + 1].start ?? start + Self.lastLineMs) : start + Self.lastLineMs
    }

    private static var lastLineMs: Int { 4000 }

    func fillMs(_ index: Int, until next: Int, paced: Bool) -> Int {
        Int(timeline.fillMs(index: UInt32(index), nextMs: UInt32(Swift.max(0, next)), paced: paced))
    }

    /// The line the lyrics light at `ms` and its fill as the player times it: by word, paced, or lit whole. One line
    /// shown alone (the island) takes it whole, backing words included.
    func lit(atMs ms: Int, sweep: Bool, pace: Bool, clock: LyricClock, playing: Bool) -> (index: Int, timing: LyricTiming)? {
        guard !isEmpty else { return nil }
        let index = focusIndex(shown: shownIndex(atMs: ms, paced: pace), atMs: ms)
        let line = self[index], start = line.start ?? 0
        let paced = paced(index, on: pace)
        let timed = sweeps(index, on: sweep) ? line : nil
        let span = paced ? Swift.max(1, fillMs(index, until: endMs(index), paced: true)) : 1
        let whole = timed == nil && !paced
        if playing { return (index, LyricTiming(clock: clock, start: start, span: span, playing: true, line: timed, whole: whole)) }
        var still = LyricTiming(start: start, span: span, line: timed, fixedMs: ms, whole: whole)
        still.fixedProgress = still.progress(at: Double(ms))
        return (index, still)
    }

    func paced(_ index: Int, on: Bool) -> Bool {
        on && indices.contains(index) && self[index].words.isEmpty && !self[index].text.trimmingCharacters(in: .whitespaces).isEmpty
    }

    func shownIndex(atMs ms: Int, paced: Bool) -> Int { Int(timeline.shownLine(ms: UInt32(Swift.max(0, ms)), paced: paced)) }

    /// when the list moves on from line `index` to the next; nil for the last line.
    func leaveMs(_ index: Int, paced: Bool) -> Int? { timeline.leaveMs(index: UInt32(index), paced: paced).map(Int.init) }

    func heldUntilMs(_ index: Int) -> Int? { timeline.heldUntilMs(index: UInt32(index)).map(Int.init) }

    func focusIndex(shown: Int, atMs ms: Int) -> Int { Int(timeline.focusLine(shown: UInt32(shown), ms: UInt32(Swift.max(0, ms)))) }

    func coLit(focus: Int, shown: Int, atMs ms: Int) -> [Int] {
        timeline.coLitLines(focus: UInt32(focus), shown: UInt32(shown), ms: UInt32(Swift.max(0, ms))).map(Int.init)
    }

    /// their rows only take room while their gap is on.
    func gapRows() -> Set<Int> { Set(indices.filter { pauseSpan($0) != nil }) }

    /// a pause long enough for its own row: its start, and when the list moves on.
    func pauseSpan(_ index: Int) -> (from: Int, to: Int)? { timeline.pauseSpan(index: UInt32(index)).map { (Int($0.fromMs), Int($0.toMs)) } }

    func withGaps(paced: Bool) -> [LyricLine] {
        let pauses = timeline.pauses(paced: paced)
        var out: [LyricLine] = []
        if pauses.leading { out.append(LyricLine(start: 0, text: "")) }
        for (line, pause) in zip(self, pauses.after) {
            out.append(line)
            if let pause { out.append(LyricLine(start: Int(pause), text: "")) }
        }
        return out
    }
}

/// the held last word's rolling letters.
enum LyricWave {
    /// the last word's letters when each can move by itself, else 0 and the word stays whole.
    nonisolated static func letters(in text: String) -> Int { Int(lyricLooseLetters(text: text)) }

    /// letter `letter` raised as a share of the type size, `since` seconds after the word started in a hold of `held`
    /// seconds; at rest at both ends.
    nonisolated static func rise(letter: Int, at since: Double, held: Double) -> Double {
        guard since > 0, since < held else { return 0 }
        func smooth(_ x: Double) -> Double { let x = max(0, min(1, x)); return x * x * (3 - 2 * x) }
        let envelope = smooth(since / T.lyricWaveIn) * smooth((held - since) / T.lyricWaveOut)
        return T.lyricWaveHeight * envelope * (0.5 - 0.5 * cos(2 * .pi * (since / T.lyricWavePeriod - Double(letter) * T.lyricWavePhase)))
    }
}

struct LyricWordSpan: Equatable {
    let chars: Range<Int>
    /// ms of the song.
    let startMs: Double?
}

/// rise 0 to 1.
struct LyricWordLift: Equatable {
    let chars: Range<Int>
    let rise: Double
}

private struct LyricLineView: View, Equatable {
    let line: LyricParts
    let distance: Int
    let isActive: Bool
    /// shows once its line has been reached.
    var showsBacking = false
    var gap = false
    var gapRow: CGFloat? = nil
    /// nil on the other lines.
    let timing: LyricTiming?
    var backingTiming: LyricTiming? = nil
    let fontSize: CGFloat
    /// The Settings option. Dimming applies either way.
    var blurByDistance = true
    /// off: no glow, lift or gap bars; the sweep has its own switch.
    var effects = true
    /// off, the line lights whole at once: no fill, no rising words and so no fall.
    var sweep = true
    /// false during a live resize: the lines re-wrap and layers stay out of it.
    var still = true
    var rtl = false
    var second: String? = nil
    var index = 0
    var rows: LyricRows? = nil
    var glideRun = 0
    let action: () -> Void
    @State private var hovering = false
    @State private var settledAs: Handoff?
    @Environment(\.displayScale) private var displayScale
    /// A share of the lift: 1 while current, then down past 0 to a dip of `lyricLiftBounce` and back to rest.
    @State private var risen: CGFloat = 0
    @State private var fall = 0
    /// the backing line's measured height, so it can open from nothing without a jump.
    @State private var backingHeight: CGFloat = 0
    /// once settled, Core Animation layers take over its fill (`LyricFill`, `LyricGapBars`), so nothing redraws per frame.
    @State private var layered = false
    @Environment(\.isSnapshot) private var isSnapshot
    /// off in check runs that compare the two ways of drawing.
    private static let layers = !UserDefaults.standard.bool(forKey: "naviaLyricLayersOff")

    nonisolated static func == (a: Self, b: Self) -> Bool {
        a.line == b.line && a.distance == b.distance && a.isActive == b.isActive && a.showsBacking == b.showsBacking && a.gap == b.gap && a.gapRow == b.gapRow
            && a.timing == b.timing && a.backingTiming == b.backingTiming && a.fontSize == b.fontSize && a.blurByDistance == b.blurByDistance && a.effects == b.effects && a.sweep == b.sweep && a.still == b.still && a.rtl == b.rtl
            && a.second == b.second && a.glideRun == b.glideRun && a.index == b.index
    }

    private struct Handoff: Equatable {
        var layers: Bool
        var glideRun: Int
        var key: LyricRowKey
    }

    private var handoff: Handoff {
        Handoff(layers: takesRowLayer, glideRun: RowCheck.dual && takesRowLayer ? 0 : glideRun, key: LyricRowKey(line: line, second: second, showsBacking: backingShown, fontSize: fontSize, rtl: rtl))
    }

    private var takesRowLayer: Bool {
        rows != nil && gapRow == nil && still && !isSnapshot && Self.layers && LyricRowView.available && (!isActive || sweep)
    }
    private var byLayers: Bool { takesRowLayer && settledAs == handoff }
    private var backingShown: Bool { showsBacking && !alone && line.backing != nil }

    static func sweeps(_ lines: [LyricLine], _ index: Int, sweep: Bool, pace: Bool) -> Bool { lines.sweeps(index, on: sweep) || lines.paced(index, on: pace) }

    private var settleWait: Double {
        let fall = T.lyricWordFall + T.lyricLiftSettle, move = Double(T.lyricStaggerLines) * T.lyricStagger + T.lyricMoveSettle + 2 * T.lyricMoveDelayMin
        return max(fall, move, T.med) + Double(index % T.lyricRowSpread) * T.lyricRowSpreadStep
    }

    static func shown(_ distance: Int) -> Int {
        let blur = (T.lyricBlurMax - T.lyricBlurNear) / T.lyricBlurStep, dim = (T.lyricDimNear - T.lyricDimMin) / T.lyricDimStep
        return min(distance, Int(max(blur, dim).rounded(.up)))
    }

    private var blur: CGFloat { distance == 0 || hovering || !blurByDistance ? 0 : T.px(min(T.lyricBlurNear + CGFloat(distance) * T.lyricBlurStep, T.lyricBlurMax)) }
    /// up by the lift, then under its line by the dip, then at rest; on whole device pixels so risen words rest sharp.
    private var fallOffset: CGFloat {
        let lift = lift(mainSize)
        guard lift > 0 else { return 0 }
        return risen >= 0 ? -lift * risen : dip(lift) * -risen / T.lyricLiftBounce
    }

    private func dip(_ lift: CGFloat) -> CGFloat { max(1 / displayScale, (lift * T.lyricLiftBounce * displayScale).rounded() / displayScale) }

    private func settle(_ active: Bool) {
        fall += 1
        let run = fall
        if active { risen = 1; return }
        guard risen > 0 else { return }
        if byLayers && !RowCheck.dual { risen = 0; return }
        withAnimation(T.easeOut(T.lyricWordFall)) { risen = -T.lyricLiftBounce } completion: {
            guard run == fall else { return }
            withAnimation(T.easeInOut(T.lyricLiftSettle)) { risen = 0 }
        }
    }

    /// with the sweep off a lyric line has nothing to animate, so only a gap row takes the layers.
    private var takesLayers: Bool { (sweep || effects && gapRow != nil) && still && !isSnapshot && Self.layers }

    private func lift(_ size: CGFloat) -> CGFloat { Motion.isReduced || !effects || !sweep ? 0 : (size * T.lyricWordLift * displayScale).rounded() / displayScale }
    private var opacity: Double { isActive ? 1 : hovering ? T.lyricHover : max(T.lyricDimMin, T.lyricDimNear - Double(distance) * T.lyricDimStep) }
    private var alone: Bool { line.main.text.isEmpty && line.backing != nil }
    private var mainText: String { alone ? line.backing?.text ?? "" : line.main.text }
    private var right: Bool { (line.main.voice > 0) != rtl }
    private var side: HorizontalAlignment { right ? .trailing : .leading }
    private var textSide: TextAlignment { right ? .trailing : .leading }
    private var mainSize: CGFloat { alone ? fontSize * T.lyricBackingScale : fontSize }

    var body: some View {
        #if DEBUG
        let _ = FrameCheck.count("lineBody")
        #endif
        Button(action: action) {
            // one structure for every line, so becoming current doesn't rebuild the view.
            TimelineView(.animation(paused: !(isActive && timing?.playing == true && !layered && !byLayers && (sweep || effects && (gapRow != nil || timing?.hold != nil))))) { _ in
                #if DEBUG
                let _ = isActive ? (VisualStats.lyricFrames += 1) : ()
                #endif
                let (mainTiming, backingTiming) = partTimings
                lines(mainTiming, backingTiming)
            }
            .multilineTextAlignment(textSide)
            .modifier(RowCheck.Dim(opacity: opacity, blur: blur, row: index, view: rows?.view(at: index)))
            .animation(byLayers && !RowCheck.dual ? nil : T.easeOut(T.med), value: distance)
            .animation(byLayers && !RowCheck.dual ? nil : T.easeOut(T.fast), value: hovering)
            .modifier(RowCheck.Fall(y: isActive ? 0 : fallOffset, row: index, view: rows?.view(at: index)))
            .opacity(byLayers ? 0 : 1)
            .animation(nil, value: byLayers)
            .onChange(of: isActive, initial: true) { _, active in settle(active) }
            .task(id: handoff) {
                guard takesRowLayer else { return }
                let now = handoff
                try? await Task.sleep(for: .seconds(settleWait))
                if !Task.isCancelled { settledAs = now }
            }
            .task(id: isActive && takesLayers) {
                layered = false
                guard isActive, takesLayers else { return }
                try? await Task.sleep(for: .seconds(T.lyricLayerSettle))
                if !Task.isCancelled {
                    #if DEBUG
                    FrameCheck.count("layered")
                    #endif
                    layered = true
                }
            }
            .frame(maxWidth: .infinity, alignment: Alignment(horizontal: side, vertical: .center))
            .coordinateSpace(.named(LyricRowLayer.space))
            .backgroundPreferenceValue(LyricRowFillKey.self, alignment: .topLeading) { fills in
                if gapRow == nil, !isSnapshot, Self.layers, LyricRowView.available, let rows {
                    let lift = lift(mainSize)
                    LyricRowLayer(index: index, rows: rows, key: handoff.key, rest: AnyView(resting(.rest)), extra: second == nil ? nil : AnyView(resting(.extra)),
                                  shown: byLayers, current: isActive, fills: fills, fall: lift > 0 ? LyricRowFall(lift: lift, dip: dip(lift)) : nil,
                                  opacity: opacity, blur: blur, hovering: hovering)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .transformPreference(LyricRowFillKey.self) { $0 = [] }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }

    private func resting(_ drawing: Drawing) -> some View {
        lines(nil, nil, drawing: drawing)
            .multilineTextAlignment(textSide)
            .frame(maxWidth: .infinity, alignment: Alignment(horizontal: side, vertical: .center))
    }

    private enum Drawing { case live, rest, extra }

    @ViewBuilder private func lines(_ mainTiming: LyricTiming?, _ backingTiming: LyricTiming?, drawing: Drawing = .live) -> some View {
        VStack(alignment: side, spacing: 0) {
            if let rowHeight = gapRow {
                GapMarker(state: LyricGapState(progress: timing?.progress() ?? 0, start: Double(timing?.start ?? 0) / 1000, seconds: Double(timing?.span ?? 0) / 1000),
                          size: fontSize, visible: gap && !(layered && timing != nil))
                    .environment(\.layoutDirection, rtl ? .rightToLeft : .leftToRight)
                    .overlay { if layered, gap, let timing { LyricGapBars(timing: timing, size: fontSize, rtl: rtl).allowsHitTesting(false).transition(.identity) } }
                    .animation(nil, value: layered && gap)
                    .frame(height: rowHeight)
            } else {
                sweepText(mainText.isEmpty ? " " : mainText, size: mainSize, timing: mainTiming)
                    .opacity(drawing == .extra ? 0 : 1)
            }
            if !alone, let backing = line.backing?.text {
                sweepText(backing, size: fontSize * T.lyricBackingScale, timing: backingTiming, backing: true)
                    .opacity(drawing == .extra ? 0 : 1)
                    .padding(.top, T.lyricBackingGap)
                    .fixedSize(horizontal: false, vertical: true)
                    .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { if drawing == .live { backingHeight = $0 } }
                    .frame(height: showsBacking ? backingHeight : 0, alignment: .top)
                    .clipped()
                    .opacity(showsBacking ? 1 : 0)
                    .animation(T.easeOut(T.med), value: showsBacking)
            }
            if gapRow == nil, let second {
                Text(verbatim: second)
                    .font(.navia(fontSize * T.lyricSecondScale, T.lyricSecondWeight))
                    .foregroundStyle(T.tOnArt.color)
                    .opacity(T.lyricSecondInk)
                    .padding(.top, T.lyricSecondGap)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var partTimings: (main: LyricTiming?, backing: LyricTiming?) { (timing, alone ? nil : backingTiming) }

    private func sweepText(_ text: String, size: CGFloat, timing: LyricTiming?, backing: Bool = false) -> some View {
        // A blank line has nothing to fill, so it never takes the layers.
        let fills = isActive && timing != nil && !text.trimmingCharacters(in: .whitespaces).isEmpty
        let layered = layered && fills && !byLayers
        let rowFill = byLayers && fills
        let hold = isActive && effects ? timing?.holdStrength() ?? 0 : 0
        let progress = timing?.progress() ?? 0
        var fillTiming = timing
        if !effects { fillTiming?.hold = nil }
        // the lift is 0 with effects or the sweep off and under Reduce Motion, and so is the wave.
        if lift(size) == 0 { fillTiming?.wave = nil }
        let wave = isActive ? (fillTiming?.waves(in: text) ?? []).map { size * CGFloat($0) } : []
        #if DEBUG
        if isActive { FrameCheck.value("target", progress) }
        #endif
        return LyricSweepRenderer.text(text, size: size)
            .textRenderer(LyricSweepRenderer(progress: progress, active: isActive, timed: timing?.line != nil,
                                             lifts: isActive && effects ? timing?.wordLifts(in: text) ?? [] : [], lift: lift(size), pixel: 1 / displayScale,
                                             hold: hold, lastWord: hold > 0 ? Self.lastWord(text) : 0, trailing: Self.trailing(text), wave: wave, text: text, rtl: rtl, glow: timing?.glow))
            // the renderer's progress is animatable: without this, the dimming animation would tween it into a sweep. a line
            // that isn't current draws without its progress, so tweening it would only redraw the same text every frame.
            .transaction { if !sweep || !isActive { $0.animation = nil } }
            // the layers draw the line instead; the text stays for its place and its layout.
            .opacity(layered ? 0 : 1)
            // the swap is at once: the dimming animation mustn't fade one drawing over the other.
            .animation(nil, value: layered)
            // the whole width it was offered, so the layers' copy wraps the same way.
            .frame(maxWidth: .infinity, alignment: Alignment(horizontal: side, vertical: .center))
            .overlayPreferenceValue(Text.LayoutKey.self) { layouts in
                #if DEBUG
                let _ = FrameCheck.count("layoutRead")
                #endif
                if layered, let timing = fillTiming, let found = layouts.first {
                    GeometryReader { geo in
                        LyricFill(text: text, size: size, lines: LyricFillLine.lines(of: found.layout, text: text, rtl: rtl), origin: geo[found.origin], width: geo.size.width,
                                  alignment: textSide, rtl: rtl, timing: timing, lift: lift(size), lastWord: Self.lastWord(text), trailing: Self.trailing(text))
                    }
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
                    .transition(.identity)
                } else if rowFill, let timing = fillTiming, let found = layouts.first {
                    GeometryReader { geo in
                        let box = geo.frame(in: .named(LyricRowLayer.space)), at = geo[found.origin]
                        Color.clear.preference(key: LyricRowFillKey.self, value: [LyricRowFill(
                            backing: backing,
                            content: LyricFill(text: text, size: size, lines: LyricFillLine.lines(of: found.layout, text: text, rtl: rtl),
                                               origin: CGPoint(x: box.minX + at.x, y: box.minY + at.y), width: geo.size.width, alignment: textSide, rtl: rtl, timing: timing,
                                               lift: lift(size), lastWord: Self.lastWord(text), trailing: Self.trailing(text)).content(scale: displayScale),
                            timing: timing)])
                    }
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
                }
            }
            .animation(nil, value: layered)
    }

    /// trailing spaces left out.
    static func lastWord(_ text: String) -> Int {
        text.reversed().drop { $0.isWhitespace }.prefix { !$0.isWhitespace }.count
    }

    static func trailing(_ text: String) -> Int { text.reversed().prefix { $0.isWhitespace }.count }
}

/// bars loop on their own (not the music's level), light up as the gap passes, then swell and pop before the next
/// line moves up. under Reduce Motion they hold still and only light up and fade.
private struct GapMarker: View {
    let state: LyricGapState
    /// the marker scales with it.
    let size: CGFloat
    /// off, the marker has already popped while the next line moves up.
    let visible: Bool

    var body: some View {
        let count = T.lyricGapBars, bar = size * T.lyricGapWidth, quiet = size * T.lyricGapBarMin, full = size * T.lyricGapHeight
        let swell = state.swell
        HStack(alignment: .center, spacing: size * T.lyricGapBarGap) {
            ForEach(0..<count, id: \.self) { index in
                Capsule().fill(T.lyricGapUnlit.color)
                    .overlay { Capsule().fill(T.tOnArt.color).opacity(state.light(index)) }
                    .frame(width: bar, height: quiet + CGFloat(state.level(index)) * (full - quiet))
            }
        }
        // A fixed row, so the bars moving never move the lines around them.
        .frame(height: full)
        .shadow(color: T.lyricGlow[T.lyricGlow.count - 1].color.color, radius: bar * T.lyricGapGlow)
        .shadow(color: T.tOnArt.color.opacity(T.lyricGapSwellGlow * swell), radius: bar * T.lyricGapGlow * (1 + swell))
        .scaleEffect(CGFloat(state.scale))
        .opacity(visible ? state.opacity : 0)
    }
}

/// the bars' loops run on the song's time, so they hold still while it's paused.
struct LyricGapState {
    /// 0 to 1.
    let progress: Double
    /// seconds of the song.
    let start: Double
    /// seconds, so the swell and the pop land on its end.
    let seconds: Double

    private var reduced: Bool { Motion.isReduced }
    /// the pop ends `lyricGapPopLead` before the end; the swell runs just before the pop.
    private var left: Double { (1 - progress) * seconds }
    var swell: Double { Self.clamp((T.lyricGapPopLead + T.lyricGapPop + T.lyricGapSwell - left) / T.lyricGapSwell) }
    var pop: Double { Self.clamp((T.lyricGapPopLead + T.lyricGapPop - left) / T.lyricGapPop) }
    var scale: Double { reduced ? 1 : max(0, (1 + T.lyricGapSwellGrow * Self.easeOut(swell)) * (1 - Self.easeIn(pop))) }
    var opacity: Double { reduced ? 1 - pop : 1 }

    /// 0 to 1.
    func level(_ index: Int) -> Double {
        guard !reduced else { return T.lyricGapBarStill }
        let i = Double(index), now = start + progress * seconds
        let v = 0.5 + 0.5 * sin(now * (T.lyricGapBounceRate + i * T.lyricGapBounceSpread) + i * T.lyricGapBouncePhase)
        return v + (1 - v) * swell * swell
    }

    /// 0 to 1: off before its share of the gap, on after.
    func light(_ index: Int) -> Double {
        let t = Self.clamp(progress * Double(T.lyricGapBars) - Double(index))
        return t * t * (3 - 2 * t)
    }

    private static func clamp(_ x: Double) -> Double { max(0, min(1, x)) }
    private static func easeIn(_ x: Double) -> Double { x * x * x }
    private static func easeOut(_ x: Double) -> Double { 1 - pow(1 - x, 3) }
}

/// The queue in sections: the song playing, Next in Queue, Next from the source, then Autoplay. Rows move within
/// and between sections by press-and-hold dragging. Rows are built lazily, so a queue of any length is cheap.
struct QueueListView: View {
    let shell: ShellModel
    @State private var selection = RowSelection()
    @State private var drag = RowDrag(rowHeight: T.px(58))
    /// The Deezer card's measured height, so dragging knows where Autoplay's rows sit.
    @State private var deezerCardHeight: CGFloat = 0
    @Environment(\.isSnapshot) private var isSnapshot

    private var player: any PlayerViewModel { shell.player }
    /// Fixed, so dragging knows where the Autoplay rows sit.
    private var autoHeadHeight: CGFloat { T.px(66) }
    /// A section heading after the first, with the gap above it. Fixed, so dragging knows where its rows sit.
    private var sectionHeadHeight: CGFloat { T.queueSectionGap + T.px(39) }

    var body: some View {
        let content = VStack(alignment: .leading, spacing: 0) {
            if player.followingUser != nil, player.sessionOn {
                // a listening session: their song, then this side's session songs and its own queue waiting, to edit
                heading(L("Now Playing"))
                if let current = player.current { NowPlayingRow(song: current, shell: shell) }
            } else if let user = player.followingUser {
                // Listening along: the other person's song, and the listener's own queue waiting until following ends.
                heading(L("Now Playing"))
                if let current = player.current { NowPlayingRow(song: current, shell: shell) }
                EmptyStateView(symbol: "headphones", title: L("Listening along with {user}", ["user": user]),
                               hint: player.waitingSong.map { L("Your queue waits. When you stop, it carries on from “{song}”.", ["song": $0.title]) }
                                   ?? L("Songs come from what {user} plays.", ["user": user]), compact: true)
            } else if let station = player.station {
                EmptyStateView(symbol: "dot.radiowaves.left.and.right", title: L("Playing {name}", ["name": station.name]),
                               hint: L("A station has no next song. Your queue carries on when you play something from it."), compact: true)
            } else if let current = player.current {
                heading(L("Now Playing"))
                NowPlayingRow(song: current, shell: shell)
            }
            if player.followingUser == nil || player.sessionOn {
                if player.queuedCount > 0 || player.sessionOn {
                    sectionHead(gap: player.current != nil || player.station != nil) {
                        heading(player.sessionOn ? L("Session Queue") : L("Next in Queue"))
                        Spacer(minLength: 0)
                        HStack(spacing: T.queueHeadGap) {
                            headButton(Self.clearSymbol, L("Clear Queue")) { shell.clearQueued(); selection.clear() }
                            headButton("shuffle", L("Shuffle Queue"), disabled: player.queuedCount < 2) { player.shuffleQueued() }
                        }
                    }
                    if player.sessionOn { sessionNotes }
                    if player.queuedCount == 0 && player.upcomingCount > 0 { nextFromHead(gap: true) }
                } else if player.upcomingCount > 0 {
                    nextFromHead(gap: player.current != nil || player.station != nil)
                }
                // Only when nothing follows at all, never above Autoplay's songs or while it's finding them.
                if player.upcomingCount == 0 && player.station == nil && autoCount == 0 && player.autoplayShown != .finding {
                    EmptyStateView(symbol: "text.line.first.and.arrowtriangle.forward", title: L("Nothing queued"),
                                   hint: L("Add songs from any menu, or start an album or playlist."), compact: true,
                                   accessory: shell.player.autoplayEnabled ? nil : AnyView(Text(L("Autoplay is off.")).font(.navia(T.textSM)).foregroundStyle(T.t3.color)))
                }
                rows
                if player.autoplayShown == .repeating {
                    autoHeading(L("Off while Repeat is on."), dimmed: true)
                }
            }
        }
        .padding(.horizontal, T.px(18))
        .padding(.top, T.px(8))
        .padding(.bottom, T.px(24))
        .foregroundStyle(T.tOnArt.color)

        Group {
            if isSnapshot {
                content.frame(maxHeight: .infinity, alignment: .top).clipped()
            } else {
                ScrollView(.vertical) { content }.scrollIndicators(.never)
            }
        }
        .mask(LinearGradient(stops: [.init(color: .black, location: 0.92), .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom))
        // Songs dragged in from another list part the rows at the pointer.
        .onDrop(of: [.naviaSongs], delegate: QueueDropDelegate(shell: shell, drag: drag))
        .debugDropFrame(SongDropTarget.queue.key, shell: shell)
        .onAppear { player.setQueueVisible(true) }
        .onDisappear { drag.finish(drop: false); player.setQueueVisible(false) }
        #if DEBUG
        .onAppear { QueueDragDebug.current = drag }
        #endif
    }

    private var autoCount: Int { player.autoplayShown == .on || player.autoplayShown == .finding ? player.autoplayCount : 0 }

    /// A section's heading row, with the section gap above it when another section comes first.
    private func sectionHead(gap: Bool, @ViewBuilder content: () -> some View) -> some View {
        HStack(spacing: T.px(8)) { content() }
            .padding(.trailing, T.px(6))
            .padding(.top, gap ? T.queueSectionGap : 0)
    }

    /// the other side's songs can't be listed, only that they have some.
    @ViewBuilder private var sessionNotes: some View {
        let notes = player.sessionTheirs.map { L("{user} has songs queued", ["user": $0]) }
        ForEach(notes.isEmpty && player.queuedCount == 0 ? [L("Songs you add to the queue play in turns with the other side’s.")] : notes, id: \.self) { note in
            Text(note)
                .font(.navia(T.textSM))
                .foregroundStyle(T.tOnArt.color.opacity(0.7))
                .padding(.horizontal, T.px(8))
                .padding(.bottom, T.px(10))
        }
    }

    /// "Up Next" when the source isn't known; while following, the listener's own queue waiting.
    private func nextFromHead(gap: Bool) -> some View {
        sectionHead(gap: gap) {
            HStack(spacing: T.px(5)) {
                if player.followingUser != nil {
                    Text(player.waitingSong.map { L("Your queue waits at “{song}”", ["song": $0.title]) } ?? L("Your queue waits"))
                } else if let source = player.queueSource {
                    Text(L("Next from:")).fixedSize()
                    LinkedText(pieces: [LinkPiece(id: 0, text: source.title, route: source.link)], shell: shell)
                } else {
                    Text(L("Up Next"))
                }
            }
            .font(.navia(T.textLG, T.headingWeight))
            .padding(.horizontal, T.px(8))
            .padding(.top, T.px(6))
            .padding(.bottom, T.px(10))
            Spacer(minLength: 0)
            HStack(spacing: T.queueHeadGap) {
                headButton(Self.clearSymbol, player.queueSource.map { L("Clear {name}", ["name": $0.title]) } ?? L("Clear Up Next")) {
                    shell.clearList()
                    selection.clear()
                }
                ShuffleButton(shell: shell, size: T.queueHeadIcon, list: true)
            }
        }
    }

    /// SF Symbols has no broom, so this is the closest match.
    private static let clearSymbol = "eraser.line.dashed"

    private func headButton(_ symbol: String, _ label: String, disabled: Bool = false, lit: Bool = false, action: @escaping () -> Void) -> some View {
        ModeButton(symbol: symbol, label: label, size: T.queueHeadIcon, on: false, lit: lit, accent: shell.theme.accentSoft, onAccent: shell.theme.onAccent, disabled: disabled, action: action)
    }

    private func heading(_ text: String) -> some View {
        Text(text)
            .font(.navia(T.textLG, T.headingWeight))
            .padding(.horizontal, T.px(8))
            .padding(.top, T.px(6))
            .padding(.bottom, T.px(10))
    }

    private func autoHeading(_ note: String?, dimmed: Bool, refresh: Bool = false) -> some View {
        HStack(spacing: T.queueHeadGap) {
            VStack(alignment: .leading, spacing: T.px(2)) {
                Text(L("Autoplay")).font(.navia(T.textLG, T.headingWeight)).opacity(dimmed ? 0.6 : 1)
                if let note { Text(note).font(.navia(T.textSM)).opacity(0.6).lineLimit(dimmed ? 2 : 1).truncationMode(.tail) }
            }
            .padding(.horizontal, T.px(8))
            .frame(maxWidth: .infinity, alignment: .leading)
            if refresh {
                headButton(RefreshButton.symbol, L("Refresh Autoplay"), lit: player.autoplayStale) { player.refreshAutoplay() }
                    .padding(.trailing, T.px(6))
            }
        }
        .padding(.top, T.px(18))
        .padding(.bottom, T.px(10))
    }

    /// Up Next and Autoplay rows move only while the queue is what's playing. Autoplay songs dragged into Up Next
    /// become queued songs.
    private var canMove: Bool { player.station == nil && (player.upcomingCount > 1 || autoCount > 0) && !isSnapshot }
    /// Any row can be lifted, if only to drag it onto a playlist.
    private var canHold: Bool { player.station == nil && !isSnapshot }

    @ViewBuilder private var rows: some View {
        let count = player.upcomingCount
        let run = min(player.queuedCount, count)
        let autos = autoCount
        let _ = configureDrag(count: count, run: run, autos: autos, gap: autos > 0 ? autoHeadHeight + (asksDeezer ? deezerCardHeight : 0) : 0)
        let stack = Group {
            if isSnapshot {
                VStack(spacing: 0) {
                    ForEach(0..<min(run, 10), id: \.self) { row(at: $0) }
                    splitHead(run: run, count: count)
                    ForEach(run..<min(count, run + 10), id: \.self) { row(at: $0) }
                    autoplayPart(count: count, autos: min(autos, 10))
                }
            } else {
                LazyVStack(spacing: 0) {
                    ForEach(0..<run, id: \.self) { row(at: $0) }
                    splitHead(run: run, count: count)
                    ForEach(run..<count, id: \.self) { row(at: $0) }
                    autoplayPart(count: count, autos: autos)
                }
            }
        }
        stack
            .rowClicks(selection, RowActions(play: { play(at: $0) }, menu: menuEntries, hold: { canHold ? hold($0) : nil }, onDelete: { _ in removeSelected() })) { [drag] point, _ in
                drag.row(at: point.y)
            }
            .background(RowDragTracker(drag: drag))
            .background(RowDragSlot(drag: drag))
            .overlay(RowDragOverlay(drag: drag, accent: shell.theme.accent, onAccent: shell.theme.onAccent))
    }

    /// when Next in Queue shows above it.
    @ViewBuilder private func splitHead(run: Int, count: Int) -> some View {
        if run > 0 && run < count {
            nextFromHead(gap: true)
                .frame(height: sectionHeadHeight, alignment: .bottom)
                .offset(y: drag.splitShift)
        }
    }

    /// Autoplay's heading and songs. While songs are being found, placeholder rows stand in.
    @ViewBuilder private func autoplayPart(count: Int, autos: Int) -> some View {
        let finding = player.autoplayShown == .finding
        if autos > 0 || finding {
            autoHeading(finding ? L("Finding similar songs") : player.autoplayBasedOn.map { L("Based on {name}", ["name": $0]) }, dimmed: false, refresh: !isSnapshot)
                .frame(height: autoHeadHeight, alignment: .bottom)
                .offset(y: drag.followShift)
            if asksDeezer {
                deezerCard
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { deezerCardHeight = $0 }
                    .offset(y: drag.followShift)
            }
            ForEach(0..<autos, id: \.self) { autoRow(at: $0, upNext: count) }
            if finding {
                ForEach(0..<T.queueFindingRows, id: \.self) { _ in placeholderRow }
            }
        }
    }

    /// Whether Autoplay opens with the Deezer question, for an account that never answered it.
    private var asksDeezer: Bool { shell.deezerChoice == nil && (shell.library as? CoreLibraryModel)?.core != nil }

    /// The Deezer question at the top of Autoplay. Either answer is saved, so it never returns.
    private var deezerCard: some View {
        PromptCard(title: L("Better Autoplay with Spotify and Deezer?"), symbol: "paperplane", fact: L("Sends artist and song names to Spotify and Deezer from this computer.")) {
            ActionButton(title: L("Not Now"), small: true, fill: true) { shell.setDeezerChoice(false) }
            ActionButton(title: L("Turn On"), kind: .primary(fill: shell.theme.accent, ink: shell.theme.onAccent), small: true, fill: true) { shell.setDeezerChoice(true) }
        }
        .padding(.bottom, T.promptCardGap)
    }

    /// A placeholder row while Autoplay finds its songs, at a song row's size so the songs replace it without a jump.
    private var placeholderRow: some View {
        RowPlaceholder(artLead: T.px(8), gap: T.px(11))
            .padding(.trailing, T.px(8))
            .frame(height: T.px(58))
    }

    private func configureDrag(count: Int, run: Int, autos: Int, gap: CGFloat) {
        drag.count = count + autos
        drag.limit = autos > 0 ? count : nil
        drag.limitGap = gap
        // With both sections showing, the heading between them decides where drops go. With neither, dropped Autoplay
        // songs become queued songs.
        drag.split = run > 0 && run < count ? run : nil
        drag.splitGap = sectionHeadHeight
        drag.defaultIntoFirst = run == count
        drag.headAbove = run == 0 && count > 0 ? sectionHeadHeight : 0
        let player = player
        let selection = selection
        drag.onMove = { rows, before, intoFirst in
            player.moveInQueue(rows, before: before, queued: intoFirst)
            selection.clear()
        }
        // Dragged past the queue's sides, rows leave as songs that can drop on a playlist.
        let shell = shell
        drag.onLeave = { [weak drag] event, rows in
            let songs = rows.compactMap { index -> SongRow? in
                index < count ? player.upcoming(at: index)?.song : player.autoplay(at: index - count)?.song
            }
            guard let view = drag?.tracker else { return }
            SongDragSource.shared.begin(songs, fromQueue: true, event: event, in: view, shell: shell)
        }
    }

    @ViewBuilder private func row(at offset: Int) -> some View {
        if let entry = player.upcoming(at: offset) {
            let lifted = drag.pressed == offset
            QueueRow(entry: entry, offset: offset, shell: shell, selection: selection, movable: canMove && player.upcomingCount > 1, lifted: lifted, dragging: drag.isActive,
                     play: { play(at: offset) }, remove: removal([offset]))
                .background { if lifted && drag.rows.count > 1 { StackedCard(tint: shell.player.current?.tintHex) } }
                .opacity(drag.isCarried(offset) ? 0 : 1)
                .offset(y: lifted ? drag.liftedOffset : drag.shift(offset))
                .zIndex(lifted ? 5 : 0)
        }
    }

    @ViewBuilder private func autoRow(at k: Int, upNext: Int) -> some View {
        if let entry = player.autoplay(at: k) {
            let offset = upNext + k
            let lifted = drag.pressed == offset
            QueueRow(entry: entry, offset: offset, shell: shell, selection: selection, movable: canMove, lifted: lifted, dragging: drag.isActive,
                     play: { play(at: offset) }, auto: true, remove: removal([offset]))
                .background { if lifted && drag.rows.count > 1 { StackedCard(tint: shell.player.current?.tintHex) } }
                .opacity(drag.isCarried(offset) ? 0 : 1)
                .offset(y: lifted ? drag.liftedOffset : drag.shift(offset))
                .zIndex(lifted ? 5 : 0)
        }
    }

    /// rows count through Up Next, then Autoplay.
    private func play(at row: Int) {
        let upNext = player.upcomingCount
        if row < upNext { player.jump(toUpcoming: row) } else { player.playAutoplay(row - upNext) }
    }

    /// Removes rows given as offsets in Up Next followed by Autoplay. The playing song is never among them.
    private func remove(_ rows: [Int]) {
        guard player.station == nil else { return }
        let upNext = player.upcomingCount
        let up = rows.filter { $0 < upNext }
        let offered = rows.filter { $0 >= upNext }.map { $0 - upNext }
        // Autoplay's positions don't move when Up Next shrinks, so either order works.
        if !up.isEmpty { player.removeUpcoming(up) }
        if !offered.isEmpty { player.removeAutoplay(offered) }
        selection.clear()
    }

    private func removal(_ rows: [Int]) -> (() -> Void)? {
        player.station == nil && !isSnapshot ? { remove(rows) } : nil
    }

    private func removeSelected() {
        let rows = selection.selected.sorted()
        if !rows.isEmpty { remove(rows) }
    }

    /// Selected rows move together when the pressed one is among them. Otherwise just the pressed one moves.
    private func hold(_ offset: Int) -> RowHold {
        RowHold(deferClick: { [selection] in selection.selected.count > 1 && selection.selected.contains(offset) },
                lift: { [selection, drag] event in
                    let rows = selection.selected.count > 1 && selection.selected.contains(offset) ? selection.selected.sorted() : [offset]
                    if rows.count == 1 { selection.select([offset]) }
                    drag.lift(row: offset, rows: rows, at: event.locationInWindow)
                })
    }

    private func song(at index: Int) -> SongRow? {
        let upNext = player.upcomingCount
        return index < upNext ? player.upcoming(at: index)?.song : player.autoplay(at: index - upNext)?.song
    }

    private func menuEntries(at index: Int) -> [MenuEntry] {
        let canRemove = player.station == nil
        if selection.selected.count > 1, selection.selected.contains(index) {
            let rows = selection.selected.sorted()
            let songs = rows.compactMap { song(at: $0) }
            return SongMenu.several(songs, shell: shell, remove: canRemove ? SongMenu.removeFromQueue(count: rows.count) { remove(rows) } : nil)
        }
        guard let song = song(at: index) else { return [] }
        return SongMenu.single(song, shell: shell, remove: canRemove ? SongMenu.removeFromQueue(count: 1) { remove([index]) } : nil)
    }
}

/// The queue as a drop target for songs from another list. Rows part at the pointer. Songs dropped above the
/// Next from heading go into Next in Queue, and below it they join the list.
struct QueueDropDelegate: DropDelegate {
    let shell: ShellModel
    let drag: RowDrag

    private var takes: Bool { shell.songDrag.active && shell.songDrag.takes(.queue) && shell.player.current != nil && shell.player.station == nil }
    /// The drop location in window coordinates. DropInfo gives it from the top left of the queue's scroll view.
    private func point(_ info: DropInfo) -> NSPoint? {
        guard let scroll = drag.tracker?.enclosingScrollView else { return nil }
        let box = scroll.convert(scroll.bounds, to: nil)
        return NSPoint(x: box.minX + info.location.x, y: box.maxY - info.location.y)
    }

    func validateDrop(info: DropInfo) -> Bool { shell.songDrag.active && info.hasItemsConforming(to: [.naviaSongs]) }
    func dropEntered(info: DropInfo) {
        // The queue's own songs dropped back on it are ignored. Anything else it can't take now is refused.
        if !shell.songDrag.fromQueue { shell.songDrag.enter(.queue, taking: takes) }
        guard takes, let point = point(info) else { return }
        drag.takeIn(count: shell.songDrag.count, at: point)
    }
    func dropUpdated(info: DropInfo) -> DropProposal? {
        guard takes else { return DropProposal(operation: .forbidden) }
        if let point = point(info) { drag.incoming == nil ? drag.takeIn(count: shell.songDrag.count, at: point) : drag.moveIn(point) }
        return DropProposal(operation: .copy)
    }
    func dropExited(info: DropInfo) {
        shell.songDrag.exit(.queue)
        drag.endIn(drop: false)
    }
    func performDrop(info: DropInfo) -> Bool {
        shell.songDrag.exit(.queue)
        guard takes, let place = drag.endIn(drop: true) else { drag.endIn(drop: false); return false }
        shell.takeDragged { [weak shell] songs in shell?.queueSongs(songs, at: place.before, queued: place.intoFirst) }
        return true
    }
}

#if DEBUG
/// The queue's drag, for CoreCheck steps that drive it with window points.
@MainActor enum QueueDragDebug {
    static weak var current: RowDrag?
}
#endif

private struct QueueSongText: View {
    let song: SongRow
    let recommended: Bool
    let shell: ShellModel
    var select: ((NSEvent.ModifierFlags) -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            TitledText(title: song.title, explicit: song.isExplicit, size: T.textMD, weight: T.rowTitleWeight).allowsHitTesting(select == nil)
            HStack(spacing: 0) {
                if recommended { RecommendedMark(accent: shell.theme.accentSoft).allowsHitTesting(select == nil) }
                LinkedText(pieces: LinkPiece.artist(song), shell: shell, modifiedClick: select ?? { _ in })
            }
            .font(.navia(T.textSM)).opacity(T.queueLineInk)
        }
    }
}

/// can't be dragged or clicked, but its artists and album are links.
private struct NowPlayingRow: View {
    let song: SongRow
    let shell: ShellModel

    var body: some View {
        HStack(spacing: T.px(12)) {
            ArtworkView(url: song.artworkURL, size: .square(T.thumb))
                .clipShape(RoundedRectangle(cornerRadius: T.px(6), style: .continuous))
            QueueSongText(song: song, recommended: shell.player.currentRecommended != nil, shell: shell)
                .frame(maxWidth: .infinity, alignment: .leading)
            Text(clock(Double(song.duration))).font(.navia(T.textSM).monospacedDigit()).opacity(T.queueTimeInk)
        }
        .padding(.horizontal, T.px(8))
        .frame(height: T.px(58))
        // The song's menu, without anything that removes or moves it.
        .rightClickMenu { SongMenu.single(song, shell: shell) }
    }
}

private struct QueueRow: View {
    let entry: QueueEntry
    let offset: Int
    let shell: ShellModel
    let selection: RowSelection
    let movable: Bool
    let lifted: Bool
    let dragging: Bool
    let play: () -> Void
    /// Dimmed until hovered or selected.
    var auto = false
    /// Shows a remove button in place of the time on hover.
    var remove: (() -> Void)? = nil

    var body: some View {
        // `-naviaForceHover QueueRow:<offset>` draws a row hovered, for checks.
        let forced = HoverDebug.forced("QueueRow:\(offset)")
        let hovered = selection.isHovered(offset) || forced
        let controls = selection.showsControls(offset) || forced
        // On hover, a grip takes the time's place where rows can move. It stays on the lifted row.
        let grip = lifted || (movable && controls && !dragging)
        let bright = !auto || hovered || lifted || selection.selected.contains(offset)
        SelectableRow(index: offset, selection: selection, height: T.px(58), radius: T.rMD,
                      hoverFill: dragging ? .clear : T.onArtHover.color, selectedFill: T.onArtSelected.color, leadWidth: T.thumb,
                      onPlay: { _ in play() }, leadPad: T.px(8), trailPad: T.px(8), flashID: entry.song.id) {
            ArtworkView(url: entry.song.artworkURL, size: .square(T.thumb))
                .clipShape(RoundedRectangle(cornerRadius: T.px(6), style: .continuous))
                .opacity(bright ? 1 : T.queueAutoDim)
                .allowsHitTesting(false)
        } text: {
            QueueSongText(song: entry.song, recommended: entry.recommended, shell: shell) { selection.click(offset, modifiers: $0) }
            .opacity(bright ? 1 : T.queueAutoDim)
            .frame(maxWidth: .infinity, alignment: .leading)
            if entry.recommended, !dragging, !lifted, let home = shell.recommendationHome {
                QueueRowButton(symbol: "plus", label: L("Add to {name}", ["name": home])) { shell.keepRecommended(entry) }
            }
            if let remove, controls, !dragging, !lifted {
                QueueRowButton(symbol: "xmark", label: auto ? L("Remove {name} from Autoplay", ["name": entry.song.title]) : L("Remove {name} from Queue", ["name": entry.song.title]),
                               help: auto ? L("Remove from Autoplay") : L("Remove from Queue")) { remove() }
            }
            ZStack(alignment: .trailing) {
                Text(clock(Double(entry.song.duration))).font(.navia(T.textSM).monospacedDigit()).opacity(grip || (remove != nil && controls && !dragging) ? 0 : bright ? T.queueTimeInk : T.queueTimeInk * T.queueAutoDim)
                if grip {
                    Image(systemName: "line.3.horizontal")
                        .font(.system(size: T.queueGripGlyph, weight: T.inlineGlyphWeight))
                        .opacity(lifted ? 0.9 : 0.6)
                        .frame(width: T.px(36))
                }
            }
            .allowsHitTesting(false)
        } trailing: {
            EmptyView()
        }
        .background {
            if lifted {
                RoundedRectangle(cornerRadius: T.rMD, style: .continuous)
                    .fill(Tint(hex: shell.player.current?.tintHex).vivid.mixed(with: RGBA(1, 1, 1), amount: 0.93).color)
                    .glassEdge(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
                    .shadow(T.shadowLift)
            }
        }
    }
}

private struct QueueRowButton: View {
    let symbol: String
    let label: String
    var help: String? = nil
    let action: () -> Void
    var body: some View {
        IconButton(symbol: symbol, label: label, size: T.queueRowGlyph, weight: T.inlineGlyphWeight, width: T.queueRemoveW, help: help, action: action)
    }
}

private struct StackedCard: View {
    let tint: String?

    var body: some View {
        RoundedRectangle(cornerRadius: T.rMD, style: .continuous)
            .fill(Tint(hex: tint).vivid.mixed(with: RGBA(1, 1, 1), amount: 0.96).color.opacity(0.88))
            .overlay(RoundedRectangle(cornerRadius: T.rMD, style: .continuous).strokeBorder(T.dragCardUnderEdge.color, lineWidth: 1))
            .padding(.horizontal, T.px(8))
            .offset(y: T.px(6))
    }
}

/// Grows the player out of the dock to fill the window.
nonisolated struct ExpandClip: Shape {
    var progress: Double
    var animatableData: Double { get { progress } set { progress = newValue } }
    func path(in rect: CGRect) -> Path {
        let left = rect.width * 0.72 * (1 - progress)
        let radius = 22 * (1 - progress)
        return Path(roundedRect: CGRect(x: left, y: 0, width: rect.width - left, height: rect.height), cornerRadius: radius, style: .continuous)
    }
}

extension ExpandClip {
    static var animation: Animation? { T.ease(T.playerEnter) }
    /// out of the dock when docked; up from the bottom, and back down, when it's the bar.
    static func transition(fromDock: Bool) -> AnyTransition {
        let insertion = AnyTransition.modifier(active: ClipModifier(progress: 0, fromDock: fromDock), identity: ClipModifier(progress: 1, fromDock: fromDock))
        return .asymmetric(insertion: insertion, removal: fromDock ? .opacity : insertion)
    }
}

private struct ClipModifier: ViewModifier, Animatable {
    var progress: Double
    let fromDock: Bool
    var animatableData: Double { get { progress } set { progress = newValue } }
    func body(content: Content) -> some View {
        #if DEBUG
        MotionCheck.clipProgress = progress
        #endif
        return Group {
            if fromDock {
                content.clipShape(ExpandClip(progress: progress))
            } else {
                content.visualEffect { [progress] effect, proxy in effect.offset(y: proxy.size.height * (1 - progress)) }
            }
        }
    }
}

/// not observed.
@MainActor private final class ScrimCache {
    var controls: CGRect = .zero
    var alpha: Double?
}

struct PlayerExpanded: View {
    let shell: ShellModel
    let windowSize: CGSize
    @Environment(\.isSnapshot) private var isSnapshot
    private var player: any PlayerViewModel { shell.player }

    private var css: CGFloat { windowSize.width / T.scale }
    private var pad: CGFloat { T.px(min(132, max(36, css * 0.0825))) }
    private var gap: CGFloat { T.px(min(193, max(36, css * 0.12))) }
    private var narrow: Bool { css <= 820 }
    private var solo: Bool { shell.shownPlayerView == .artwork }
    /// The text scrim's inputs, the cover at `GlowScrim.grid` and where the controls sit.
    @State private var coverPixels: [UInt8]?
    /// kept out of view state: the rect changes every frame of a resize, and redrawing would rerun the blur estimate.
    @State private var scrim = ScrimCache()
    /// settled moves only (not during a live resize), so the scrim is worked out again for them.
    @State private var controlsMoved = 0
    /// the cover is grown for the tall version.
    @State private var grown = false
    /// the loop whose picture is up is the tall one, nil while none is.
    @State private var front: Bool?
    @State private var opened = false
    private static let space = "expandedPlayer"

    var body: some View {
        let tint = Tint(hex: player.current?.tintHex)
        ZStack(alignment: .top) {
            LinearGradient(stops: GlowScrim.backdropStops(tint).map { .init(color: $0.color.color, location: $0.location) },
                           startPoint: .topLeading, endPoint: .bottomTrailing)

            BlurredArtwork(url: player.current?.artworkURL, radius: T.playerGlowBlur, oversize: T.glowOversize)
                .saturation(T.playerGlowSaturation)
                .colorMultiply(Color(white: T.playerGlowBrightness))
                .opacity(T.playerGlowOpacity)
                .frame(width: windowSize.width, height: windowSize.height)
                .clipped()
                .allowsHitTesting(false)

            DuetWash(light: shell.duetLight)

            layout

            HeadShade(extra: headExtra(tint))

            TopBand().frame(height: shell.chromeRowH)
            ZStack {
                if !narrow { ViewSwitcher(shell: shell, layerButton: !solo) }
                HStack(spacing: T.px(12)) {
                    Spacer()
                    if video.shows { CoverVideoButton(shell: shell, size: T.fullScreenButtonGlyph) }
                    FullScreenButton(shell: shell, size: T.fullScreenButtonGlyph)
                }
                .padding(.trailing, T.px(32))
            }
            .foregroundStyle(T.tOnArt.color)
            .frame(height: shell.chromeRowH)

            // Esc closes the player.
            Button("") { close() }.keyboardShortcut(.cancelAction).opacity(0).allowsHitTesting(false).frame(width: 0, height: 0)
        }
        .playerInks(tint)
        .environment(\.springPress, true)
        // the first click on an inactive window presses the control at once, as it activates the window.
        .allowsWindowActivationEvents(true)
        .coordinateSpace(.named(Self.space))
        .frame(width: windowSize.width, height: windowSize.height)
        .contentShape(Rectangle())
        .onChange(of: videoAlbum) { front = nil }
        .onChange(of: grows, initial: true) { _, now in
            withAnimation(opened ? T.ease(T.motionReveal) : nil) { grown = now }
        }
        .task { opened = true }
        .task(id: player.current?.artworkURL) {
            coverPixels = nil
            let pixels = await GlowScrim.loadPixels(player.current?.artworkURL)
            if !Task.isCancelled { coverPixels = pixels }
        }
    }

    private func headExtra(_ tint: Tint) -> Double {
        guard let coverPixels else { return 0 }
        let row = CGRect(x: 0, y: 0, width: windowSize.width, height: shell.chromeRowH)
        return GlowScrim.headAlpha(peak: GlowScrim.peak(cover: coverPixels, tint: tint, size: windowSize, rect: row, blur: T.playerGlowBlur))
    }

    private func scrimAlpha(_ tint: Tint) -> Double {
        _ = controlsMoved
        guard let coverPixels else { return 0 }
        if shell.liveResizing, let last = scrim.alpha { return last }
        let alpha = GlowScrim.alpha(peak: GlowScrim.peak(cover: coverPixels, tint: tint, size: windowSize, rect: scrim.controls, blur: T.playerGlowBlur), tint: tint)
        scrim.alpha = alpha
        return alpha
    }

    private var kind: ArtworkKind { player.station == nil ? .album : .station }
    private func close() { shell.setExpanded(false) }

    private var artColumnWidth: CGFloat {
        let room = windowSize.width - 2 * pad - gap
        return min(T.px(solo ? 420 : 412), max(T.px(260), room))
    }

    private var layout: some View {
        arranged.animation(opened ? T.ease(T.panelSlide) : nil, value: solo)
    }

    /// one layout for every tab, so the player slides between the middle and the left and the panel comes in beside it.
    @ViewBuilder private var arranged: some View {
        if narrow {
            VStack(alignment: .leading, spacing: T.px(18)) {
                playerColumn(artFraction: solo ? 1 : 0.4)
                ViewSwitcher(shell: shell, layerButton: true).frame(maxWidth: .infinity).padding(.bottom, T.px(14))
                if !solo { panel.frame(maxHeight: .infinity).transition(.opacity) }
            }
            .padding(.horizontal, T.px(26))
            .padding(.top, T.px(60))
            .padding(.bottom, T.px(20))
            .frame(maxHeight: .infinity, alignment: .top)
        } else {
            let alone = (windowSize.width - artColumnWidth) / 2
            let beside = pad + artColumnWidth + gap
            ZStack(alignment: .leading) {
                playerColumn(artFraction: 1)
                    .frame(width: artColumnWidth)
                    .frame(maxHeight: .infinity)
                    .padding(.leading, solo ? alone : pad)
                if !solo {
                    ZStack(alignment: .top) {
                        panel
                            .padding(.top, T.expandedPanelTop)
                            .padding(.bottom, T.expandedEdge)
                    }
                    .frame(width: max(0, windowSize.width - beside - pad))
                    .frame(maxHeight: .infinity)
                    .padding(.leading, beside)
                    // with the player, keeping its gap.
                    .transition(.offset(x: alone - pad).combined(with: .opacity))
                }
            }
            .frame(width: windowSize.width, height: windowSize.height, alignment: .leading)
        }
    }

    private var panel: some View {
        // its own copy, so a panel on its way out keeps what it showed.
        let view = shell.shownPlayerView
        return Swap(key: view, kind: .view) {
            if view == .lyrics {
                LyricsView(shell: shell, large: true, cssWidth: css)
            } else if view == .queue {
                QueueListView(shell: shell)
            }
        }
    }

    /// the height the tall version gets: 3:4, or what the window has between the top bar and the bottom edge.
    private var tallHeight: CGFloat {
        _ = controlsMoved
        let room = windowSize.height - shell.chromeRowH - T.expandedEdge - scrim.controls.height
        return max(artColumnWidth, min(artColumnWidth * T.coverTallRatio, room))
    }

    /// how far the grown column moves down to stay clear of the top bar.
    private var drop: CGFloat {
        grown ? max(0, shell.chromeRowH - (windowSize.height - tallHeight - scrim.controls.height) / 2) : 0
    }

    private var canGrow: Bool { !narrow && shell.expandedVideo && video.shows && video.tall && tallHeight > artColumnWidth }

    /// what's known of the playing album's video before it's here. read straight, so the button and the cover's height are
    /// right on the first frame.
    private var video: AppleArt.AlbumVideo { videoAlbum.map { AppleArt.shared.video(album: $0) } ?? .init() }

    /// grown for the tall loop once its picture is up, and back once the square one's is, so it never opens over nothing.
    /// before any picture is up it stays as it is, or opens in the chosen shape.
    private var grows: Bool { canGrow && (front ?? (opened ? grown : shell.expandedVideoTall)) }

    /// the playing album, while its video may play.
    private var videoAlbum: String? { shell.albumArt && AppleArt.motionAllowed && player.station == nil ? player.current?.albumID : nil }

    /// the album's video in the cover's place, over it, so the cover shows until its first picture.
    private func coverVideo(_ morph: CoverMorph) -> some View {
        let album = videoAlbum
        let tall = !narrow && shell.expandedVideoTall
        let box = CGSize(width: T.px(420), height: T.px(420) * (tall ? T.coverTallRatio : 1))
        return AppleArtRead(shell: shell, kind: .album, id: album, tall: tall, box: { _ in box }) { shown in
            let video = shown?.art?.video
            let loop = shell.expandedVideo ? video.flatMap { video in
                album.map { CoverLoops.Loop(album: $0, tall: video.height > video.width, video: video, still: shown?.art?.picture?.url) }
            } : nil
            CoverLoops(loop: loop, core: (shell.library as? CoreLibraryModel)?.core, playing: player.isPlaying, morph: morph, front: $front)
        }
    }

    private func toggleTall() { shell.expandedVideoTall.toggle() }

    private func playerColumn(artFraction: CGFloat) -> some View {
        VStack(spacing: 0) {
            CoverFrame(grown: grown ? 1 : 0, square: artFraction, tall: tallHeight / artColumnWidth) { size, grown in
                let width = size.width * artFraction
                ZStack {
                    // it keeps its size while the frame moves, under the loop the frame moves for.
                    ArtworkView(url: player.current?.artworkURL, kind: kind, animates: true)
                        .frame(width: width, height: grown < 1 ? width : size.height)
                        .clipShape(RoundedRectangle(cornerRadius: 0 < grown && grown < 1 ? T.rLG : 0, style: .continuous))
                    coverVideo(CoverMorph(width: width, height: size.height, grown: grown, fit: video.fit))
                }
                    .frame(width: width, height: size.height)
                    .clipShape(RoundedRectangle(cornerRadius: T.rLG, style: .continuous))
                    .shadow(T.shadowPlayerArt)
                    .scaleEffect(player.isPlaying ? 1 : T.coverPausedScale)
                    .animation(T.coverScale, value: player.isPlaying)
                    .contentShape(Rectangle())
                    .onTapGesture(perform: toggleTall)
                    .allowsHitTesting(canGrow)
                    .accessibilityElement(children: .ignore)
                    .accessibilityHidden(!canGrow)
                    .accessibilityAddTraits(.isButton)
                    .accessibilityLabel(shell.expandedVideoTall ? L("Show square video") : L("Show tall video"))
                    .accessibilityAction { toggleTall() }
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            }
            PlayerControls(shell: shell, skipSize: T.px(30), playSize: T.px(44))
                .padding(.top, T.px(22))
                // The text scrim, black and blurred, reaching `glowScrimReach` past the sides and bottom.
                .background(alignment: .top) {
                    let alpha = scrimAlpha(Tint(hex: player.current?.tintHex))
                    if alpha > 0 {
                        RoundedRectangle(cornerRadius: T.glowScrimReach, style: .continuous)
                            .fill(.black.opacity(alpha))
                            .padding(.horizontal, -T.glowScrimReach)
                            .padding(.bottom, -T.glowScrimReach)
                            .blur(radius: T.glowScrimBlur)
                            .allowsHitTesting(false)
                    }
                }
                .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .named(Self.space)) }) { [scrim] rect in
                    scrim.controls = rect
                    if !shell.liveResizing { controlsMoved += 1 }
                }
        }
        .offset(y: drop)
    }
}

/// the cover's frame, its height easing between the square and the tall loop's. laid out again on every step, so what's in it
/// moves with it.
private struct CoverFrame<Content: View>: View, Animatable {
    /// 0 for the square, 1 for the tall one.
    var grown: CGFloat
    /// heights as shares of the width.
    let square: CGFloat
    let tall: CGFloat
    @ViewBuilder let content: (CGSize, CGFloat) -> Content

    var animatableData: CGFloat { get { grown } set { grown = newValue } }

    var body: some View {
        GeometryReader { geo in content(geo.size, grown) }
            .aspectRatio(1 / (square + (tall - square) * grown), contentMode: .fit)
    }
}

/// where an album's two loops are drawn while the cover grows from one to the other. the same picture stays in place: both
/// follow the spot where they match, and the frame only shows more of it. two different pictures keep their own sizes and
/// cross-fade.
private struct CoverMorph {
    let width: CGFloat
    let height: CGFloat
    let grown: CGFloat
    let fit: AppleTallFit?

    struct Place {
        var scale: CGFloat = 1
        var offset = CGSize.zero
        var opacity = 1.0
    }

    private var matched: CGFloat { fit.map { CGFloat($0.scale) } ?? 1 }
    /// the tall one is cut from the square one, so the square one fills the frame and the tall one fades in over it. else
    /// the tall one fills it and the square one fades away.
    private var squareFills: Bool { matched < T.coverFitWhole }

    func above(tall: Bool) -> Bool { tall == squareFills }

    func place(tall: Bool) -> Place {
        let fade = Double(min(1, grown / T.coverFadeShare))
        let scale = matched + (1 - matched) * grown
        let shift = CGSize(width: (fit?.x ?? 0) * width, height: (fit?.y ?? 0) * width)
        let left = 1 - grown
        let offset = CGSize(width: shift.width * left, height: shift.height * left)
        // the one underneath is drawn large enough to reach every edge of the frame from where it's moved to.
        if tall {
            func reach(_ frame: CGFloat, _ own: CGFloat, _ by: CGFloat) -> CGFloat { (frame + 2 * abs(by)) / max(1, own) }
            let least = max(reach(width, width, offset.width), reach(height, width * T.coverTallRatio, offset.height))
            return Place(scale: squareFills ? scale : max(scale, least), offset: offset, opacity: squareFills ? fade : 1)
        }
        func reach(_ frame: CGFloat, _ shift: CGFloat) -> CGFloat { (frame - 2 * abs(shift) * left) / max(1, width - 2 * abs(shift)) }
        let least = max(reach(width, shift.width), reach(height, shift.height))
        let drawn = squareFills ? max(scale / matched, least) : scale / matched
        return Place(scale: drawn, offset: CGSize(width: offset.width - shift.width * drawn, height: offset.height - shift.height * drawn), opacity: squareFills ? 1 : 1 - fade)
    }
}

/// an album's loop video over its cover in the full screen player, square or tall. one shape takes the other's place as
/// `CoverMorph` says, once its picture is up and at the same moment of the loop. another album's fades in, and one with
/// nothing after it fades out over the cover.
private struct CoverLoops: View {
    struct Loop: Equatable {
        let album: String
        let tall: Bool
        var video: AppleMotionVideo
        var still: URL?
        /// fades in, unlike one already there when the player opens.
        var fades = false
        /// the other shape's key, whose place in the loop it takes over.
        var joins: String?
        /// its player's place, one for each shape, so one fades in over the other.
        var key: String { "\(tall ? "full-tall" : "full"):\(album)" }
    }

    let loop: Loop?
    let core: NaviaCore?
    let playing: Bool
    let morph: CoverMorph
    /// the loop whose picture is up is the tall one, nil while none is.
    @Binding var front: Bool?
    /// the one wanted last, after the other shape until that's replaced.
    @State private var shown: [Loop] = []
    /// the keys of those with a picture.
    @State private var up: Set<String> = []
    /// counts the changes, so an older one's end is dropped.
    @State private var turn = 0
    @State private var opened = false

    var body: some View {
        ZStack {
            if let core {
                ForEach(shown, id: \.key) { loop in
                    let changing = shown.count > 1 && front == shown.last?.tall
                    let waiting = shown.count > 1 && !changing && loop == shown.last
                    let place = changing ? morph.place(tall: loop.tall) : .init(opacity: waiting ? 0 : 1)
                    let own = morph.width * (loop.tall ? T.coverTallRatio : 1)
                    MotionVideo(key: loop.key, video: loop.video, core: core, still: loop.still, fade: loop.joins == nil ? T.motionReveal : 0, reveal: loop.fades || loop.joins != nil,
                                playing: playing, joins: loop.joins) { pictureUp(loop.key) }
                        .frame(width: morph.width, height: changing ? own : max(own, morph.height))
                        .scaleEffect(place.scale)
                        .offset(place.offset)
                        .opacity(place.opacity)
                        .zIndex(morph.above(tall: loop.tall) ? 1 : 0)
                        .transition(.asymmetric(insertion: .identity, removal: shown.count > 1 ? .identity : .opacity))
                }
            }
        }
        .onChange(of: loop, initial: true) { _, next in take(next) }
        .task { opened = true }
    }

    private func take(_ next: Loop?) {
        guard var next else {
            withAnimation(T.ease(T.motionReveal)) { shown = [] }
            up = []
            front = nil
            return
        }
        // what plays stays, unless another shape or a sharper variant comes.
        if let last = shown.last, last.album == next.album, last.tall == next.tall, last.video.width > next.video.width { return }
        if let at = shown.firstIndex(where: { $0.key == next.key }) {
            shown[at].video = next.video
            shown[at].still = next.still
            // turned around before the other shape had gone.
            if at < shown.count - 1 {
                shown.append(shown.remove(at: at))
                // one already there when the player opened never said it's up.
                if front == nil || up.contains(next.key) { pictureUp(next.key) }
            }
            return
        }
        if let last = shown.last, last.album == next.album {
            next.joins = last.key
            shown = [last, next]
        } else {
            next.fades = opened
            up = []
            withAnimation(T.ease(T.motionReveal)) { shown = [next] }
        }
    }

    /// the cover changes over to the loop wanted last once its picture is up, and the other shape goes after that. one
    /// fading in over the cover covers it first.
    private func pictureUp(_ key: String) {
        up.insert(key)
        guard let last = shown.last, last.key == key else { return }
        turn += 1
        let mine = turn
        let alone = shown.count == 1
        if !alone || !last.fades { front = last.tall }
        guard !alone || last.fades else { return }
        Task {
            try? await Task.sleep(for: .seconds(T.motionReveal))
            guard turn == mine, shown.last?.key == key else { return }
            front = last.tall
            shown.removeFirst(shown.count - 1)
            up = [key]
        }
    }
}
