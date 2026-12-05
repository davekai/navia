import SwiftUI

struct ServiceButton: View {
    let title: String
    var enabled = true
    var fill = false
    var busy = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: T.buttonGap) {
                if busy {
                    Spinner(color: T.spotifyInk, side: T.spinnerButton)
                } else {
                    Image("SpotifyMarkBlack").resizable().interpolation(.high).aspectRatio(contentMode: .fit)
                        .frame(width: T.serviceMark, height: T.serviceMark)
                        .accessibilityHidden(true)
                }
                Text(title).lineLimit(1)
            }
            .font(.navia(T.textMD, .semibold))
            .foregroundStyle(T.spotifyInk.color)
            .fixedSize()
            .frame(maxWidth: fill ? .infinity : nil)
        }
        .controlSize(fill ? .extraLarge : .large)
        .buttonStyle(.glassProminent)
        .tint(T.spotifyFill.color)
        .disabled(!enabled)
    }
}

struct SpotifySection: View {
    let shell: ShellModel

    var body: some View {
        if let spotify = shell.library.spotify {
            SettingsSection(title: L("Spotify")) {
                SpotifyAccountRow(spotify: spotify, shell: shell)
                SpotifyRecommendationsRow(spotify: spotify, shell: shell)
            }
        }
    }
}

private struct SpotifyAccountRow: View {
    let spotify: SpotifyAccountModel
    let shell: ShellModel

    var body: some View {
        switch spotify.state {
        case .connecting:
            SettingsRow(label: L("Spotify account"), hint: L("Finish signing in in your browser…"),
                        lead: AnyView(Group { ServiceMark(service: "Spotify"); Spinner(side: T.importSpinner) })) {
                TextPillButton(symbol: nil, title: L("Cancel")) { spotify.cancelSignIn() }
            }
        case .on:
            SettingsRow(label: spotify.account?.name ?? L("Spotify account"),
                        hint: spotify.busyText ?? L("Connected. Used for your playlists, private ones too, Liked Songs and two-way sync."),
                        problem: spotify.busyText != nil, keywords: L("Spotify account"), lead: AnyView(lead)) {
                TextPillButton(symbol: nil, title: L("Show Playlists")) { shell.openImport() }
                TextPillButton(symbol: nil, title: L("Disconnect")) { confirmDisconnect() }
            }
        case .off(let problem):
            SettingsRow(label: L("Spotify account"),
                        hint: problem ?? spotify.busyText ?? L("Connect to import your playlists, private ones too, and Liked Songs, and to keep the ones you choose in sync both ways."),
                        problem: problem != nil || spotify.busyText != nil, lead: AnyView(ServiceMark(service: "Spotify"))) {
                ServiceButton(title: L("Connect Spotify"), enabled: !spotify.isBusy) { spotify.connect() }
            }
        }
    }

    @ViewBuilder private var lead: some View {
        ServiceMark(service: "Spotify")
        if let picture = spotify.account?.picture { OwnerPicture(url: picture) }
    }

    private func confirmDisconnect() {
        let twoWay = spotify.pairs.count
        let message = twoWay > 0
            ? Ln("Your imported playlists stay. {count} two-way playlist stops syncing, and its songs that aren’t in the library are no longer shown.",
                 "Your imported playlists stay. {count} two-way playlists stop syncing, and their songs that aren’t in the library are no longer shown.", twoWay)
            : L("Your imported playlists stay.")
        let (spotify, shell) = (spotify, shell)
        shell.confirm(ConfirmRequest(title: L("Disconnect Spotify?"), message: message, confirmTitle: L("Disconnect"), compact: true) {
            Task { @MainActor in
                await spotify.disconnect()
                shell.showToast(L("Disconnected from Spotify"))
            }
        })
    }
}

private struct SpotifyRecommendationsRow: View {
    let spotify: SpotifyAccountModel
    let shell: ShellModel

    var body: some View {
        let label = L("Use for recommendations")
        GatedSettingsRow(label: label, hint: L(Self.hint), blocked: settingsNeeds(spotify.isOn, L("Connect Spotify first."))) { enabled in
            ToggleSwitch(isOn: Binding(get: { enabled && spotify.forRecommendations }, set: { spotify.setForRecommendations($0) }), accent: shell.theme.accent, label: label)
        }
    }

