import NaviaCoreFFI
import SwiftUI

/// A page's filter row (Songs and Artists): one line of chips under the top bar that never wraps. A chip opens its
/// editor in a popover. Chips that don't fit fold into More Filters, and so do Clear All and Save when there's no
/// room for them.
struct FilterRow: View {
    let shell: ShellModel
    let filters: FiltersModel
    /// Whether the page offers Save as Smart Playlist. Navidrome's smart playlists are rules over songs.
    var offersSave = false
    /// Save as Smart Playlist. Nil while a typed range is unfinished.
    var save: (() -> Void)? = nil
    /// Every chip's natural width (measured unseen), plus the More chip's, the end's and the line's.
    @State private var widths: [SongFilterId: CGFloat] = [:]
    @State private var moreW: CGFloat = 0
    @State private var endW: CGFloat = 0
    @State private var room: CGFloat = 0

    var body: some View {
        let candidates = filters.shown
        let opening = filters.popover
        let fold = ChipFold.fold(widths: candidates.map { widths[$0] ?? 0 }, keep: candidates.map { filters.value($0) != nil },
                                 pin: opening.flatMap { candidates.firstIndex(of: $0) } ?? -1, moreW: moreW,
                                 endW: filters.isFiltering ? endW : 0, gap: T.chipGap, room: room, rest: !filters.rest.isEmpty)
        let folded = zip(candidates, fold.shown).filter { !$0.1 }.map(\.0)
        HStack(spacing: T.chipGap) {
            ForEach(Array(zip(candidates, fold.shown)).filter(\.1).map(\.0), id: \.self) { id in
                FilterChipView(shell: shell, filters: filters, id: id)
            }
            if fold.more { more(folded, end: fold.endInMore && filters.isFiltering) }
            if filters.isFiltering && !fold.endInMore {
                Spacer(minLength: 0)
                end
            }
        }
        // `minWidth: 0`, or a line that's too long would widen the page instead of folding.
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: T.chipH, maxHeight: T.chipH, alignment: .leading)
        .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { room = $0 }
        .background(alignment: .topLeading) { measure(candidates) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(L("Filters"))
    }

    /// Folded chips in line order, then the filters outside the main set, then Clear All and Save if they didn't fit.
    /// A picked filter joins the line and opens.
    private func more(_ folded: [SongFilterId], end: Bool) -> some View {
        FilterChip(menu: true, entries: {
            let chips = folded.map { id -> MenuEntry in
                let info = filters.info(id), value = filters.value(id)
                let title = value.map { info.kind == .toggle ? L(info.label) : L(info.label) + ": " + filters.summary(id, $0) } ?? L(info.label)
                return entry(id, title: title, checked: value != nil)
            }
            let rest = filters.rest.map { id in entry(id, title: L(filters.info(id).label), checked: false) }
            var ends: [MenuEntry] = []
            if end {
                ends = [.divider, MenuEntry(title: L("Clear All")) { filters.clear() }]
                if offersSave { ends.append(MenuEntry(title: L("Save as Smart Playlist"), enabled: save != nil) { save?() }) }
            }
            return chips + rest + ends
        }) {
            Image(systemName: "plus").font(.system(size: T.chipGlyph, weight: T.glyphWeight))
            Text(L("More Filters"))
        }
    }

    private func entry(_ id: SongFilterId, title: String, checked: Bool) -> MenuEntry {
        let keep = { if !filters.added.contains(id) { filters.added.append(id) } }
        switch filters.info(id).kind {
        case .toggle: return MenuEntry(title: title, checked: checked) { keep(); filters.set(id, filters.value(id) == nil ? .on : nil) }
        case .list where filters.info(id).find == nil: return MenuEntry(title: title, checked: checked, submenu: filterMenu(filters, id, picked: keep))
        default: return MenuEntry(title: title, checked: checked) { keep(); filters.popover = id }
        }
    }

    private var end: some View {
        HStack(spacing: T.chipGap) {
            TextPillButton(symbol: nil, title: L("Clear All")) { filters.clear() }
            if offersSave {
                ActionButton(title: L("Save as Smart Playlist"), symbol: "bolt.fill", kind: .primary(fill: shell.theme.accent, ink: shell.theme.onAccent), small: true, enabled: save != nil) { save?() }
            }
        }
        .fixedSize()
    }

