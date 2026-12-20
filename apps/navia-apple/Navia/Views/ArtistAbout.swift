import NaviaCoreFFI
import SwiftUI

/// What an artist's About sheet shows, from what the server has. Nil when there's nothing, which hides the
/// header's info button.
struct ArtistAbout {
    static let genresShown = 3

    let facts: [(label: String, value: String)]
    let genres: [String]
    let bio: String
    let ids: [(label: String, value: String)]

    @MainActor static func of(_ artist: ArtistRow, shell: ShellModel) -> ArtistAbout? {
        var facts: [(label: String, value: String)] = []
        var ids: [(label: String, value: String)] = []
        if let a = (shell.library as? CoreLibraryModel)?.core?.artistDetails(id: artist.id) {
            if let n = a.albumCount, n > 0 { facts.append((L("Albums"), fmtInt(Int(n)))) }
            if a.songCount > 0 { facts.append((L("Songs"), fmtInt(Int(a.songCount)))) }
            let roles = a.roles.filter { $0 != "maincredit" }.sorted { GetInfoLayer.roleRank($0) < GetInfoLayer.roleRank($1) }
            if !roles.isEmpty { facts.append((roles.count > 1 ? L("Roles") : L("Role"), roles.map { GetInfoLayer.roleName($0, count: 1) }.joined(separator: ", "))) }
            if a.playCount > 0 { facts.append((L("Plays"), fmtInt(Int(a.playCount)))) }
            if let mb = a.musicBrainzId { ids.append((L("MusicBrainz Artist"), mb)) }
            ids.append((L("ID"), a.id))
        }
        var counts: [(genre: String, n: Int)] = []
        for album in shell.library.albums(for: artist) {
            let genre = album.genre.trimmingCharacters(in: .whitespaces)
            guard !genre.isEmpty else { continue }
            if let i = counts.firstIndex(where: { $0.genre == genre }) { counts[i].n += 1 } else { counts.append((genre, 1)) }
        }
        // Most common first. Ties keep the albums' order.
        let genres = counts.enumerated().sorted { ($0.element.n, -$0.offset) > ($1.element.n, -$1.offset) }.prefix(genresShown).map(\.element.genre)
        let bio = artist.bio
        guard !facts.isEmpty || !genres.isEmpty || !bio.isEmpty || !ids.isEmpty else { return nil }
        return ArtistAbout(facts: facts, genres: Array(genres), bio: bio, ids: ids)
    }
}

/// the artist's About sheet, with the photo, name, facts, genre chips and biography. where Apple has its own picture of
/// the artist, that takes the photo's place, as Apple's sheet shows it, and the sheet takes its color.
struct ArtistAboutLayer: View {
    let id: String
    let shell: ShellModel
    @State private var choice = PortraitChoice()
    @State private var portrait: ApplePortrait?
    @Environment(\.displayScale) private var scale

    /// chosen when the sheet opens, so its picture never swaps.
    private final class PortraitChoice {
        var made = false
        var known: ApplePortrait?
    }

    var body: some View {
        if let artist = shell.library.artist(id: id) {
            let about = ArtistAbout.of(artist, shell: shell)
            let core = (shell.library as? CoreLibraryModel)?.core
            let known = portraitKnown(core)
            let tone = (portrait?.toneHex ?? known?.toneHex).map { PageTone.of(hex: $0, color: .own) }
            let ink = tone?.ink ?? .neutral
            let art: AboutArt? = known != nil ? .portrait(SheetPortrait(image: portrait?.image)) : artist.photoURL.map { .artwork($0, .artist) }
            AboutSheet(title: artist.name, art: art, tone: tone, shell: shell) {
                if let about {
                    if !about.facts.isEmpty {
                        Grid(alignment: .topLeading, horizontalSpacing: T.dialogPad, verticalSpacing: T.dialogGap) {
                            ForEach(Array(stride(from: 0, to: about.facts.count, by: 2)), id: \.self) { i in
                                GridRow {
                                    fact(about.facts[i], ink: ink)
                                    if i + 1 < about.facts.count { fact(about.facts[i + 1], ink: ink) } else { Color.clear.frame(height: 1) }
                                }
                            }
                        }
                    }
                    if !about.genres.isEmpty {
                        VStack(alignment: .leading, spacing: T.sheetLabelGap) {
                            Text(about.genres.count > 1 ? L("Genres") : L("Genre")).font(.navia(T.textSM)).foregroundStyle(ink.t2.color)
                            HStack(spacing: T.dialogActionsGap) {
                                ForEach(about.genres, id: \.self) { genre in
                                    ActionButton(title: genre, small: true) { shell.go(.songs(genre: genre)) }
                                }
                            }
                        }
                    }
                    if !about.bio.isEmpty {
                        VStack(alignment: .leading, spacing: T.sheetLabelGap) {
                            Text(L("About")).font(.navia(T.textSection, T.sectionWeight))
                            AboutBody(text: about.bio, ink: shell.theme.linkInk)
                        }
                    }
                    if !about.ids.isEmpty {
                        VStack(alignment: .leading, spacing: T.dialogGap) {
                            ForEach(about.ids, id: \.label) { id in
                                HStack(alignment: .bottom, spacing: T.px(8)) {
                                    fact(id, ink: ink, size: T.textSM).textSelection(.enabled)
                                    CopyButton(text: id.value, label: id.label, shell: shell)
                                }
                            }
                        }
                    }
                }
            }
            .task(id: id) {
                if known != nil, let core { portrait = await core.applePortrait(id: id, sidePx: UInt32((T.sheetW * scale).rounded())) }
            }
        }
    }

    private func portraitKnown(_ core: NaviaCore?) -> ApplePortrait? {
        if !choice.made, let core {
            choice.made = true
            if shell.artistArt { choice.known = core.applePortraitKnown(id: id) }
        }
        return shell.artistArt ? choice.known : nil
    }

    private func fact(_ f: (label: String, value: String), ink: PageInk, size: CGFloat = T.textMD) -> some View {
        VStack(alignment: .leading, spacing: T.px(2)) {
            Text(f.label).font(.navia(T.textSM)).foregroundStyle(ink.t2.color)
            Text(f.value).font(.navia(size)).foregroundStyle(T.t1.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