    private static let hint = N_("Adds Spotify's song radio to Autoplay, Song Radio and your mixes. Sends song names to Spotify from this computer.")
}

struct SpotifyConnectOffer: View {
    let spotify: SpotifyAccountModel

    var body: some View {
        HStack(spacing: T.importStatusGap) {
            switch spotify.state {
            case .connecting:
                Spinner(side: T.importSpinner)
                Text(L("Finish signing in in your browser…")).foregroundStyle(T.t2.color)
                Spacer(minLength: 0)
                TextPillButton(symbol: nil, title: L("Cancel")) { spotify.cancelSignIn() }
            case .off(let problem):
                Text(problem ?? spotify.busyText ?? L("Connect Spotify to see your playlists."))
                    .foregroundStyle((problem != nil || spotify.busyText != nil ? T.dangerInk : T.t2).color)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                ServiceButton(title: L("Connect Spotify"), enabled: !spotify.isBusy) { spotify.connect() }
            case .on:
                EmptyView()
            }
        }
        .font(.navia(T.textSM))
    }
}

struct SpotifyStep: View {
    enum Host { case card, dialog }
    let spotify: SpotifyAccountModel
    let shell: ShellModel
    var host = Host.card

    static func title(_ spotify: SpotifyAccountModel) -> String { spotify.isOn ? L("Spotify is connected") : L("Have a Spotify account?") }

    var body: some View {
        if spotify.isOn { connected } else { offer }
    }

    @ViewBuilder private func heading(_ lead: String) -> some View {
        switch host {
        case .card: ConnectHeading(title: Self.title(spotify), lead: lead)
        case .dialog: DialogText(text: lead)
        }
    }

    @ViewBuilder private func actions<Buttons: View>(@ViewBuilder _ content: (Bool) -> Buttons) -> some View {
        switch host {
        case .card: HStack(spacing: T.dialogActionsGap) { content(true) }.padding(.top, T.dialogActionsTop)
        case .dialog: DialogActions { content(false) }
        }
    }

    @ViewBuilder private var offer: some View {
        let waiting = spotify.state == .connecting
        heading(host == .card ? L("Connect it and Navia gets to know your taste better.")
                : L("Similar songs from Last.fm aren't free anymore. Connect Spotify to keep Autoplay, radios and mixes as good as before."))
        ConnectFacts {
            ConnectFact(symbol: "sparkles", text: L("Better Autoplay, radios, mixes and Recommended."))
            ConnectFact(symbol: "music.note.list", text: L("Your playlists, private ones too, ready to import."))
            ConnectFact(symbol: "magnifyingglass", text: L("Public playlists in Search."))
        }
        if waiting {
            ConnectFact(symbol: "globe.americas", text: L("Finish signing in in your browser…")).padding(.horizontal, T.statusPadX)
        } else if case .off(let problem) = spotify.state, let text = problem ?? spotify.busyText {
            ConnectStatus(kind: .bad, symbol: "exclamationmark.circle.fill", title: text, detail: nil, theme: shell.theme)
        }
        DialogNote(text: L("Sends song names to Spotify from this computer. You sign in on Spotify’s own page. Change it any time in Settings > Spotify."))
        actions { fill in
            ActionButton(title: waiting ? L("Cancel") : L("Not Now"), fill: fill) {
                if waiting { spotify.cancelSignIn() } else { shell.answerSpotifyStep() }
            }
            ServiceButton(title: waiting ? L("Waiting for Spotify…") : L("Connect Spotify"), enabled: !waiting && !spotify.isBusy, fill: fill, busy: waiting) {
                spotify.connect()
            }
        }
    }

