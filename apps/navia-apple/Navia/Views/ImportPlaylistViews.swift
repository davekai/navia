import SwiftUI

struct ImportSourceLine: View {
    let playlistID: String
    let shell: ShellModel

    var body: some View {
        if let source = shell.library.sources?.source(of: playlistID) {
            if source.service == .spotify {
                line(source).opensSpotifySource(source.sourceID)
            } else {
                line(source)
            }
        }
    }

    private func line(_ source: PlaylistSourceInfo) -> some View {
        let twoWay = shell.library.spotify?.isTwoWay(playlistID) ?? false
        return SourceLine(service: source.service.name, twoWay: twoWay, owner: source.owner, ownerPicture: source.ownerPicture, synced: source.sync)
            .task(id: playlistID) { await shell.library.sources?.fillOwnerPicture(playlistID) }
    }
}

struct SyncCountLine: View {
    let watch: SyncWatch?
    let key: String
    let service: String
    let text: String

    var body: some View {
        if let count = watch?.running[key] {
            HStack(spacing: T.importStatusGap) {
                Spinner(color: nil, side: T.importSpinner)
                Text(count.of > 0 ? L("Syncing with {service}… {progress}", ["service": service, "progress": L("{have} of {total}", ["have": fmtInt(count.done), "total": fmtInt(count.of)])])
                                  : L("Syncing with {service}…", ["service": service]))
                    .monospacedDigit()
            }
        } else if watch?.failed.contains(key) == true {
            HStack(spacing: T.importStatusGap) {
                Image(systemName: "exclamationmark.circle.fill").font(.system(size: T.importStatusIcon)).foregroundStyle(T.dangerInk.color)
                Text(L("Couldn’t sync with {service}. Try again.", ["service": service]))
            }
        } else {
            Text(text)
        }
    }
}

struct SourceLine: View {
    let service: String
    var twoWay = false
    let owner: String
    let ownerPicture: URL?
    var synced = false

    var body: some View {
        HStack(spacing: T.importStatusGap) {
            ServiceMark(service: service)
            Text(twoWay ? L("Two-way with {service}", ["service": service]) : L("From {service}", ["service": service]))
            if !owner.isEmpty {
                Text("·")
                HStack(spacing: T.importStatusGap) {
                    if let ownerPicture { OwnerPicture(url: ownerPicture) }
                    Text(owner).foregroundStyle(T.t1.color).lineLimit(1)
                }
            }
            if synced { SyncedBadge(mode: twoWay ? .twoWay : .sync) }
        }
        .font(.navia(T.textSM))
        .foregroundStyle(T.t2.color)
    }
}

extension View {
    func opensSpotifySource(_ sourceID: String) -> some View {
        Button { SpotifyAccountModel.openSource(sourceID) } label: { self.contentShape(Rectangle()) }
            .buttonStyle(.plain)
            .linkPointer()
            .help(L("Open in Spotify"))
    }
}

struct OwnerPicture: View {
    let url: URL
    var body: some View {
        ArtworkView(url: url, kind: .artist, size: .square(T.serviceMark))
            .clipShape(Circle())
            .accessibilityHidden(true)
    }
}

struct SyncedBadge: View {
    var mode = ImportMode.sync
    var body: some View {
        HStack(spacing: T.syncBadgeGap) {
            Image(systemName: mode.symbol).font(.system(size: T.syncBadgeGlyph, weight: .bold))
            Text(L("Synced")).font(.navia(T.textXS, .medium))
        }
        .foregroundStyle(T.t1.color)
        .padding(.horizontal, T.syncBadgePadX)
        .padding(.vertical, T.syncBadgePadY)
        .background(Capsule().fill(T.glass.color))
        .overlay(Capsule().strokeBorder(T.glassEdge.color, lineWidth: 1))
    }
}

extension PlaylistMenu {
    static func sourceItems(_ playlist: PlaylistRow, shell: ShellModel) -> [MenuEntry] {
        guard playlist.isOwned else { return [] }
        let items = syncItems(playlist.id, name: playlist.name, shell: shell)
        return items.isEmpty ? [] : items + [.divider]
    }

