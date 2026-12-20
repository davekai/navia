import AppKit
import SwiftUI

/// one key or a key with modifiers. `globe` draws the fn key as the system's menus do, `symbol` a media key's own mark.
struct KeyCombo: Hashable {
    var globe = false
    var symbol: String? = nil
    var glyphs = ""
}

struct Shortcut: Identifiable {
    let title: String
    let keys: [KeyCombo]
    var note: String? = nil
    var id: String { title }

    init(_ title: String, _ keys: String..., note: String? = nil) {
        self.title = title
        self.keys = keys.map { key in
            if key.hasPrefix("fn") { return KeyCombo(globe: true, glyphs: String(key.dropFirst(2))) }
            if key.hasPrefix("sf:") { return KeyCombo(symbol: String(key.dropFirst(3))) }
            return KeyCombo(glyphs: key)
        }
        self.note = note
    }
}

struct ShortcutGroup: Identifiable {
    let title: String
    let items: [Shortcut]
    var id: String { title }
}

/// every shortcut the app has: `NaviaCommands`, the key monitor in ShellModel (Space, Esc, zoom, ⌥⌘M), the song tables
/// and mini lists (Return, Delete, ⌘A, arrows, page keys), Roundup's key watch, and the system's window items.
enum MacShortcuts {
    static var groups: [ShortcutGroup] {
        [
            ShortcutGroup(title: L("Playback"), items: [
                Shortcut(L("Play or Pause"), L("Space")),
                Shortcut(L("Next"), "⌘→"),
                Shortcut(L("Previous"), "⌘←"),
                Shortcut(L("Increase Volume"), "⌘↑"),
                Shortcut(L("Decrease Volume"), "⌘↓"),
                Shortcut(L("Media Keys"), "sf:backward.fill", "sf:playpause.fill", "sf:forward.fill", note: L("Handled by the system's media controls")),
            ]),
            ShortcutGroup(title: L("Go"), items: [
                Shortcut(L("Back"), "⌘["),
                Shortcut(L("Forward"), "⌘]"),
                Shortcut(L("Search"), "⌘F"),
            ]),
            ShortcutGroup(title: L("View"), items: [
                Shortcut(L("Show or Hide Sidebar"), "⌃⌘S"),
                Shortcut(L("Full Screen Player"), "⇧⌘F"),
                Shortcut(L("Close the Full Screen Player"), L("Esc")),
                Shortcut(L("Larger Interface"), "⌘+"),
                Shortcut(L("Smaller Interface"), "⌘−"),
                Shortcut(L("Default Interface Size"), "⌘0"),
                Shortcut(L("Enter Full Screen"), "fnF"),
            ]),
            ShortcutGroup(title: L("Song Lists"), items: [
                Shortcut(L("Play the Selected Song"), "↩"),
                Shortcut(L("Get Info"), "⌘I", note: L("For the selected song, else the page's album, playlist or artist")),
                Shortcut(L("Select All"), "⌘A"),
                Shortcut(L("Move the Selection"), "↑", "↓"),
                Shortcut(L("Extend the Selection"), "⇧↑", "⇧↓"),
                Shortcut(L("Remove the Selected Songs"), "⌫", note: L("In the queue, Downloads and Cached Songs")),
                Shortcut(L("Scroll a Page"), "⇞", "⇟"),
                Shortcut(L("Scroll to the Top or Bottom"), "↖", "↘"),
            ]),
            ShortcutGroup(title: L("Window"), items: [
                Shortcut(L("Settings"), "⌘,"),
                Shortcut(L("Mini Player"), "⌥⌘M"),
                Shortcut(L("Close a Dialog"), L("Esc")),
                Shortcut(L("Close Window"), "⌘W"),
                Shortcut(L("Minimize"), "⌘M"),
                Shortcut(L("Hide Navia"), "⌘H"),
                Shortcut(L("Quit Navia"), "⌘Q"),
            ]),
            ShortcutGroup(title: L("Roundup"), items: [
                Shortcut(L("Next Card"), "→"),
                Shortcut(L("Previous Card"), "←"),
                Shortcut(L("Pause or Resume"), L("Space")),
                Shortcut(L("Close Roundup"), L("Esc")),
            ]),
        ]
    }
}

/// the keys as the menus show them, alternatives side by side.
struct ShortcutKeys: View {
    let keys: [KeyCombo]

    var body: some View {
        HStack(spacing: T.shortcutKeyGap) {
            ForEach(keys, id: \.self) { combo in
                HStack(spacing: T.shortcutGlyphGap) {
                    if combo.globe { Image(systemName: "globe").font(.system(size: T.textMD * T.shortcutGlyphScale)) }
                    if let symbol = combo.symbol { Image(systemName: symbol).font(.system(size: T.textMD * T.shortcutGlyphScale)) }
                    if !combo.glyphs.isEmpty { Text(combo.glyphs) }
                }
            }
        }
        .font(.navia(T.textMD))
        .foregroundStyle(T.t2.color)
        .fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(keys.map { ($0.globe ? "fn " : "") + ($0.symbol ?? "") + $0.glyphs }.joined(separator: ", "))
    }
}