    @ViewBuilder private var connected: some View {
        heading(L("Autoplay, radios and mixes now get suggestions from Spotify too."))
        HStack(spacing: T.statusGap) {
            ServiceMark(service: "Spotify")
            if let picture = spotify.account?.picture { OwnerPicture(url: picture) }
            VStack(alignment: .leading, spacing: T.px(2)) {
                Text(verbatim: spotify.account?.name ?? L("Spotify account")).font(.navia(T.textMD, .medium)).foregroundStyle(T.tEm.color)
                if spotify.account != nil { Text(L("Spotify account")).font(.navia(T.textSM)).foregroundStyle(T.t2.color) }
            }
            Spacer(minLength: 0)
            Image(systemName: "checkmark.circle.fill").font(.system(size: T.px(18))).foregroundStyle(T.spotifyFill.color)
        }
        .padding(.vertical, T.statusPadY)
        .padding(.horizontal, T.statusPadX)
        .background(T.statusFill.color, in: RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
        DialogNote(text: L("Bring over your playlists any time from Settings > Spotify."))
        actions { fill in
            ActionButton(title: L("Continue"), kind: .prominent(tint: shell.theme.accent), fill: fill) { shell.answerSpotifyStep() }
        }
    }
}

struct SpotifyAskLayer: View {
    let spotify: SpotifyAccountModel
    let shell: ShellModel

    var body: some View {
        DialogLayer(title: SpotifyStep.title(spotify), dismiss: { shell.answerSpotifyStep() }) {
            SpotifyStep(spotify: spotify, shell: shell, host: .dialog)
        }
    }
}

struct ImportModeMark: View {
    let mode: ImportMode
    let theme: Theme
    var body: some View {
        Image(systemName: mode.symbol).font(.system(size: T.syncBadgeGlyph * 1.3, weight: .semibold))
            .foregroundStyle((mode == .once ? T.t3 : theme.accent).color)
            .accessibilityLabel(mode.label)
    }
}

private struct AccountPlaylistArt: View {
    let playlist: AccountPlaylistInfo
    let theme: Theme
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: T.rSM, style: .continuous)
        Group {
            if playlist.kind == .liked {
                shape.fill(theme.accent.color).overlay {
                    Image(systemName: "heart.fill").font(.system(size: T.thumb * 0.4)).foregroundStyle(theme.onAccent.color)
                }
            } else {
                ArtworkView(url: playlist.picture).clipShape(shape)
            }
        }
        .frame(width: T.thumb, height: T.thumb)
        .accessibilityHidden(true)
    }
}

struct AccountImportSheet: View {
    @Bindable var flow: PlaylistImportFlow
    let spotify: SpotifyAccountModel
    let shell: ShellModel
    @State private var lists: [AccountPlaylistInfo]?
    @State private var problem: String?
    @State private var chosen: Set<String> = []
    @State private var modes: [String: ImportMode] = [:]
    @State private var query = ""
    @State private var updates: [String: String] = [:]
    @State private var batch: [BatchJob]?

    private static let searchFrom = 10

    var body: some View {
        if let batch {
            AccountBatchSheet(jobs: batch, spotify: spotify, shell: shell)
        } else {
            picker
        }
    }

    private var picker: some View {
        DialogSheet(dismiss: { shell.closeImport() }) {
            VStack(alignment: .leading, spacing: T.dialogGap) {
                DialogTitle(text: L("Import Playlists"))
                DialogField(placeholder: L("Paste a Spotify or Deezer playlist link"), text: $flow.text, accent: shell.theme.accent,
                            icon: AnyView(ImportLinkIcon(flow: flow)), invalid: flow.error != nil, disabled: flow.reading, autoFocus: true,
                            onSubmit: { flow.go() }, onEscape: { shell.closeImport() })
                if let error = flow.error {
                    DialogNote(text: error, tone: .error)
                } else {
                    ImportSources()
                }
                DialogSectionHead(mark: "Spotify", title: L("Your Spotify")) {
                    if let lists {
                        Text("\(Ln("{count} playlist", "{count} playlists", lists.count { $0.kind != .liked }))\(lists.contains { $0.kind == .liked } ? " • " + L("Liked Songs") : "")")
                    }
                }
                .padding(.top, T.sheetSectionGap - T.dialogGap)
                if problem == nil, spotify.busyText == nil, let lists { tools(lists) }
            }
        } content: {
            VStack(alignment: .leading, spacing: T.dialogGap) {
                if let problem = problem ?? spotify.busyText {
                    DialogNote(text: problem, tone: .error)
                } else if let lists {
                    rows(lists)
                    DialogNote(text: L("Import once makes a copy. Keep in sync adds what’s new on Spotify. Two-way also sends your changes here to Spotify, for your own and collaborative playlists. Liked Songs merges with your favorites."))
                } else {
                    HStack(spacing: T.importStatusGap) {
                        Spinner(side: T.importSpinner)
                        Text(L("Reading your playlists…")).font(.navia(T.textSM)).foregroundStyle(T.t2.color)
                    }
                }
            }
        } actions: {
            ActionButton(title: L("Cancel")) { shell.closeImport() }
            let picked = picks
            ActionButton(title: picked.isEmpty ? L("Import") : Ln("Import {count} Playlist", "Import {count} Playlists", picked.count),
                         kind: .prominent(tint: shell.theme.accent), enabled: !picked.isEmpty || flow.guess != nil, busy: flow.reading) {
                if picked.isEmpty { flow.go() } else { start(picked) }
            }
        }
        .onChange(of: flow.text) { old, new in
            if new.count > old.count + 1, ImportLinkGuess.read(new) != nil { flow.go() }
        }
        .task { await load() }
    }

