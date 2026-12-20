import NaviaCoreFFI
import SwiftUI

/// a station's picture: the server's cover for it, else its homepage's icon, else the radio glyph.
struct StationArt: View {
    let station: RadioStation
    let side: CGFloat
    var radius: CGFloat = T.rSM

    var body: some View {
        ArtworkView(url: station.artURL, kind: .station, size: CGSize(width: side, height: side))
            .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
    }
}

/// the playing or last played station, big: ON AIR, PAUSED or LAST PLAYED, the song the stream names, and its controls.
struct OnAirCard: View {
    let shell: ShellModel
    let station: RadioStation

    var body: some View {
        let player = shell.player
        let on = player.station == station
        let playing = on && player.isPlaying
        let now = on ? player.stationNow : nil
        let tint = station.artURL.flatMap { CoreArt.shared.tint(for: $0) }.flatMap(RGBA.init(hex:)) ?? T.tintFallback
        HStack(spacing: T.stationHeroPad) {
            StationArt(station: station, side: T.stationHeroArt).artShadow()
            VStack(alignment: .leading, spacing: T.stationHeroLineGap) {
                HStack(spacing: T.stationHeroLineGap) {
                    if playing { Circle().fill(T.stationOnAir.color).frame(width: T.stationLiveDot, height: T.stationLiveDot) }
                    Text(on ? (playing ? L("On Air") : L("Paused")) : L("Last Played")).textCase(.uppercase)
                        .font(.navia(T.textSM, T.labelWeight)).tracking(0.03 * T.textSM).foregroundStyle(T.t2.color)
                }
                Text(station.name).font(.navia(T.stationHeroTitle, T.titleWeight)).lineLimit(1).fullTextHelp(station.name)
                if playing, let title = now?.title {
                    Label(title, systemImage: "music.note").font(.navia(T.textLG, T.emphasisWeight)).lineLimit(1).fullTextHelp(title)
                }
                let facts = StationList.facts(now ?? player.stationFacts[station.url], host: station.homeHost)
                if !facts.isEmpty {
                    Text(facts).font(.navia(T.textMD)).foregroundStyle(T.t2.color).lineLimit(1).fullTextHelp(facts)
                }
                HStack(spacing: T.barToolGap) {
                    GlassGroup {
                        TextPillButton(symbol: playing ? "pause.fill" : "play.fill", title: playing ? L("Pause") : L("Play"), key: "OnAirPlay") {
                            if on { player.togglePlayPause() } else { player.playStation(station) }
                        }
                        if on {
                            GlassDivider()
                            IconButton(symbol: "stop.fill", label: L("Stop Station"), inGlass: true) { player.stopStation() }
                        }
                    }
                    if let home = station.homePageURL.flatMap(URL.init(string:)) {
                        GlassGroup { TextPillButton(symbol: "arrow.up.right", title: L("Homepage"), key: "Homepage") { NSWorkspace.shared.open(home) } }
                            .help(home.absoluteString)
                    }
                }
                .padding(.top, T.stationHeroLineGap)
            }
            Spacer(minLength: 0)
        }
        .padding(T.stationHeroPad)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background {
            ZStack {
                tint.mixed(with: RGBA(0, 0, 0), amount: T.stationHeroShade).color
                BlurredArtwork(url: station.artURL, radius: T.heroGlowBlur, oversize: T.glowOversize)
                    .saturation(T.heroGlowSaturation)
                    .opacity(T.heroGlowOpacity)
            }
            .clipped()
        }
        .clipShape(RoundedRectangle(cornerRadius: T.rLG, style: .continuous))
        .hoverMenu { StationMenu.entries(station, shell: shell) }
        .padding(.horizontal, T.gutter)
    }
}

/// every station as a row, grouped by a shared name or homepage, narrowed by the page's search.
struct StationList: View {
    let shell: ShellModel
    let stations: [RadioStation]
    @Binding var query: String

    private struct Rows: Identifiable {
        let id: Int
        let name: String?
        let rows: [(station: RadioStation, name: String)]
    }

