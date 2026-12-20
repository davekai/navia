import SwiftUI

struct ArtistPickCard: View {
    let shell: ShellModel
    @State private var picked: [ArtistRow] = []
    @State private var pinned: [ArtistRow] = []
    @State private var query = ""
    @State private var found: [ArtistRow]? = nil
    @State private var pages = 1
    @Environment(\.pageContext) private var ctx

    var body: some View {
        let offer = shell.library.artistOffer()
        let usable = max(tile, ctx.gridWidth - 2 * (ctx.gutter + T.pickCardPad))
        let fit = gridFit(width: usable, cell: tile, gap: T.pickGap)
        let wanted = T.pickPage * pages
        let shown = (wanted + fit.columns - 1) / fit.columns * fit.columns
        let pinnedIDs = Set(pinned.map(\.id))
        let searching = !trimmed.isEmpty
        let rest = offer.filter { !pinnedIDs.contains($0.id) }
        let room = max(0, shown - pinned.count)
        let artists: [ArtistRow] = searching ? (found ?? []) : pinned + Array(rest.prefix(room))
        VStack(alignment: .leading, spacing: T.shelfHeadGap) {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .center, spacing: T.dialogActionsGap) {
                    heading.frame(minWidth: T.pickHeadMin, idealWidth: T.pickHeadMin, maxWidth: .infinity, alignment: .leading)
                    controls
                }
                VStack(alignment: .leading, spacing: T.shelfHeadGap) {
                    heading
                    HStack(spacing: T.dialogActionsGap) { controls }
                }
            }
            if searching && found?.isEmpty == true {
                Text(L("No matches")).font(.navia(T.textMD)).foregroundStyle(T.t2.color)
            } else {
                grid(artists, columns: fit.columns, width: fit.width)
            }
            if !searching && rest.count > room {
                ActionButton(title: L("Show More"), compact: true) { pages += 1 }
                    .frame(maxWidth: .infinity)
            }
        }
        .padding(T.pickCardPad)
        .frame(maxWidth: .infinity, alignment: .leading)
        .panelPlain(radius: T.rLG)
        .padding(.horizontal, ctx.gutter)
        .task(id: trimmed) {
            guard !trimmed.isEmpty else { found = nil; return }
            let hits = await shell.library.searchResults(trimmed, sort: .relevance, favoritesOnly: false, limit: nil).artists
            if !Task.isCancelled { found = hits }
        }
    }

    private var heading: some View { SectionHeading(title: L("Pick a few artists you like"), note: note) }

    @ViewBuilder private var controls: some View {
        SearchPill(placeholder: L("Search Artists"), text: $query, accent: shell.theme.accent)
        ActionButton(title: L("Not now"), compact: true) { later() }
        ActionButton(title: L("Done"), kind: .prominent(tint: shell.theme.accent), compact: true, enabled: !picked.isEmpty) { done() }
    }

    private var tile: CGFloat { T.pickPhoto + 2 * (T.pickRing + T.pickRingGap) }

    private var trimmed: String { query.trimmingCharacters(in: .whitespaces) }

    private var note: String {
        switch picked.count {
        case 0: L("They shape your mixes, For You and Autoplay until you've played more.")
        case ..<T.pickSuggest: Ln("{count} picked. A few more make better mixes.", "{count} picked. A few more make better mixes.", picked.count)
        default: Ln("{count} picked. Done starts your mixes from them.", "{count} picked. Done starts your mixes from them.", picked.count)
        }
    }

    private func grid(_ artists: [ArtistRow], columns: Int, width: CGFloat) -> some View {
        let rows = (artists.count + columns - 1) / columns
        return VStack(alignment: .leading, spacing: T.pickGap) {
            ForEach(0..<rows, id: \.self) { row in
                HStack(alignment: .top, spacing: T.pickGap) {
                    ForEach(artists[row * columns..<min(row * columns + columns, artists.count)]) { artist in
                        ArtistPickTile(artist: artist, width: width, picked: picked.contains { $0.id == artist.id }, accent: shell.theme.accent,
                                       onAccent: shell.theme.onAccent) { toggle(artist) }
                    }
                }
            }
        }
    }

    private func toggle(_ artist: ArtistRow) {
        if let at = picked.firstIndex(where: { $0.id == artist.id }) {
            picked.remove(at: at)
            return
        }
        picked.append(artist)
        let inGrid = shell.library.artistOffer().prefix(T.pickPage * pages).contains { $0.id == artist.id }
        if !trimmed.isEmpty && !inGrid && !pinned.contains(where: { $0.id == artist.id }) { pinned.append(artist) }
    }

    private func done() {
        shell.library.saveArtistPicks(picked)
        shell.showToast(L("Your mixes are on the way"))
    }

    private func later() { shell.library.artistPicksLater() }
}

private struct ArtistPickTile: View {
    let artist: ArtistRow
    let width: CGFloat
    let picked: Bool
    let accent: RGBA
    let onAccent: RGBA
    let toggle: () -> Void

    var body: some View {
        let photo = width - 2 * (T.pickRing + T.pickRingGap)
        Button(action: toggle) {
            VStack(spacing: T.cardTextGap) {
                ArtworkView(url: artist.photoURL, kind: .artist, size: .square(photo))
                    .clipShape(Circle())
                    .padding(T.pickRing + T.pickRingGap)
                    .overlay { Circle().strokeBorder(accent.color, lineWidth: T.pickRing).opacity(picked ? 1 : 0) }
                    .overlay(alignment: .bottomTrailing) { check(photo) }
                Text(artist.name).font(.navia(T.textMD, picked ? T.strongWeight : T.emphasisWeight)).foregroundStyle((picked ? T.tEm : T.t1).color)
                    .lineLimit(1).frame(width: width).fullTextHelp(artist.name)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .frame(width: width)
        .animation(T.pickSpring, value: picked)
        .accessibilityLabel(artist.name)
        .accessibilityAddTraits(picked ? .isSelected : [])
    }

    private func check(_ photo: CGFloat) -> some View {
        Image(systemName: "checkmark").font(.system(size: T.pickCheckGlyph, weight: T.glyphWeight)).foregroundStyle(onAccent.color)
            .frame(width: T.pickCheck, height: T.pickCheck)
            .background(Circle().fill(accent.color))
            .background(Circle().fill(T.panel.color).padding(-T.pickRingGap))
            .offset(x: -photo * T.pickCheckInset, y: -photo * T.pickCheckInset)
            .scaleEffect(picked ? 1 : T.pickCheckFrom)
            .opacity(picked ? 1 : 0)
    }
}
