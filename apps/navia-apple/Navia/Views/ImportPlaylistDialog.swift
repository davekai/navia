import SwiftUI

struct ImportPlaylistLayer: View {
    let flow: PlaylistImportFlow
    let shell: ShellModel

    var body: some View {
        switch flow.step {
        case .link:
            if let spotify = shell.library.spotify, spotify.isOn {
                AccountImportSheet(flow: flow, spotify: spotify, shell: shell)
            } else {
                ImportLinkStep(flow: flow, shell: shell)
            }
        case .sheet: if let playlist = flow.playlist { ImportMatchStep(flow: flow, playlist: playlist, shell: shell) }
        }
    }
}

private struct ImportLinkStep: View {
    @Bindable var flow: PlaylistImportFlow
    let shell: ShellModel

    var body: some View {
        DialogLayer(title: L("Import Playlists"), dismiss: { shell.closeImport() }) {
            DialogField(label: L("Link"), placeholder: L("Paste a playlist link"), text: $flow.text,
                        accent: shell.theme.accent, icon: AnyView(ImportLinkIcon(flow: flow)), invalid: flow.error != nil, disabled: flow.reading, autoFocus: true,
                        onSubmit: go, onEscape: { shell.closeImport() })
            if let error = flow.error {
                DialogNote(text: error, tone: .error)
            } else {
                ImportSources()
            }
            if let spotify = shell.library.spotify { SpotifyConnectOffer(spotify: spotify) }
            DialogActions {
                ActionButton(title: L("Cancel")) { shell.closeImport() }
                ActionButton(title: L("Import"), kind: .prominent(tint: shell.theme.accent), enabled: !flow.reading && !flow.text.trimmingCharacters(in: .whitespaces).isEmpty,
                             busy: flow.reading, action: go)
            }
        }
        .onChange(of: flow.text) { old, new in
            if new.count > old.count + 1, ImportLinkGuess.read(new) != nil { go() }
        }
        .onChange(of: shell.dialogSubmit) { go() }
    }

    private func go() { flow.go() }
}

struct ImportLinkIcon: View {
    let flow: PlaylistImportFlow
    var body: some View {
        if let guess = flow.guess {
            ServiceMark(service: guess.service.name)
        } else {
            Image(systemName: "link").font(.system(size: T.importLinkGlyph))
        }
    }
}

struct ImportSources: View {
    var body: some View {
        HStack(spacing: T.sheetSectionGap) {
            source("Deezer", L("Deezer playlists"))
            source("Spotify", L("Spotify playlists"))
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(L("Supported links"))
    }

    private func source(_ mark: String, _ text: String) -> some View {
        HStack(spacing: T.serviceMarkGap) {
            ServiceMark(service: mark)
            Text(text).font(.navia(T.textSM)).foregroundStyle(T.t2.color)
        }
    }
}

private struct ImportMatchStep: View {
    @Bindable var flow: PlaylistImportFlow
    let playlist: SourcePlaylistInfo
    let shell: ShellModel

    private var canMake: Bool { !flow.found.isEmpty || !flow.unsure.isEmpty }

