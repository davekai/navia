import AppKit
import NaviaCoreFFI
import SwiftUI

enum PageNav: Equatable {
    case icons, none, search
}

struct PageBar: Equatable, @unchecked Sendable {
    var nav: PageNav
    var title: String?
    var detail: String?
    var hasRight: Bool
    var refresh: PageRefresh?
    var right: AnyView
    var tone: PageTone? = nil
    var revision: Int
    /// the page instance it came from (`PageHost`), so a page fading out never holds the bar.
    var page: String

    static func == (a: PageBar, b: PageBar) -> Bool {
        a.revision == b.revision && a.page == b.page && a.nav == b.nav && a.title == b.title && a.detail == b.detail && a.hasRight == b.hasRight
            && a.refresh == b.refresh && a.tone == b.tone
    }

    @MainActor private static var drawn = 0
    @MainActor fileprivate static func nextRevision() -> Int {
        drawn += 1
        return drawn
    }
}

struct PageBarKey: PreferenceKey {
    static var defaultValue: [PageBar] { [] }
    static func reduce(value: inout [PageBar], nextValue: () -> [PageBar]) { value += nextValue() }
}

extension EnvironmentValues {
    @Entry var pageInstance = ""
}

/// The frame every page sits in, with the top bar floating over the content.
struct PageFrame<Right: View, Content: View>: View {
    let shell: ShellModel
    var nav: PageNav = .icons
    var title: String? = nil
    var detail: String? = nil
    /// Whether the right side has anything in it, when the page decides that by state.
    var hasRight: Bool? = nil
    var refresh: PageRefresh? = nil
    @ViewBuilder var right: Right
    @ViewBuilder var content: Content
    @Environment(\.pageInstance) private var page

    var body: some View {
        content
            .frame(maxWidth: .infinity, alignment: .top)
            .preference(key: PageBarKey.self, value: [PageBar(nav: nav, title: title, detail: detail, hasRight: hasRight ?? (Right.self != EmptyView.self),
                                                              refresh: refresh, right: AnyView(right), revision: PageBar.nextRevision(), page: page)])
    }
}

extension PageFrame where Right == EmptyView {
    init(shell: ShellModel, nav: PageNav = .icons, title: String? = nil, detail: String? = nil, refresh: PageRefresh? = nil, @ViewBuilder content: () -> Content) {
        self.init(shell: shell, nav: nav, title: title, detail: detail, refresh: refresh, right: { EmptyView() }, content: content)
    }
}

struct TopBar: View {
    let shell: ShellModel
    let bar: PageBar
    @Environment(\.pageContext) private var ctx
    @Environment(\.appearsActive) private var active

    private var narrow: Bool { ctx[atMost: 620] }
    private var tight: Bool { ctx[atMost: 900] }
    private var nav: PageNav { bar.nav == .icons && !shell.topPillShown ? .none : bar.nav }
    /// with something in the middle, both sides take half so it stays centered, without, the right side's controls come first
    /// and the left (and its title) takes what's left.
    private var centered: Bool { nav != .none }
    private var shifted: Bool { nav == .icons && ctx[atMost: 780] }
    private var page: String { shell.route.pageKey }
    private var ink: PageInk { bar.tone?.ink ?? .neutral }
    private var entrance: PageEntrance { PageEntrance(entry: shell.pageEntry.count > 0 && !shell.pageEntry.switched ? 0 : nil) }
    private var spacing: CGFloat { narrow ? T.px(8) : T.px(12) }

    var body: some View {
        ZStack(alignment: .top) {
            row
                .padding(.horizontal, T.gutter)
                .frame(height: shell.chromeRowH)
                .frame(height: T.topbarH, alignment: .top)
                .padding(.leading, ctx.controlsLead)
                .padding(.trailing, ctx.dockUnder)
        }
        .environment(\.pageTone, bar.tone)
        .dimsWhenInactive()
        .animation(shell.windowShown && !shell.liveResizing ? T.ease(T.panelSlide) : nil, value: shell.topPillShown)
    }

    @ViewBuilder private var row: some View {
        if nav == .search {
            CenteredFieldRow(spacing: spacing, field: SearchField.width(css: ctx.cssWidth), foldAt: T.searchFieldWMid, fieldMin: T.searchFieldMinW) {
                left(fill: false)
                SearchField(shell: shell).modifier(entrance)
                rightGroup(fill: false)
            }
        } else {
            HStack(spacing: spacing) {
                left(fill: !shifted).frame(maxWidth: shifted ? nil : .infinity, alignment: .leading)
                if case .icons = nav {
                    CenterPill(shell: shell, tabWidth: T.px(!tight ? 75 : !narrow ? 54 : 42)).modifier(entrance)
                        .frame(maxWidth: shifted ? .infinity : nil)
                        .transition(.scale(scale: T.pillLeaveScale).combined(with: .opacity))
                }
                rightGroup(fill: centered && !shifted, clipsTools: true)
                    .frame(maxWidth: shifted || !centered ? nil : .infinity, alignment: .trailing)
                    .layoutPriority(centered && !shifted ? 0 : 1)
            }
        }
    }

