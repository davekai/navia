import AppKit
import SwiftUI

/// the sidebar's fixed pages, also the Go menu.
enum SidebarPages {
    static var top: [(Route, String, String)] {
        [(.browse(), L("Search"), "magnifyingglass"), (.home, L("Home"), "house"), (.discover(.forYou), L("For You"), "sparkle"),
         (.discover(.new), L("New"), "square.grid.2x2"), (.discover(.radio), L("Radio"), "dot.radiowaves.left.and.right")]
    }
    /// the Liked Songs entry only while the server has favorites on.
    static func library(favorites: Bool) -> [(Route, String, String)] {
        [(.liked, L("Liked Songs"), "heart"), (.songs(genre: nil), L("Songs"), "music.note"),
         (.artists, L("Artists"), "music.microphone"), (.albums(.all), L("Albums"), "square.stack"), (.browse(genres: true), L("Genres"), "guitars")]
            .filter { favorites || $0.0 != .liked }
    }
}

private struct OfflineRow: View {
    let shell: ShellModel
    @State private var retrying = false

    var body: some View {
        HStack(spacing: T.px(8)) {
            Image(systemName: "icloud.slash.fill").font(.system(size: T.offlineGlyph)).foregroundStyle(T.tNav.color)
            VStack(alignment: .leading, spacing: 0) {
                Text(L("Offline")).font(.navia(T.textMD, T.emphasisWeight))
                Text(L("Downloads only")).font(.navia(T.textXS)).foregroundStyle(T.tNav.color).lineLimit(1).minimumScaleFactor(0.85)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            // the switch is the way back, so no Retry while it's on
            if !shell.library.offlineSwitch {
                Button(action: retry) {
                    Text(L("Retry")).font(.navia(T.textXS, T.buttonWeight))
                        .padding(.horizontal, T.px(9))
                        .frame(height: T.px(30))
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(retrying)
                .opacity(retrying ? 0.5 : 1)
                .glassPill()
            }
        }
        .padding(.horizontal, T.px(10))
        .padding(.vertical, T.px(10))
        .background(T.row.color, in: RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
    }

    private func retry() {
        retrying = true
        shell.player.retryServer()
        Task {
            let ok = await shell.library.retryConnection()
            retrying = false
            if !ok { shell.showToast(L("Still can't reach the server")) }
        }
    }
}

/// over a hovered cover, plays the playlist from the start; on the playlist that's playing it pauses and resumes.
private struct CoverPlay: View {
    let row: PlaylistRef
    let shell: ShellModel
    @State private var hovering = false

    var body: some View {
        let current = shell.player.queueSource?.link == .playlist(row.id)
        let pause = current && shell.player.isPlaying
        let label = pause ? L("Pause {name}", ["name": row.name]) : L("Play {name}", ["name": row.name])
        if current || (shell.library.playlist(id: row.id)?.songCount ?? 0) > 0 {
            Button {
                if current { shell.player.togglePlayPause() }
                else if let playlist = shell.library.playlist(id: row.id) { shell.playPlaylist(playlist, shuffle: false) }
            } label: {
                ArtOverlay(shown: hovering) {
                    Image(systemName: pause ? "pause.fill" : "play.fill").font(.system(size: T.sidebarCoverGlyph))
                }
                .frame(width: T.sidebarCover, height: T.sidebarCover)
                .clipShape(RoundedRectangle(cornerRadius: T.sidebarCoverR, style: .continuous))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .onHover { hovering = $0 }
            .help(label)
            .accessibilityLabel(label)
        }
    }
}

struct SidebarSplit<Detail: View>: View {
    let shell: ShellModel
    let narrow: Bool
    @ViewBuilder let detail: Detail
    @State private var visibility: NavigationSplitViewVisibility = .all

    private var open: Bool { narrow ? shell.drawerOpen : shell.sidebarPreferred }
    private var covered: Bool { shell.expanded || shell.roundupStory != nil }

    var body: some View {
        NavigationSplitView(columnVisibility: $visibility) {
            SidebarList(shell: shell)
                .dimsWhenInactive()
                .navigationSplitViewColumnWidth(min: T.px(T.sidebarWMin), ideal: T.px(T.sidebarW), max: T.px(T.sidebarWMax))
                .background { SidebarWidthKeeper() }
                .toolbar(removing: covered ? .sidebarToggle : nil)
        } detail: {
            detail
                .ignoresSafeArea(.container, edges: [.top, .bottom])
                .navigationSplitViewColumnWidth(min: T.pageMinW, ideal: T.sidebarMinWindow)
                .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
                // an empty toolbar shrinks the title bar and moves the window buttons up, so an unseen item holds it while
                // the toggle is gone.
                .toolbar {
                    if covered {
                        ToolbarItem { Color.clear.frame(width: 1, height: 1).accessibilityHidden(true) }
                            .sharedBackgroundVisibility(.hidden)
                    }
                }
        }
        // in full screen the toolbar band comes down over the page only with the pointer at the top edge.
        .windowToolbarFullScreenVisibility(.onHover)
        .onChange(of: open, initial: true) { _, open in
            let next: NavigationSplitViewVisibility = open ? .all : .detailOnly
            guard next != visibility else { return }
            withAnimation(shell.windowShown && !shell.liveResizing ? T.ease(T.panelSlide) : nil) { visibility = next }
        }
        .onChange(of: visibility) { _, next in
            let shown = next != .detailOnly
            guard shown != open, !shell.liveResizing else { return }
            if narrow { shell.drawerOpen = shown } else { shell.sidebarPreferred = shown }
        }
    }
}

private struct SidebarList: View {
    let shell: ShellModel
    @Environment(\.chromeInactive) private var inactive
    @State private var libraryOpen = true
    @State private var playlistsOpen = true
    @State private var sharedOpen = true

    private func isOn(_ route: Route) -> Bool {
        if case .search = shell.route, case .browse(genres: false) = route { return true }
        return shell.route == route
    }

    private var selection: Binding<Route?> {
        Binding(get: {
            if case .search = shell.route { return .browse() }
            return shell.route
        }, set: { route in
            if let route, route != shell.route { shell.go(route, switching: true) }
        })
    }

    private func page(_ route: Route, _ label: String, _ symbol: String) -> some View {
        SidebarRow(on: isOn(route)) {
            Label { SidebarTitle(text: label, on: isOn(route)) } icon: {
                Image(systemName: symbol).foregroundStyle((inactive ? T.tInactiveGlyph : shell.theme.accent).color)
            }
        }
        .tag(route)
    }

    var body: some View {
        List(selection: selection) {
            Section {
                ForEach(SidebarPages.top, id: \.1) { page($0.0, $0.1, $0.2) }
            }
            .background(ScrollViewProbe { [songDrag = shell.songDrag] scroll in
                (scroll.documentView as? NSTableView)?.selectionHighlightStyle = .none
                songDrag.sidebarScroll = scroll
            })
            Section(L("Library"), isExpanded: $libraryOpen) {
                ForEach(SidebarPages.library(favorites: shell.library.favoritesOn), id: \.1) { page($0.0, $0.1, $0.2) }
            }
            if let listen = shell.player.listen {
                let people = listen.active ? listen.listing : []
                let friends = listen.listeningFriends
                if !people.isEmpty || !friends.isEmpty {
                    Section(L("Listening Now")) {
                        ForEach(people, id: \.user) { PersonRow(entry: $0, shell: shell).underCover() }
                        ForEach(friends, id: \.id) { FriendRow(friend: $0, shell: shell).underCover() }
                    }
                }
            }
            Section(isExpanded: $playlistsOpen) {
                page(.playlists, L("All Playlists"), "music.note.list")
                SidebarPlaylists(shell: shell, section: .mine)
            } header: {
                HStack {
                    Text(L("Playlists"))
                    Spacer()
                    MenuIconButton(symbol: "plus", label: L("New||create"), size: T.sidebarHeadingAddGlyph, width: T.sidebarHeadingAddBox,
                                   height: T.sidebarHeadingAddBox, tint: (inactive ? T.tInactiveGlyph : T.tNavSection).color, entries: { PlaylistMenu.newItems(shell: shell) })
                }
            }
            if shell.library.playlists.contains(where: { $0.section == .shared && shell.sidebarPins.isPinned($0) }) {
                Section(L("Shared||playlists"), isExpanded: $sharedOpen) {
                    SidebarPlaylists(shell: shell, section: .shared)
                }
            }
        }
        .listStyle(.sidebar)
        .environment(\.onSystemMaterial, true)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: T.px(12)) {
                if let progress = shell.library.syncProgress, !shell.library.syncMeterOnPage {
                    SyncCard(progress: progress, fill: shell.theme.syncFill)
                }
                if shell.library.isOffline { OfflineRow(shell: shell) }
            }
            .padding(.horizontal, T.px(12))
            .padding(.bottom, shell.library.isOffline || (shell.library.syncProgress != nil && !shell.library.syncMeterOnPage) ? T.px(12) : 0)
        }
    }
}

private struct SidebarPlaylists: View {
    let shell: ShellModel
    let section: PlaylistSection
    @State private var saved: [String]

    init(shell: ShellModel, section: PlaylistSection) {
        self.shell = shell
        self.section = section
        _saved = State(initialValue: SidebarOrder.load(account: shell.library.accountKey))
    }

    private var ordered: [PlaylistRef] {
        let pins = shell.sidebarPins
        return SidebarOrder.merged(saved: saved, current: shell.library.playlists.filter { $0.section == section && pins.isPinned($0) })
    }

    var body: some View {
        ForEach(ordered) { row in
            let target = SongDropTarget.playlist(row, place: "sidebar")
            SidebarRow(on: shell.route == .playlist(row.id), drop: shell.songDrag.over == target.key ? shell.theme.dropTarget : nil) {
            HStack(spacing: T.px(8)) {
                Label {
                    SidebarTitle(text: row.name, on: shell.route == .playlist(row.id)).lineLimit(1).truncationMode(.tail).fullTextHelp(row.name)
                } icon: {
                    PlaylistCover(ref: row, small: true)
                        .frame(width: T.sidebarCover, height: T.sidebarCover)
                        .overlay { CoverPlay(row: row, shell: shell) }
                }
                Spacer(minLength: 0)
                DownloadMark(kind: .playlist, id: row.id, shell: shell)
                if shell.library.sources?.isSynced(row.id) ?? false {
                    let twoWay = shell.library.spotify?.isTwoWay(row.id) ?? false
                    Image(systemName: (twoWay ? ImportMode.twoWay : .sync).symbol).imageScale(.small).foregroundStyle(.secondary)
                        .accessibilityLabel(twoWay ? L("Two-way") : L("Synced"))
                }
                if section == .mine && row.isPublic {
                    Image(systemName: "person.2").imageScale(.small).foregroundStyle(.secondary).accessibilityLabel(L("Public"))
                }
            }
            }
            .tag(Route.playlist(row.id))
            .rightClickMenu { shell.library.playlist(id: row.id).map { PlaylistMenu.entries($0, shell: shell) } ?? [] }
            .songDropTarget(target, shell: shell, highlight: false)
        }
        .onMove { from, to in
            var list = ordered
            list.move(fromOffsets: from, toOffset: to)
            saved = SidebarOrder.save(group: list, all: shell.library.playlists, account: shell.library.accountKey)
        }
    }
}

private struct SidebarRow<Content: View>: View {
    let on: Bool
    var drop: RGBA? = nil
    @ViewBuilder let content: Content
    @Environment(\.chromeInactive) private var inactive

    var body: some View {
        let fill = drop ?? (on ? (inactive ? T.selectedInactive : T.hover) : nil)
        content
            .underCover()
            .listRowBackground(fill.map { RoundedRectangle(cornerRadius: T.rMD, style: .continuous).fill($0.color).padding(.horizontal, T.sidebarRowInset) })
    }
}

private struct SidebarTitle: View {
    let text: String
    let on: Bool
    @Environment(\.chromeInactive) private var inactive

    var body: some View {
        Text(text).fontWeight(on ? T.sidebarActiveWeight : T.bodyWeight).foregroundStyle(T.chromeInk(on ? T.tEm : T.tNav, inactive: inactive).color)
    }
}

private struct SidebarWidthKeeper: NSViewRepresentable {
    private static let key = "sidebarWidth"

    func makeNSView(context: Context) -> Probe { Probe() }
    func updateNSView(_ view: Probe, context: Context) {}

    final class Probe: NSView {
        private var split: NSSplitView?
        private var applied = false

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard window != nil, split == nil else { return }
            DispatchQueue.main.async { [weak self] in self?.attach() }
        }

        private func attach() {
            var view = superview
            while let v = view, !(v is NSSplitView) { view = v.superview }
            guard let found = view as? NSSplitView, found.subviews.count > 1 else { return }
            split = found
            let saved = UserDefaults.standard.object(forKey: SidebarWidthKeeper.key) as? Double
            let tokens = min(T.sidebarWMax, max(T.sidebarWMin, saved.map { CGFloat($0) } ?? T.sidebarW))
            if !found.isSubviewCollapsed(found.subviews[0]) { found.setPosition(T.px(tokens), ofDividerAt: 0) }
            applied = true
            NotificationCenter.default.addObserver(self, selector: #selector(resized), name: NSSplitView.didResizeSubviewsNotification, object: found)
        }

        @objc private func resized(_ note: Notification) {
            guard applied, let split, note.userInfo?["NSSplitViewDividerIndex"] != nil, !split.inLiveResize,
                  !split.isSubviewCollapsed(split.subviews[0]) else { return }
            let tokens = split.subviews[0].frame.width / T.scale
            guard tokens >= T.sidebarWMin - 1, tokens <= T.sidebarWMax + 1 else { return }
            UserDefaults.standard.set(Double(tokens), forKey: SidebarWidthKeeper.key)
        }

        deinit { NotificationCenter.default.removeObserver(self) }
    }
}