    private func load() async {
        guard lists == nil else { return }
        switch await spotify.playlists() {
        case .success(let all): lists = all
        case .failure(let why): problem = why.text
        }
    }

    private var shown: [AccountPlaylistInfo] {
        let needle = query.trimmingCharacters(in: .whitespaces).lowercased()
        return (lists ?? []).filter { needle.isEmpty || $0.name.lowercased().contains(needle) }
    }

    private func imported(_ p: AccountPlaylistInfo) -> PlaylistSourceInfo? { shell.library.sources?.imported(from: p.id, service: .spotify) }

    private var picks: [(playlist: AccountPlaylistInfo, mode: ImportMode)] {
        (lists ?? []).filter { $0.kind != .liked && chosen.contains($0.id) && imported($0) == nil }.map { ($0, modes[$0.id] ?? .once) }
    }

    @ViewBuilder private func tools(_ lists: [AccountPlaylistInfo]) -> some View {
        let open = shown.filter { $0.kind != .liked && imported($0) == nil }
        let all = !open.isEmpty && open.allSatisfy { chosen.contains($0.id) }
        let some = open.contains { chosen.contains($0.id) }
        HStack(spacing: T.importToolsGap) {
            if lists.count >= Self.searchFrom {
                PillTextField(placeholder: L("Search Playlists"), text: $query, accent: shell.theme.accent, leading: AnyView(Image(systemName: "magnifyingglass")))
            } else {
                Spacer(minLength: 0)
            }
            Text(L("Select All")).font(.navia(T.textSM)).foregroundStyle(T.t2.color)
            Checkbox(checked: all, mixed: some && !all, theme: shell.theme, label: L("Select All"), enabled: !open.isEmpty) { on in
                for p in open { if on { chosen.insert(p.id) } else { chosen.remove(p.id) } }
            }
        }
    }

    @ViewBuilder private func rows(_ lists: [AccountPlaylistInfo]) -> some View {
        let shown = shown
        VStack(spacing: 0) {
            ForEach(Array(shown.enumerated()), id: \.element.id) { index, p in
                row(p).padding(.vertical, T.px(8))
                    .overlay(alignment: .bottom) { if index < shown.count - 1 { Rectangle().fill(T.line.color).frame(height: 1) } }
            }
        }
        if shown.isEmpty {
            DialogNote(text: L("No playlists match “{query}”.", ["query": query.trimmingCharacters(in: .whitespaces)]))
        }
    }

    @ViewBuilder private func row(_ p: AccountPlaylistInfo) -> some View {
        HStack(spacing: T.importRowGap) {
            AccountPlaylistArt(playlist: p, theme: shell.theme)
            DialogRowText(name: p.name) {
                let line = updates[p.id] ?? whose(p)
                if !line.isEmpty { Text(line).lineLimit(1) }
            }
            if p.kind == .liked {
                likedEnd()
            } else if let done = imported(p) {
                importedEnd(p, done)
            } else {
                GlassSelect(shell: shell, label: L("How to import {name}", ["name": p.name]), value: (modes[p.id] ?? .once).rawValue,
                            options: (p.canTwoWay ? ImportMode.allCases : [.once, .sync]).map { SelectOption(value: $0.rawValue, label: $0.label) },
                            width: T.importModeW) { value in
                    modes[p.id] = ImportMode(rawValue: value)
                    chosen.insert(p.id)
                }
                .opacity(chosen.contains(p.id) ? 1 : T.syncOffOpacity)
                Checkbox(checked: chosen.contains(p.id), theme: shell.theme, label: p.name) { on in
                    if on { chosen.insert(p.id) } else { chosen.remove(p.id) }
                }
            }
        }
    }