    private func rightGroup(fill: Bool, clipsTools: Bool = false) -> some View {
        HStack(spacing: T.barToolGap) {
            if fill { Spacer(minLength: 0) }
            if bar.hasRight {
                if clipsTools { ToolsClip { bar.right.modifier(entrance) }.id(page) }
                else { bar.right.modifier(entrance).id(page) }
            }
            if AppUpdates.shared.pillShown { UpdatePill(shell: shell).transition(.scale(scale: T.pillLeaveScale).combined(with: .opacity)) }
            if let refresh = bar.refresh { RefreshButton(library: shell.library, kind: refresh).modifier(entrance) }
            AccountButton(shell: shell)
        }
    }

    private func left(fill: Bool) -> some View {
        HStack(spacing: T.barToolGap) {
            GlassGroup {
                IconButton(symbol: "chevron.left", label: L("Back"), weight: T.inlineGlyphWeight, disabled: !shell.canGoBack) { shell.goBack() }
                GlassDivider()
                IconButton(symbol: "chevron.right", label: L("Forward"), weight: T.inlineGlyphWeight, disabled: !shell.canGoForward) { shell.goForward() }
            }
            if let title = bar.title, !narrow {
                // whole or not at all: a cut title says nothing.
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: T.barToolGap) {
                        Text(title).font(.navia(T.textMD, T.headingWeight)).foregroundStyle(T.chromeInk(T.tEm, inactive: !active).color)
                        if let detail = bar.detail, !tight {
                            Text(detail).font(.navia(T.textMD)).foregroundStyle(T.chromeInk(ink.t2, inactive: !active).color)
                        }
                    }
                    .lineLimit(1)
                    .fixedSize()
                    Color.clear.frame(width: 0, height: 0)
                }
                // clicks go to the bar, which moves and zooms the window by its title too.
                .allowsHitTesting(false)
                .modifier(entrance)
                .id(page)
            }
            if fill { Spacer(minLength: 0) }
        }
    }
}

struct CenteredFieldRow: Layout {
    let spacing: CGFloat
    let field: CGFloat
    let foldAt: CGFloat
    let fieldMin: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let height = subviews.map { $0.sizeThatFits(.unspecified).height }.max() ?? 0
        return CGSize(width: proposal.width ?? field, height: proposal.height ?? height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count == 3 else { return }
        let offer = ProposedViewSize(width: max(0, (bounds.width - min(field, foldAt)) / 2 - spacing), height: bounds.height)
        let left = subviews[0].sizeThatFits(offer)
        let right = subviews[2].sizeThatFits(offer)
        let width = max(fieldMin, min(field, bounds.width - 2 * (max(left.width, right.width) + spacing)))
        subviews[0].place(at: CGPoint(x: bounds.minX, y: bounds.midY), anchor: .leading, proposal: ProposedViewSize(width: left.width, height: bounds.height))
        subviews[1].place(at: CGPoint(x: bounds.midX, y: bounds.midY), anchor: .center, proposal: ProposedViewSize(width: width, height: bounds.height))
        subviews[2].place(at: CGPoint(x: bounds.maxX, y: bounds.midY), anchor: .trailing, proposal: ProposedViewSize(width: right.width, height: bounds.height))
    }
}

private struct ToolsClip<Content: View>: View {
    @ViewBuilder let content: Content
    @State private var need: CGFloat = 0
    @State private var cut = false

    var body: some View {
        LeadingClip {
            HStack(spacing: T.barToolGap) { content }
                .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { need = $0 }
        }
        .onGeometryChange(for: Bool.self, of: { [need] in need > $0.size.width + 0.5 }) { cut = $0 }
        .mask {
            Rectangle()
                .padding(.vertical, -T.topbarH)
                .padding(.leading, cut ? 0 : -T.topbarH)
                .padding(.trailing, -T.topbarH)
        }
        .contentShape(Rectangle())
    }
}

private struct LeadingClip: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let content = subviews.first else { return .zero }
        let size = content.sizeThatFits(proposal)
        return CGSize(width: proposal.width.map { min($0, size.width) } ?? size.width, height: size.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let content = subviews.first else { return }
        let size = content.sizeThatFits(ProposedViewSize(width: bounds.width, height: bounds.height))
        content.place(at: CGPoint(x: bounds.maxX, y: bounds.midY), anchor: .trailing,
                      proposal: ProposedViewSize(width: max(bounds.width, size.width), height: bounds.height))
    }
}

