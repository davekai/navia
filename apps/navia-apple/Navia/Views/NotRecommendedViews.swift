import SwiftUI
import NaviaCoreFFI

extension ShellModel {
    func notRecommendedEntry(song: SongRow) -> MenuEntry? {
        notRecommendedEntry(.song, id: song.id, name: song.title, title: L("Suggest Less"))
    }

    func notRecommendedEntry(artist: ArtistRow) -> MenuEntry? {
        notRecommendedEntry(.artist, id: artist.id, name: artist.name, title: L("Suggest Less"))
    }

    private func notRecommendedEntry(_ kind: NotRecommendedItem, id: String, name: String, title: String) -> MenuEntry? {
        guard let list = library.notRecommended else { return nil }
        return MenuEntry(title: title, checked: list.contains(kind, id), symbol: "hand.thumbsdown") { [weak self] in
            self?.toggleRecommending(kind, id: id, name: name)
        }
    }
}

struct NotRecommendedSettingsRow: View {
    let shell: ShellModel

    var body: some View {
        if let list = shell.library.notRecommended {
            SettingsLinkRow(label: L("Suggested less"), hint: L("Songs and artists you asked to hear less of."),
                            value: list.rows.isEmpty ? nil : fmtInt(list.rows.count)) { shell.openNotRecommended() }
        }
    }
}

struct NotRecommendedLayer: View {
    let list: NotRecommendedModel
    let shell: ShellModel

    var body: some View {
        DialogSheet(dismiss: { shell.closeNotRecommended() }) {
            VStack(alignment: .leading, spacing: T.px(6)) {
                DialogTitle(text: L("Suggested Less"))
                DialogText(text: L("Navia keeps these out of Autoplay, radio, mixes and Home. You can still play them yourself."))
            }
        } content: {
            if list.rows.isEmpty {
                EmptyStateView(symbol: "hand.thumbsdown", title: L("Nothing here"),
                               hint: L("Choose Suggest Less in a song's or an artist's menu."), compact: true)
                    .frame(maxWidth: .infinity)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(list.rows.enumerated()), id: \.element.key) { index, row in
                        if index > 0 { Rectangle().fill(T.line.color).frame(height: 1) }
                        line(row)
                    }
                }
            }
        } actions: {
            ActionButton(title: L("Done"), kind: .prominent(tint: shell.theme.accent)) { shell.closeNotRecommended() }
        }
    }

    private func line(_ row: NotRecommendedRow) -> some View {
        HStack(spacing: T.px(16)) {
            DialogRowText(name: row.name) { Text(row.kind == .song ? row.artist : L("Artist")).lineLimit(1) }
            ActionButton(title: L("Remove"), small: true) { shell.allowRecommending(row.kind, id: row.id) }
                .accessibilityLabel(L("Remove {name}", ["name": row.name]))
        }
        .padding(.vertical, T.infoRowPadY)
    }
}