    @ViewBuilder private func likedEnd() -> some View {
        HStack(spacing: T.importStatusGap) {
            if let mode = spotify.likedMode {
                ImportModeMark(mode: mode, theme: shell.theme)
                Text(mode == .twoWay ? L("Two-way") : L("Synced")).font(.navia(T.textSM)).foregroundStyle(T.t2.color)
            }
            MenuIconButton(symbol: "ellipsis", label: L("More")) { PlaylistMenu.likedItems(shell: shell) }
        }
    }

    @ViewBuilder private func importedEnd(_ p: AccountPlaylistInfo, _ done: PlaylistSourceInfo) -> some View {
        let twoWay = spotify.isTwoWay(done.playlistID)
        let mode: ImportMode = twoWay ? .twoWay : done.sync ? .sync : .once
        HStack(spacing: T.importStatusGap) {
            ImportModeMark(mode: mode, theme: shell.theme)
            Text(twoWay ? L("Two-way") : done.sync ? L("Synced") : L("Imported")).font(.navia(T.textSM)).foregroundStyle(T.t2.color)
            if done.sync, let sources = shell.library.sources {
                TextPillButton(symbol: nil, title: twoWay ? L("Sync Now") : L("Update"), disabled: sources.updating.contains(done.playlistID) || spotify.syncing.contains(done.playlistID)) {
                    Task { @MainActor in
                        updates[p.id] = twoWay ? await spotify.syncNow(done.playlistID) : await sources.update(done.playlistID).text
                    }
                }
            }
            MenuIconButton(symbol: "ellipsis", label: L("More")) {
                PlaylistMenu.syncItems(done.playlistID, name: shell.library.playlist(id: done.playlistID)?.name ?? p.name, shell: shell)
            }
        }
    }

    private func whose(_ p: AccountPlaylistInfo) -> String {
        switch p.kind {
        case .liked: [p.count.map(songCount), L("Merges with your favorites")].compactMap { $0 }.joined(separator: " • ")
        case .collaborative: "\(p.owner) • \(L("Collaborative"))"
        case .followed: p.owner
        case .own: ""
        }
    }

    private func start(_ picked: [(playlist: AccountPlaylistInfo, mode: ImportMode)]) {
        batch = picked.map { BatchJob(playlist: $0.playlist, mode: $0.mode) }
    }
}

private struct AccountPicture: View {
    let spotify: SpotifyAccountModel
    var body: some View {
        if let picture = spotify.account?.picture {
            ArtworkView(url: picture, kind: .artist).clipShape(Circle())
        } else {
            Circle().fill(T.glass.color).overlay { ServiceMark(service: "Spotify") }
        }
    }
}

struct BatchJob: Identifiable {
    let playlist: AccountPlaylistInfo
    let mode: ImportMode
    var matched = 0
    var total = 0
    var started = false
    var outcome: BatchOutcome?
    var id: String { playlist.id }
}

private struct AccountBatchSheet: View {
    @State var jobs: [BatchJob]
    let spotify: SpotifyAccountModel
    let shell: ShellModel
    @State private var running = true

    var body: some View {
        let made = jobs.count { $0.outcome?.playlistID != nil }
        DialogSheet(dismiss: { if !running { shell.closeImport() } }) {
            SheetHead(kind: L("Your Spotify"), title: spotify.account?.name ?? L("Spotify account"), mark: "Spotify", art: AccountPicture(spotify: spotify)) {
                Text(running ? L("Importing {done} of {total}…", ["done": fmtInt(min(jobs.count { $0.outcome != nil } + 1, jobs.count)), "total": fmtInt(jobs.count)])
                             : Ln("{count} playlist imported", "{count} playlists imported", made))
            }
        } content: {
            VStack(spacing: 0) {
                ForEach(Array(jobs.enumerated()), id: \.element.id) { index, job in
                    row(job).padding(.vertical, T.px(8))
                        .overlay(alignment: .bottom) { if index < jobs.count - 1 { Rectangle().fill(T.line.color).frame(height: 1) } }
                }
            }
        } actions: {
            ActionButton(title: L("Done"), kind: .prominent(tint: shell.theme.accent), enabled: !running) { shell.closeImport() }
        }
        .task { await run() }
    }