    static func syncItems(_ playlistID: String, name: String, shell: ShellModel) -> [MenuEntry] {
        guard let sources = shell.library.sources, let source = sources.source(of: playlistID) else { return [] }
        let open = MenuEntry(title: L("Open in Spotify")) { SpotifyAccountModel.openSource(source.sourceID) }
        if source.service == .spotify && source.sourceID == SpotifyAccountModel.likedID { return [open] }
        let spotify = source.service == .spotify ? shell.library.spotify : nil
        let twoWay = spotify?.isTwoWay(playlistID) ?? false
        let mode: ImportMode = twoWay ? .twoWay : source.sync ? .sync : .once
        let service = source.service.name
        let busy = sources.watch.running[playlistID] != nil
        let held = busy ? L("Syncing with {service}…", ["service": service]) : nil
        var items: [MenuEntry] = []
        if twoWay, let spotify {
            items.append(MenuEntry(title: L("Sync Now"), enabled: spotify.isOn && !busy,
                                   reason: spotify.isOn ? held : L("Connect Spotify in Settings first."), symbol: ImportMode.twoWay.symbol) {
                Task { @MainActor in shell.showToast(await spotify.syncNow(playlistID)) }
            })
        } else if source.sync {
            items.append(MenuEntry(title: L("Update from {service}", ["service": service]), enabled: !busy, reason: held, symbol: ImportMode.sync.symbol) {
                Task { @MainActor in shell.showToast(await sources.update(playlistID)) }
            })
        }
        let modes = twoWay || (spotify.map { $0.canTwoWay(source) } ?? false) ? ImportMode.allCases : [.once, .sync]
        let choices = modes.map { next in
            MenuEntry(title: next.label, checked: next == mode, enabled: !busy, reason: held) {
                guard next != mode else { return }
                Task { @MainActor in
                    if let spotify {
                        if let said = await spotify.setMode(playlistID, next) { shell.showToast(said); return }
                    } else {
                        sources.setSyncing(playlistID, next != .once)
                    }
                    shell.showToast(modeText(next, name: name, service: service))
                }
            }
        }
        items.append(MenuEntry(title: L("Sync with {service}", ["service": service]), submenu: choices, symbol: mode.symbol))
        if source.sync {
            items.append(MenuEntry(title: L("Stop Syncing"), enabled: !busy, reason: held) {
                if let spotify { spotify.stopTwoWay(playlistID) } else { sources.setSyncing(playlistID, false) }
                shell.showToast(modeText(.once, name: name, service: service))
            })
        }
        if source.service == .spotify { items.append(open) }
        return items
    }

    static func likedSourceItems(shell: ShellModel) -> [MenuEntry] {
        guard let spotify = shell.library.spotify, spotify.offersLiked else { return [] }
        return likedItems(shell: shell) + [.divider]
    }

    static func likedItems(shell: ShellModel) -> [MenuEntry] {
        guard let spotify = shell.library.spotify else { return [] }
        let busy = spotify.syncing.contains(SpotifyAccountModel.likedKey)
        let blocked = spotify.isOn ? busy ? L("Syncing with {service}…", ["service": "Spotify"]) : nil : L("Connect Spotify in Settings first.")
        var items: [MenuEntry] = []
        if spotify.likedMode != nil {
            items.append(MenuEntry(title: L("Sync Now"), enabled: spotify.isOn && !busy, reason: blocked, symbol: (spotify.likedMode ?? .sync).symbol) {
                Task { @MainActor in shell.showToast(await spotify.mergeLikedNow()) }
            })
        }
        let choices = ImportMode.allCases.map { next in
            MenuEntry(title: next.likedLabel, checked: next == spotify.likedMode, enabled: spotify.isOn && !busy, reason: blocked) {
                guard next != spotify.likedMode else { return }
                Task { @MainActor in shell.showToast(await spotify.setLikedMode(next)) }
            }
        }
        items.append(MenuEntry(title: L("Sync with {service}", ["service": "Spotify"]), submenu: choices, symbol: (spotify.likedMode ?? .once).symbol))
        if spotify.likedMode != nil {
            items.append(MenuEntry(title: L("Stop Syncing"), enabled: !busy, reason: blocked) {
                Task { @MainActor in shell.showToast(await spotify.setLikedMode(nil)) }
            })
        }
        items.append(MenuEntry(title: L("Open in Spotify")) { SpotifyAccountModel.openSource(SpotifyAccountModel.likedID) })
        return items
    }

    private static func modeText(_ mode: ImportMode, name: String, service: String) -> String {
        mode == .once ? L("{name} won’t sync with {service} anymore", ["name": name, "service": service])
                      : L("{name} gets new songs from {service}", ["name": name, "service": service])
    }
}