/// a label with an optional note, and the keys at the right. `problem` shows in place of the note, in the error ink.
struct ShortcutRow<Keys: View>: View {
    let title: String
    var note: String? = nil
    var problem: String? = nil
    @ViewBuilder let keys: Keys

    var body: some View {
        HStack(spacing: T.shortcutRowGap) {
            VStack(alignment: .leading, spacing: T.px(1)) {
                Text(title).font(.navia(T.textMD)).foregroundStyle(T.t1.color)
                if let problem {
                    Text(problem).font(.navia(T.textSM)).foregroundStyle(T.dangerInk.color).fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.updatesFrequently)
                } else if let note {
                    Text(note).font(.navia(T.textSM)).foregroundStyle(T.t2.color).fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            keys
        }
        .padding(.vertical, T.infoRowPadY)
    }
}

extension ShortcutRow where Keys == ShortcutKeys {
    init(item: Shortcut) {
        self.init(title: item.title, note: item.note) { ShortcutKeys(keys: item.keys) }
    }
}

/// a heading over hairline rows, as the app's other list sheets have.
private struct ShortcutGroupView<Row: View, Item: Identifiable>: View {
    let title: String
    let items: [Item]
    @ViewBuilder let row: (Item) -> Row

    var body: some View {
        VStack(alignment: .leading, spacing: T.shortcutHeadGap) {
            DialogSectionHead(title: title) { EmptyView() }
            VStack(spacing: 0) {
                ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                    if index > 0 { Rectangle().fill(T.line.color).frame(height: 1) }
                    row(item)
                }
            }
        }
    }
}

/// a field in the style of the system's shortcut fields: click to record, the key in it once set, and a clear mark.
struct ShortcutRecorder: View {
    let action: GlobalAction
    let accent: RGBA
    @State private var hovering = false

    var body: some View {
        let store = GlobalKeys.shared
        let recording = store.recording == action.id
        let key = store.keys[action.id]
        Button { store.toggle(action.id) } label: {
            Text(text(recording: recording, held: store.held, key: key))
                .font(.navia(T.textSM))
                .foregroundStyle((key != nil && !recording || recording && !store.held.isEmpty ? T.t1 : T.t3).color)
                .lineLimit(1)
                .padding(.horizontal, key != nil && !recording ? T.keyClearRoom : T.chipPad)
                .frame(width: T.keyFieldW, height: T.chipH)
                .background(Capsule().fill((hovering && !recording ? T.hover : T.row).color))
                .animation(T.hover(hovering), value: hovering)
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .focusable(false)
        .onHover { hovering = $0 }
        .accessibilityLabel(L("{action} Shortcut", ["action": action.title]))
        .accessibilityValue(recording ? L("Recording") : key?.glyphs ?? L("None"))
        .focusRing(recording, accent)
        .overlay(alignment: .trailing) {
            if key != nil && !recording {
                ClearMark(label: L("Clear {action} Shortcut", ["action": action.title]), size: T.searchClearSM) { store.clear(action.id) }
                    .padding(.trailing, T.keyClearInset)
            }
        }
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { store.frames[action.id] = $0 }
    }

    /// the words the system's own shortcut lists use when none is set and while recording.
    private func text(recording: Bool, held: NSEvent.ModifierFlags, key: RecordedKey?) -> String {
        if recording { return held.isEmpty ? L("Press keys now") : KeyNames.modifiers(held) }
        return key?.glyphs ?? L("none")
    }
}

/// the app's own shortcuts, then a second title over the ones that work in other apps.
struct ShortcutsLayer: View {
    let shell: ShellModel

    var body: some View {
        DialogSheet(dismiss: { shell.closeShortcuts() }) {
            DialogTitle(text: L("Keyboard Shortcuts"))
        } content: {
            VStack(alignment: .leading, spacing: T.sheetSectionGap) {
                ForEach(MacShortcuts.groups) { group in
                    ShortcutGroupView(title: group.title, items: group.items) { item in
                        ShortcutRow(item: item).accessibilityElement(children: .combine)
                    }
                }
                inOtherApps.padding(.top, T.shortcutPartGap - T.sheetSectionGap)
            }
        } actions: {
            ActionButton(title: L("Done"), kind: .prominent(tint: shell.theme.accent)) { shell.closeShortcuts() }
        }
    }

    private var inOtherApps: some View {
        let keys = GlobalKeys.shared
        return VStack(alignment: .leading, spacing: T.shortcutTitleGap) {
            DialogTitle(text: L("In Other Apps"))
            VStack(alignment: .leading, spacing: T.sheetSectionGap) {
                ForEach(GlobalActions.groups) { group in
                    ShortcutGroupView(title: group.title, items: group.items.filter { keys.live($0.id) }) { action in
                        ShortcutRow(title: action.title, note: action.note, problem: keys.problem?.id == action.id ? keys.problem?.text : nil) {
                            ShortcutRecorder(action: action, accent: shell.theme.accent)
                        }
                        .accessibilityElement(children: .contain)
                    }
                }
            }
        }
    }
}