    /// unseen, so the line knows what folds.
    private func measure(_ candidates: [SongFilterId]) -> some View {
        HStack(spacing: 0) {
            ForEach(candidates, id: \.self) { id in
                FilterChipView(shell: shell, filters: filters, id: id, measuring: true)
                    .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { widths[id] = $0 }
            }
            more([], end: false).onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { moreW = $0 }
            end.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { endW = $0 }
        }
        .fixedSize()
        .hidden()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

struct ChoiceChipRow<Value: Hashable>: View {
    struct Choice: Hashable {
        let value: Value
        let label: String
    }

    let choices: [Choice]
    let chosen: Value
    let label: String
    let choose: (Value) -> Void
    @State private var widths: [Value: CGFloat] = [:]
    @State private var moreW: CGFloat = 0
    @State private var room: CGFloat = 0

    var body: some View {
        let fold = ChipFold.fold(widths: choices.map { widths[$0.value] ?? 0 }, keep: choices.map { _ in false }, pin: choices.firstIndex { $0.value == chosen } ?? -1,
                                 moreW: moreW, endW: 0, gap: T.chipGap, room: room, rest: false)
        let folded = zip(choices, fold.shown).filter { !$0.1 }.map(\.0)
        HStack(spacing: T.chipGap) {
            ForEach(zip(choices, fold.shown).filter(\.1).map(\.0), id: \.self) { chip($0) }
            if fold.more { more(folded) }
        }
        // `minWidth: 0`, or a line that's too long would widen the page instead of folding.
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: T.chipH, maxHeight: T.chipH, alignment: .leading)
        .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { room = $0 }
        .background(alignment: .topLeading) { measure }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(label)
    }

    private func chip(_ choice: Choice) -> some View {
        let on = choice.value == chosen
        return FilterChip(on: on, action: { choose(choice.value) }) { Text(choice.label) }
            .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func more(_ folded: [Choice]) -> some View {
        FilterChip(menu: true, entries: { folded.map { choice in MenuEntry(title: choice.label) { choose(choice.value) } } }) { Text(L("More")) }
    }

    private var measure: some View {
        HStack(spacing: 0) {
            ForEach(choices, id: \.self) { choice in
                chip(choice).onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { widths[choice.value] = $0 }
            }
            more([]).onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { moreW = $0 }
        }
        .fixedSize()
        .hidden()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

func filterMenu(_ filters: FiltersModel, _ id: SongFilterId, picked: @escaping () -> Void = {}) -> [MenuEntry] {
    let chosen: [String] = { if case .list(let values) = filters.value(id) { return values }; return [] }()
    let choices = filters.options(id).map { option in
        MenuEntry(title: filters.label(option), checked: chosen.contains(option.value)) { picked(); filters.toggleChoice(id, option.value) }
    }
    return filters.value(id) == nil ? choices : choices + [.divider, MenuEntry(title: L("Clear")) { filters.set(id, nil) }]
}

private struct FilterChipView: View {
    let shell: ShellModel
    let filters: FiltersModel
    let id: SongFilterId
    var measuring = false
    @State private var placed = false

    var body: some View {
        let info = filters.info(id)
        let value = filters.value(id)
        let pulls = info.kind == .list && info.find == nil
        let entries: (() -> [MenuEntry])? = pulls && !measuring ? { filterMenu(filters, id) } : nil
        let open = { if !pulls { filters.popover = filters.popover == id ? nil : id } }
        Group {
            if info.kind == .toggle {
                Toggle(isOn: Binding(get: { value != nil }, set: { filters.set(id, $0 ? .on : nil) })) { Text(L(info.label)) }
                    .toggleStyle(FilterChipToggleStyle())
            } else if let value {
                FilterChip(on: true, menu: true, entries: entries, remove: { filters.set(id, nil) }, removeLabel: L("Clear {filter}", ["filter": L(info.label)]), action: open) {
                    Text(L(info.label) + ":").opacity(0.6)
                    ChipValue(text: filters.summary(id, value))
                }
            } else {
                FilterChip(menu: true, entries: entries, action: open) { Text(L(info.label)) }
            }
        }
        .popover(isPresented: Binding(get: { !measuring && !pulls && placed && filters.popover == id }, set: { if !$0 && filters.popover == id { filters.popover = nil } }), arrowEdge: .bottom) {
            FilterPopover(filters: filters, id: id, accent: shell.theme.accent)
        }
        .onAppear { if !measuring { DispatchQueue.main.async { placed = true } } }
    }
}

struct FilterPopover: View {
    let filters: FiltersModel
    let id: SongFilterId
    let accent: RGBA

    var body: some View {
        VStack(spacing: 0) {
            Group {
                if filters.info(id).kind == .range {
                    FilterRangeEditor(filters: filters, id: id, accent: accent)
                } else {
                    FilterListEditor(filters: filters, id: id, accent: accent)
                }
            }
            .padding(T.dialogGap)
            if filters.value(id) != nil {
                Rectangle().fill(T.line.color).frame(height: 1)
                TextPillButton(symbol: nil, title: L("Clear")) { filters.set(id, nil) }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, T.dialogGap)
                    .padding(.vertical, T.chipGap)
            }
        }
        .frame(width: T.filterPopW)
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(L(filters.info(id).label))
    }
}

/// Short lists as chips. Long ones as a find field over a checked list with counts, picked ones first.
private struct FilterListEditor: View {
    let filters: FiltersModel
    let id: SongFilterId
    let accent: RGBA
    @State private var query = ""
    private static var rowH: CGFloat { T.px(36) }

    var body: some View {
        let info = filters.info(id)
        let options = filters.options(id)
        let picked: [String] = { if case .list(let values) = filters.value(id) { return values }; return [] }()
        let needle = SearchNeedle(query)
        let shown = options.filter { picked.contains($0.value) } + options.filter { !picked.contains($0.value) && needle.matches(filters.label($0)) }
        VStack(spacing: T.px(4)) {
            PopupFindField(text: $query) {
                TextField("", text: $query, prompt: Text(L(info.find ?? N_("Find"))).foregroundStyle(T.t3.color))
                    .textFieldStyle(.plain)
                    .font(.navia(T.textSM))
                    .accessibilityLabel(L(info.find ?? N_("Find")))
            }
            ScrollView(.vertical) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if shown.isEmpty {
                        Text(L("No matches")).font(.navia(T.textSM)).foregroundStyle(T.t2.color).padding(T.listRowPadX)
                    }
                    ForEach(shown, id: \.value) { option in
                        row(option, on: picked.contains(option.value))
                    }
                }
            }
            .scrollIndicators(.automatic)
            .frame(height: min(CGFloat(max(shown.count, 1)) * Self.rowH, T.filterListMaxH))
        }
    }

    private func row(_ option: SongFilterOptionRow, on: Bool) -> some View {
        Button { filters.toggleChoice(id, option.value) } label: {
            HStack(spacing: T.px(11)) {
                Text(filters.label(option)).font(.navia(T.textMD)).foregroundStyle(T.t1.color).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
                Text(fmtInt(Int(option.count))).font(.navia(T.textXS).monospacedDigit()).foregroundStyle(T.t3.color)
                if on { Circle().fill(accent.color).frame(width: T.px(7), height: T.px(7)) }
            }
            .padding(.horizontal, T.px(11))
            .frame(height: Self.rowH)
            .contentShape(Rectangle())
        }
        .buttonStyle(HoverFillStyle(key: option.value, shrinks: false))
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// Quick picks (decades) as chips, then From and To, with what's wrong while they can't be used.
private struct FilterRangeEditor: View {
    let filters: FiltersModel
    let id: SongFilterId
    let accent: RGBA

    var body: some View {
        let (from, to): (String, String) = { if case .range(let f, let t) = filters.value(id) { return (f, t) }; return ("", "") }()
        let problem = songFilterRangeProblem(id: id, from: from, to: to)
        let quick = filters.quick(id)
        VStack(alignment: .leading, spacing: T.sheetLabelGap) {
            if !quick.isEmpty {
                FlowChips(spacing: T.chipGap, lineSpacing: T.chipGap) {
                    ForEach(quick, id: \.label) { q in
                        let on = from == q.from && to == q.to
                        FilterChip(on: on, action: { filters.set(id, on ? nil : .range(from: q.from, to: q.to)) }) { Text(q.label) }
                    }
                }
            }
            HStack(spacing: T.sheetLabelGap) {
                NumberField(placeholder: L("From"), text: bound(from: true, from, to), bad: problem != nil && !from.isEmpty, accent: accent)
                Text(L("to")).font(.navia(T.textSM)).foregroundStyle(T.t2.color)
                NumberField(placeholder: L("To"), text: bound(from: false, from, to), bad: problem != nil && !to.isEmpty, accent: accent)
            }
            if let problem {
                Text(L(problem)).font(.navia(T.textXS)).foregroundStyle(T.t2.color)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func bound(from isFrom: Bool, _ from: String, _ to: String) -> Binding<String> {
        Binding(get: { isFrom ? from : to }, set: { typed in
            let clean = songFilterCleanInput(id: id, text: typed)
            filters.set(id, .range(from: isFrom ? clean : from, to: isFrom ? to : clean))
        })
    }
}

/// the find field at the top of a popup list, around its own text field.
struct PopupFindField<Field: View>: View {
    @Binding var text: String
    @ViewBuilder let field: Field

    var body: some View {
        HStack(spacing: T.px(8)) {
            Image(systemName: "magnifyingglass").font(.system(size: T.filterSearchGlyph)).foregroundStyle(T.t2.color)
            field
            SearchClearButton(text: $text, size: T.searchClearSM)
        }
        .padding(.horizontal, T.popupFindPadX)
        .frame(height: T.popupFindH)
        .background(RoundedRectangle(cornerRadius: T.menuRowR, style: .continuous).fill(T.row.color))
    }
}