    var body: some View {
        DialogSheet(dismiss: { shell.closeImport() }) {
            SheetHead(kind: L("{service} Playlist", ["service": playlist.service.name]), title: playlist.title, mark: playlist.service.name,
                      art: ArtworkView(url: playlist.pictureURL).clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))) {
                Text(playlist.creator.isEmpty ? songCount(playlist.total) : "\(L("By {name}", ["name": playlist.creator])) • \(songCount(playlist.total))")
            }
        } content: {
            VStack(alignment: .leading, spacing: 0) {
                if flow.matched && canMake { form.padding(.bottom, T.sheetSectionGap) }
                status.padding(.bottom, T.sheetLabelGap)
                if flow.matched, flow.shortRead { shortfall.padding(.bottom, T.sheetLabelGap) }
                if let problem = flow.matchProblem { ErrorText(text: problem).padding(.bottom, T.sheetLabelGap) }
                songs
            }
        } actions: {
            if flow.matched && !canMake {
                ActionButton(title: L("Close"), kind: .prominent(tint: shell.theme.accent)) { shell.closeImport() }
            } else {
                ActionButton(title: L("Cancel"), enabled: !flow.creating) { shell.closeImport() }
                ActionButton(title: flow.creating ? L("Creating…") : L("Create Playlist"), kind: .prominent(tint: shell.theme.accent), enabled: flow.canCreate, action: create)
                    .help(flow.matched && flow.name.trimmingCharacters(in: .whitespaces).isEmpty ? L("Add a name to create") : "")
            }
        }
        .onChange(of: shell.dialogSubmit) { create() }
    }

    private var form: some View {
        VStack(alignment: .leading, spacing: T.dialogGap) {
            DialogField(label: L("Name"), placeholder: L("Playlist Name"), text: $flow.name, accent: shell.theme.accent, autoFocus: true,
                        onSubmit: create, onEscape: { shell.closeImport() })
            if flow.nameTaken { DialogNote(text: L("You already have a playlist with this name.")) }
            DialogField(label: L("Description"), placeholder: L("Optional"), text: $flow.description, accent: shell.theme.accent,
                        onSubmit: create, onEscape: { shell.closeImport() })
            DialogSwitch(label: L("Public"), hint: L("Other people on this server can see it."), isOn: $flow.isPublic, accent: shell.theme.accent)
            ImportSyncSwitch(isOn: $flow.sync, service: playlist.service.name, accent: shell.theme.accent)
            if let problem = flow.createProblem { ErrorText(text: problem) }
        }
    }

    private var status: some View {
        HStack(spacing: T.importStatusGap) {
            if !flow.matched && flow.matchProblem == nil { Spinner(side: T.importSpinner) }
            Text(statusText).font(.navia(T.textMD, T.strongWeight).monospacedDigit()).foregroundStyle(T.t1.color)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.updatesFrequently)
    }

    private var statusText: String {
        if flow.matched { return foundText(flow.found.count, flow.total) }
        if let lookups = flow.lookups { return L("Looking up {done} of {total} songs on Deezer…", ["done": fmtInt(lookups.done), "total": fmtInt(lookups.of)]) }
        return L("Matching {checked} of {total}…", ["checked": fmtInt(flow.checked), "total": fmtInt(flow.total)])
    }

    private var shortfall: some View {
        let limited = switch playlist.shortfall { case .limited: true; default: false }
        let read = ["read": fmtInt(flow.total), "total": fmtInt(playlist.total)]
        return HStack(spacing: T.importRowGap) {
            Text(limited ? L("Read {read} of {total} (Spotify is limiting reads right now; try again later)", read)
                         : L("Read {read} of {total} ({service} didn’t send the rest)", read.merging(["service": playlist.service.name]) { a, _ in a }))
                .font(.navia(T.textSM)).foregroundStyle(T.t3.color).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            TextPillButton(symbol: "arrow.triangle.2.circlepath", title: L("Retry"), disabled: flow.reading) { flow.retry() }
        }
    }

    @ViewBuilder private var songs: some View {
        if !flow.matched {
            StillSongRows(songs: flow.soFar.map { row in row.song.map(StillSong.init) ?? missing(row.track) })
        } else {
            let found = flow.found
            let unsure = flow.unsure
            let gone = flow.missing.map(missing)
            VStack(alignment: .leading, spacing: T.dialogGap) {
                if !found.isEmpty { StillSongRows(songs: found.map { StillSong($0.song) }) }
                if !unsure.isEmpty {
                    DialogDisclosure(label: Ln("{count} unsure match", "{count} unsure matches", unsure.count)) {
                        DialogNote(text: L("These might be other versions. Tick the ones to add."))
                        StillSongRows(songs: unsure.map { StillSong($0.song) }) { song in
                            if let index = unsure.first(where: { $0.song.id == song.id })?.track.index {
                                Checkbox(checked: flow.takeUnsure.contains(index), theme: shell.theme, label: L("Add {name}", ["name": song.title])) { on in
                                    if on { flow.takeUnsure.insert(index) } else { flow.takeUnsure.remove(index) }
                                }
                            }
                        }
                    }
                }
                if !gone.isEmpty {
                    if found.isEmpty && unsure.isEmpty {
                        StillSongRows(songs: gone)
                    } else {
                        DialogDisclosure(label: Ln("{count} not in the library", "{count} not in the library", gone.count)) { StillSongRows(songs: gone) }
                    }
                }
            }
        }
    }

    private func missing(_ track: ImportTrackInfo) -> StillSong {
        StillSong(id: "source-\(track.index)", title: track.title, artist: track.artists.joined(separator: ", "), album: track.album, duration: track.duration, dimmed: true)
    }

    private func create() {
        flow.create { made, name, count in
            shell.closeImport()
            shell.library.sources?.changed()
            shell.go(.playlist(made.id))
            if let why = made.coverProblem {
                shell.showToast(L("Created {name}, but couldn’t set its cover: {reason}", ["name": name, "reason": why]))
            } else {
                shell.showToast(Ln("Created {name} with {count} song", "Created {name} with {count} songs", count, ["name": name]))
            }
        }
    }
}

struct ImportSyncSwitch: View {
    @Binding var isOn: Bool
    let service: String
    let accent: RGBA

    var body: some View {
        DialogSwitch(label: L("Keep in sync"), hint: isOn ? importSyncHint(service) : L("Off: imports a copy once, with no link to {service}.", ["service": service]),
                     isOn: $isOn, accent: accent)
    }
}

func importSyncHint(_ service: String) -> String {
    L("Adds songs that are new on {service} when you update. Songs you remove here aren’t added back.", ["service": service])
}

func foundText(_ found: Int, _ total: Int) -> String {
    if found == total { return Ln("The song was found", "All {count} songs found", total) }
    if found == 0 { return Ln("The song isn’t in the library", "None of the {count} songs are in the library", total) }
    return L("{found} of {total} songs found", ["found": fmtInt(found), "total": fmtInt(total)])
}