struct CenterPill: View {
    let shell: ShellModel
    let tabWidth: CGFloat
    @State private var pressed = false
    @State private var lead = GlideLead()

    private struct Item {
        let route: Route
        let symbol: String
        let label: String
    }

    private let items = [
        Item(route: .home, symbol: "house", label: L("Home")),
        Item(route: .discover(.forYou), symbol: "sparkle", label: L("Discover")),
        Item(route: .discover(.new), symbol: "flame", label: L("New")),
        Item(route: .browse(), symbol: "magnifyingglass", label: L("Search")),
    ]

    var body: some View {
        let lit: Int? = items.firstIndex(where: isOn)
        HStack(spacing: 0) {
            ForEach(items.indices, id: \.self) { (i: Int) in
                tab(items[i], index: i, on: i == lit)
            }
        }
        .modifier(GlideCapsule(lit: lit, cell: tabWidth, height: T.px(48), fill: T.glassOn, pressed: pressed, lead: lead))
        .padding(T.px(4))
        .frame(height: T.pillH)
        .glassPill()
        .shadow(T.shadowPill)
    }

    private func tab(_ item: Item, index: Int, on: Bool) -> PillTab {
        let pressing: ((Bool) -> Void)? = on ? { pressed = $0 } : nil
        return PillTab(symbol: item.symbol, label: item.label, on: on, width: tabWidth, pressing: pressing) {
            if !on { lead.go(to: index) }
            shell.go(item.route, switching: true)
        }
    }

    private func isOn(_ item: Item) -> Bool {
        switch shell.route {
        case .home: item.route == .home
        case .discover(.new): item.route == shell.route
        case .discover: item.route == .discover(.forYou)
        case .browse(genres: false), .search: item.label == L("Search")
        case .browse(genres: true), .albums, .album, .songs, .liked, .artists, .artist, .artistTop, .playlists, .playlist, .publicPlaylist,
             .settings, .equalizer, .downloads, .cachedSongs, .shares, .smartEditor, .mix, .upcoming: false
        }
    }
}

private struct PillTab: View {
    let symbol: String
    let label: String
    let on: Bool
    let width: CGFloat
    let pressing: ((Bool) -> Void)?
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.pageInk) private var ink
    @Environment(\.chromeInactive) private var inactive

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: T.topNavGlyph, weight: T.symbolWeight))
                .symbolVariant(on ? .fill : .none)
                .foregroundStyle(T.chromeInk(on ? T.tEm : hovering ? T.t1 : ink.t2, inactive: inactive).color)
                .frame(width: width, height: T.px(48))
                .animation(T.toggle, value: on)
                .contentShape(Capsule())
        }
        .buttonStyle(HoverBrightenStyle(selected: on, key: label, pressing: pressing))
        .onHover { hovering = $0 }
        .help(label)
        .accessibilityLabel(label)
    }
}

struct SearchField: View {
    let shell: ShellModel
    @FocusState private var focused: Bool
    @State private var text: String
    @Environment(\.isSnapshot) private var isSnapshot

    init(shell: ShellModel) {
        self.shell = shell
        _text = State(initialValue: Self.query(of: shell.route))
    }

    private var query: String { Self.query(of: shell.route) }

    private static func query(of route: Route) -> String {
        if case .search(let text) = route { return text }
        return ""
    }

    static func width(css: CGFloat) -> CGFloat {
        min(css <= 1000 ? T.searchFieldWMid : T.searchFieldW, T.px(css * 0.42 + 60))
    }

    var body: some View {
        HStack(spacing: T.px(11)) {
            Image(systemName: "magnifyingglass").font(.system(size: T.searchPillGlyph))
            if isSnapshot {
                Text(query.isEmpty ? L("Search...") : query).font(.navia(T.textLG)).foregroundStyle((query.isEmpty ? T.t2 : T.t1).color)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                TextField("", text: $text, prompt: Text(L("Search...")).foregroundStyle(T.t2.color))
                    .textFieldStyle(.plain)
                    .font(.navia(T.textLG))
                    .focused($focused)
                    .onSubmit { shell.library.rememberSearch(text) }
                    .onChange(of: text) { _, value in typed(value) }
                    .onChange(of: query) { _, value in if value != text { text = value } }
                    .escapeClears($text)
                    .holdsWindowStill()
                SearchClearButton(text: $text, size: T.searchClearLG)
            }
        }
        .padding(.horizontal, T.px(19))
        .frame(height: T.px(53))
        .frame(maxWidth: .infinity)
        .glassPill()
        .focusRing(focused, shell.theme.accent)
        .shadow(T.shadowPill)
        // focus waits a turn: on first appearance the field isn't in the window yet.
        .task(id: shell.searchFocus) {
            await Task.yield()
            focused = true
            await Task.yield()
            caretToEnd()
        }
    }