    @ViewBuilder private func row(_ job: BatchJob) -> some View {
        let body = HStack(spacing: T.importRowGap) {
            AccountPlaylistArt(playlist: job.playlist, theme: shell.theme)
            DialogRowText(name: job.playlist.name) { status(job) }
            ImportModeMark(mode: job.mode, theme: shell.theme)
            if job.outcome?.playlistID != nil {
                Image(systemName: "chevron.right").font(.system(size: T.px(12), weight: .semibold)).foregroundStyle(T.t3.color)
            }
        }
        if let id = job.outcome?.playlistID, !running {
            Button {
                shell.closeImport()
                shell.go(.playlist(id))
            } label: { body.contentShape(Rectangle()) }
            .buttonStyle(.plain)
            .accessibilityLabel(L("Open {name}", ["name": job.playlist.name]))
        } else {
            body
        }
    }

    @ViewBuilder private func status(_ job: BatchJob) -> some View {
        if let outcome = job.outcome {
            if let problem = outcome.problem {
                Text(problem).foregroundStyle(T.dangerInk.color).lineLimit(2)
            } else {
                VStack(alignment: .leading, spacing: T.px(1)) {
                    Text(outcome.found > 0 ? L("{found} of {total} found", ["found": fmtInt(outcome.found), "total": fmtInt(outcome.total)]) : foundText(0, outcome.total))
                    if let why = outcome.coverProblem {
                        Text(L("Couldn’t set its cover: {reason}", ["reason": why])).foregroundStyle(T.dangerInk.color).lineLimit(2)
                    }
                }
            }
        } else if job.started {
            HStack(spacing: T.importStatusGap) {
                Spinner(side: T.importSpinner)
                Text(job.total > 0 ? L("Matching {checked} of {total}…", ["checked": fmtInt(job.matched), "total": fmtInt(job.total)])
                     : job.matched > 0 ? L("Matching {checked}…", ["checked": fmtInt(job.matched)]) : L("Reading…"))
            }
        } else {
            Text(L("Waiting"))
        }
    }

    private func run() async {
        guard running, jobs.allSatisfy({ !$0.started }) else { return }
        if !jobs.isEmpty { jobs[0].started = true }
        await spotify.importPlaylists(jobs.map { ($0.playlist, $0.mode) }, progress: { index, matched, total in
            guard jobs.indices.contains(index) else { return }
            jobs[index].started = true
            jobs[index].matched = matched
            jobs[index].total = total
        }, imported: { outcome in
            guard jobs.indices.contains(outcome.index) else { return }
            jobs[outcome.index].outcome = outcome
            if jobs.indices.contains(outcome.index + 1) { jobs[outcome.index + 1].started = true }
        })
        running = false
        let made = jobs.count { $0.outcome?.playlistID != nil }
        if made > 0 { shell.showToast(Ln("Imported {count} playlist", "Imported {count} playlists", made)) }
    }
}

extension SpotifyAccountModel {
    func missingRows(_ playlistID: String, shell: ShellModel) -> MissingRows? {
        guard isTwoWay(playlistID) else { return nil }
        return MissingRows(note: L("Not in the library")) { [weak self] song in
            [MenuEntry(title: L("Remove from Spotify"), symbol: "minus.circle") { self?.removeMissingRows([song], playlist: playlistID, shell: shell) }]
        }
    }

    func removeMissingRows(_ rows: [SongRow], playlist: String, shell: ShellModel) {
        guard !rows.isEmpty else { return }
        rows.forEach { removeMissing(playlist, id: $0.id) }
        shell.showToast(rows.count == 1 ? L("“{song}” will be removed from Spotify at the next sync", ["song": rows[0].title])
                                        : Ln("{count} song will be removed from Spotify at the next sync", "{count} songs will be removed from Spotify at the next sync", rows.count))
    }
}