struct ImportedPlaylistsSection: View {
    let shell: ShellModel
    @State private var said: [String: String] = [:]

    var body: some View {
        SettingsSection(title: L("Imported Playlists")) {
            if let sources = shell.library.sources {
                if !sources.synced.isEmpty { rows(sources) }
                if let spotify = shell.library.spotify, spotify.offersLiked { likedRow(spotify) }
            }
        }
    }

    @ViewBuilder private func rows(_ sources: PlaylistSources) -> some View {
        let synced = sources.synced
        SettingsRow(label: Ln("{count} synced playlist", "{count} synced playlists", synced.count),
                    hint: said[""] ?? L("They stay in sync on their own while Navia is open. One way adds only songs new on the source; songs you removed aren’t added back.")) {
            TextPillButton(symbol: "arrow.triangle.2.circlepath", title: L("Update All"), disabled: !sources.updating.isEmpty) {
                Task { @MainActor in
                    let done = await sources.updateAll()
                    said[""] = "\(Ln("Updated {count} playlist", "Updated {count} playlists", done.count)): \(SourceUpdateInfo.sum(done).text)"
                }
            }
        }
        ForEach(synced) { source in
            if let spotify = shell.library.spotify, spotify.isTwoWay(source.playlistID) {
                twoWayRow(source, spotify: spotify)
            } else {
                SettingsRow(label: shell.library.playlist(id: source.playlistID)?.name ?? source.name,
                            hint: said[source.playlistID] ?? (source.owner.isEmpty ? L("From {service}", ["service": source.service.name])
                                                              : L("From {service} · {name}", ["service": source.service.name, "name": source.owner])),
                            lead: AnyView(lead(source))) {
                    TextPillButton(symbol: nil, title: L("Update"), disabled: sources.updating.contains(source.playlistID)) {
                        Task { @MainActor in said[source.playlistID] = await sources.update(source.playlistID) }
                    }
                    more(source)
                }
            }
        }
    }

    private func twoWayRow(_ source: PlaylistSourceInfo, spotify: SpotifyAccountModel) -> some View {
        let id = source.playlistID
        var hint = L("Two-way with {service}", ["service": source.service.name])
        if !source.owner.isEmpty { hint += " · " + source.owner }
        let problem = spotify.problems[id]
        return SettingsRow(label: shell.library.playlist(id: id)?.name ?? source.name, hint: said[id] ?? problem ?? hint, problem: said[id] == nil && problem != nil,
                           lead: AnyView(lead(source))) {
            TextPillButton(symbol: nil, title: L("Sync Now"), disabled: !spotify.isOn || spotify.syncing.contains(id)) {
                Task { @MainActor in said[id] = await spotify.syncNow(id) }
            }
            more(source)
        }
    }

    private func likedRow(_ spotify: SpotifyAccountModel) -> some View {
        let key = SpotifyAccountModel.likedKey
        let hint = switch spotify.likedMode {
        case .twoWay?: L("Two-way with your favorites")
        case .sync?: L("New likes on Spotify join your favorites")
        default: L("Merge with your favorites from “…”")
        }
        let problem = spotify.problems[key]
        return SettingsRow(label: L("Liked Songs"), hint: said[key] ?? problem ?? hint, problem: said[key] == nil && problem != nil,
                           lead: AnyView(ServiceMark(service: "Spotify"))) {
            if spotify.likedMode != nil {
                TextPillButton(symbol: nil, title: L("Sync Now"), disabled: !spotify.isOn || spotify.syncing.contains(key)) {
                    Task { @MainActor in said[key] = await spotify.mergeLikedNow() }
                }
            }
            MenuIconButton(symbol: "ellipsis", label: L("More")) { PlaylistMenu.likedItems(shell: shell) }
        }
    }

    private func more(_ source: PlaylistSourceInfo) -> some View {
        let name = shell.library.playlist(id: source.playlistID)?.name ?? source.name
        return MenuIconButton(symbol: "ellipsis", label: L("More")) {
            PlaylistMenu.syncItems(source.playlistID, name: name, shell: shell)
        }
        .task(id: source.playlistID) { await shell.library.spotify?.loadEditable() }
    }

    @ViewBuilder private func lead(_ source: PlaylistSourceInfo) -> some View {
        ServiceMark(service: source.service.name)
        if let picture = source.ownerPicture { OwnerPicture(url: picture) }
    }
}