    private func caretToEnd() {
        // the window may not be key yet (the app still coming to the front).
        let windows = [NSApp.keyWindow].compactMap { $0 } + NSApp.windows
        guard let editor = windows.lazy.compactMap({ $0.firstResponder as? NSTextView }).first(where: \.isFieldEditor) else { return }
        editor.setSelectedRange(NSRange(location: (editor.string as NSString).length, length: 0))
    }

    private func typed(_ value: String) {
        guard value != query else { return }
        if let key = publicPlaylistKey(text: value) {
            shell.openPastedPlaylist(key)
            return
        }
        if value.isEmpty {
            shell.replace(.browse())
        } else if case .search = shell.route {
            shell.replace(.search(value))
        } else {
            shell.go(.search(value))
        }
    }
}

struct SearchPill: View {
    let placeholder: String
    @Binding var text: String
    let accent: RGBA
    @FocusState private var focused: Bool
    @Environment(\.pageContext.searchWidth) private var width
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.pageInk) private var ink

    private static var glyph: CGFloat { T.px(16) }

    var body: some View {
        HStack(spacing: T.searchPillGap) {
            Image(systemName: "magnifyingglass").font(.system(size: Self.glyph)).foregroundStyle(ink.t2.color)
            if isSnapshot {
                Text(placeholder).font(.navia(T.textMD)).foregroundStyle(ink.t3.color).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
            } else {
                TextField("", text: $text)
                    .textFieldStyle(.plain)
                    .font(.navia(T.textMD))
                    .focused($focused)
                    .escapeClears($text)
                    .holdsWindowStill()
                    .accessibilityLabel(placeholder)
                    .overlay(alignment: .leading) {
                        if text.isEmpty {
                            // where the bar leaves no room for the page's own words whole, plain "Search" instead of a cut one.
                            ViewThatFits(in: .horizontal) { Text(placeholder); Text(L("Search")) }
                                .font(.navia(T.textMD))
                                .foregroundStyle(ink.t3.color)
                                .lineLimit(1)
                                .padding(.leading, T.fieldTextInset)
                                .allowsHitTesting(false)
                                .accessibilityHidden(true)
                        }
                    }
                SearchClearButton(text: $text)
            }
        }
        .padding(.horizontal, T.searchPillPad)
        .frame(minWidth: width, idealWidth: fit, maxWidth: fit)
        .frame(height: T.controlH)
        .glassPill()
        .focusRing(focused, accent)
        // ahead of the spacer beside it, so it only narrows when the bar is full.
        .layoutPriority(1)
    }

    private var fit: CGFloat { max(width, Self.fitting(placeholder)) }

    /// wide enough to show `placeholder` whole, in any language.
    private static func fitting(_ placeholder: String) -> CGFloat {
        let key = "\(T.textMD)|\(placeholder)"
        if let known = fits[key] { return known }
        let width = measure(placeholder)
        fits[key] = width
        return width
    }

    private static var fits: [String: CGFloat] = [:]

    private static func measure(_ placeholder: String) -> CGFloat {
        let text = (placeholder as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: T.textMD)]).width
        let mark = NSImage(systemSymbolName: "magnifyingglass", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: glyph, weight: T.symbolWeight.ns))?.size.width ?? glyph
        return (text + mark + T.searchPillGap + 2 * (T.searchPillPad + T.fieldTextInset)).rounded(.up)
    }
}

func sortDirection(_ has: Bool, get: @escaping () -> Bool, set: @escaping (Bool) -> Void) -> Binding<Bool>? {
    has ? Binding(get: get, set: set) : nil
}

struct SortButton<Option: Identifiable & Equatable>: View {
    let symbol: String
    let label: String
    let options: [Option]
    let title: (Option) -> String
    let current: Option
    var descending: Binding<Bool>? = nil
    let choose: (Option) -> Void

    var body: some View {
        MenuIconButton(symbol: symbol, label: label, size: T.menuButtonGlyph) {
            let choices = options.map { option in
                MenuEntry(title: title(option), checked: option == current) { choose(option) }
            }
            guard let descending else { return choices }
            return choices + [.divider,
                              MenuEntry(title: L("Ascending"), checked: !descending.wrappedValue) { descending.wrappedValue = false },
                              MenuEntry(title: L("Descending"), checked: descending.wrappedValue) { descending.wrappedValue = true }]
        }
    }
}