    var body: some View {
        let groups = Self.groups(stations)
        let needle = SearchNeedle(query)
        let shown = groups.compactMap { group -> Rows? in
            let rows = group.rows.filter { needle.matches(any: [$0.station.name, $0.station.homeHost ?? ""]) }
            return rows.isEmpty ? nil : Rows(id: group.id, name: group.name, rows: rows)
        }
        let named = groups.contains { $0.name != nil }
        VStack(alignment: .leading, spacing: T.shelfHeadGap) {
            HStack(spacing: T.shelfHeadGap) {
                ShelfHead(title: L("Stations"), note: Ln("{count} station", "{count} stations", stations.count))
                SearchPill(placeholder: L("Search Stations"), text: $query, accent: shell.theme.accent).padding(.trailing, T.gutter)
            }
            if shown.isEmpty {
                EmptyStateView(symbol: "magnifyingglass", title: L("No stations match"), hint: L("No stations match “{query}”.", ["query": query]),
                               compact: true, actionTitle: L("Clear")) { query = "" }
            }
            VStack(alignment: .leading, spacing: 0) {
                ForEach(shown) { group in
                    if groups.count > 1 {
                        HStack(spacing: T.splitRowGap) {
                            if group.name != nil, let first = group.rows.first?.station, first.artURL != nil {
                                StationArt(station: first, side: T.stationGroupIcon)
                            }
                            Text(group.name ?? (named ? L("Other Stations") : L("Stations"))).font(.navia(T.textLG, T.headingWeight))
                            Text("\(group.rows.count)").font(.navia(T.textMD)).foregroundStyle(T.t3.color)
                        }
                        .padding(.top, T.stationGroupTop)
                        .padding(.bottom, T.stationGroupBottom)
                    }
                    ForEach(Array(group.rows.enumerated()), id: \.element.station.id) { index, row in
                        StationRow(shell: shell, station: row.station, name: row.name, last: index == group.rows.count - 1)
                    }
                }
            }
            .padding(.horizontal, T.gutter)
        }
        #if DEBUG
        .onAppear { let binding = $query; StationsDebug.setQuery = { binding.wrappedValue = $0 } }
        #endif
    }

    /// genre, format, bit rate and host, as far as the stream and the server say.
    static func facts(_ now: StationNow?, host: String?) -> String {
        [now?.genre, now?.format, now?.bitrateKbps.map { L("{n} kbps", ["n": "\($0)"]) }, host].compactMap { $0 }.joined(separator: " • ")
    }

    private static func groups(_ stations: [RadioStation]) -> [Rows] {
        stationGroups(names: stations.map(\.name), homepages: stations.map(\.homePageURL)).enumerated().map { index, group in
            Rows(id: index, name: group.name, rows: zip(group.members, group.shortNames).compactMap { member, name in
                stations.indices.contains(Int(member)) ? (station: stations[Int(member)], name: name) : nil
            })
        }
    }
}

private struct StationRow: View {
    let shell: ShellModel
    let station: RadioStation
    let name: String
    let last: Bool

    var body: some View {
        let player = shell.player
        let on = player.station == station
        let line = on ? (player.isPlaying ? player.stationNow?.title ?? L("Playing now") : L("Paused")) : station.homeHost ?? L("Internet radio")
        let genre = (on ? player.stationNow : nil)?.genre ?? player.stationFacts[station.url]?.genre
        SplitItem(on: on, last: last, title: name, subtitle: line, detail: genre, action: {
            if on { player.togglePlayPause() } else { player.playStation(station) }
        }) {
            StationArt(station: station, side: T.splitArt)
        }
        .hoverMenu { StationMenu.entries(station, shell: shell) }
        .accessibilityLabel(on && player.isPlaying ? L("Pause {title}", ["title": station.name]) : L("Play {title}", ["title": station.name]))
    }
}

#if DEBUG
/// lets CoreCheck's `stationQuery` type into the Radio page's search.
@MainActor enum StationsDebug {
    static var setQuery: ((String) -> Void)?
}
#endif
