import AppKit
import Carbon
import NaviaCoreFFI

/// an action that also works while another app is in front. the ids are the core's `GlobalAction` ids, the same in
/// every app.
struct GlobalAction: Identifiable, Equatable {
    let id: String
    let title: String
    var note: String? = nil
}

struct GlobalGroup: Identifiable {
    let title: String
    let items: [GlobalAction]
    var id: String { title }
}

/// none has a key at first.
enum GlobalActions {
    static var groups: [GlobalGroup] {
        [
            GlobalGroup(title: L("Basics"), items: [
                GlobalAction(id: "volumeUp", title: L("Increase Volume")),
                GlobalAction(id: "volumeDown", title: L("Decrease Volume")),
                GlobalAction(id: "mute", title: L("Mute")),
                GlobalAction(id: "playPause", title: L("Play or Pause"), note: L("For keyboards without media keys")),
                GlobalAction(id: "next", title: L("Next")),
                GlobalAction(id: "previous", title: L("Previous")),
            ]),
            GlobalGroup(title: L("Switches"), items: [
                GlobalAction(id: "shuffle", title: L("Shuffle")),
                GlobalAction(id: "repeat", title: L("Repeat"), note: L("Goes from Off to All to One")),
                GlobalAction(id: "autoplay", title: L("Autoplay")),
                GlobalAction(id: "privateMode", title: L("Private Mode")),
                GlobalAction(id: "equalizer", title: L("Equalizer")),
                GlobalAction(id: "reverb", title: L("Reverb")),
                GlobalAction(id: "discord", title: L("Discord Status")),
            ]),
            GlobalGroup(title: L("Current Song"), items: [
                GlobalAction(id: "favorite", title: L("Favorite")),
                GlobalAction(id: "suggestLess", title: L("Suggest Less")),
                GlobalAction(id: "seekBack", title: L("Seek Back 10 Seconds")),
                GlobalAction(id: "seekForward", title: L("Seek Forward 10 Seconds")),
            ]),
            GlobalGroup(title: L("Windows"), items: [
                GlobalAction(id: "miniPlayer", title: L("Mini Player")),
                GlobalAction(id: "fullScreenPlayer", title: L("Full Screen Player")),
                GlobalAction(id: "playerPosition", title: L("Right Dock or Bottom Bar")),
            ]),
        ]
    }

    static var all: [GlobalAction] { groups.flatMap(\.items) }
    nonisolated static let ids = ["volumeUp", "volumeDown", "mute", "playPause", "next", "previous", "shuffle", "repeat", "autoplay", "privateMode", "equalizer",
                      "reverb", "discord", "favorite", "suggestLess", "seekBack", "seekForward", "miniPlayer", "fullScreenPlayer", "playerPosition"]
}

/// a key with ⌃ ⌥ ⇧ ⌘ only, shown in the menus' order with the key as the current layout prints it.
struct RecordedKey: Equatable {
    let code: UInt16
    let mods: NSEvent.ModifierFlags

    var glyphs: String { KeyNames.modifiers(mods) + KeyNames.name(code) }

    var carbonModifiers: UInt32 {
        var flags = 0
        if mods.contains(.command) { flags |= cmdKey }
        if mods.contains(.shift) { flags |= shiftKey }
        if mods.contains(.option) { flags |= optionKey }
        if mods.contains(.control) { flags |= controlKey }
        return UInt32(flags)
    }

    /// saved as the core's `Combo` text, `ctrl+alt+shift+meta+<code>`, so both apps read one format.
    var text: String {
        let names: [(NSEvent.ModifierFlags, String)] = [(.control, "ctrl"), (.option, "alt"), (.shift, "shift"), (.command, "meta")]
        return (names.filter { mods.contains($0.0) }.map(\.1) + [String(code)]).joined(separator: "+")
    }

    init(code: UInt16, mods: NSEvent.ModifierFlags) {
        self.code = code
        self.mods = mods
    }

    init?(text: String) {
        var parts = text.split(separator: "+", omittingEmptySubsequences: false).map(String.init)
        guard let last = parts.popLast(), let code = UInt16(last) else { return nil }
        var mods = NSEvent.ModifierFlags()
        for part in parts {
            switch part {
            case "ctrl": mods.insert(.control)
            case "alt": mods.insert(.option)
            case "shift": mods.insert(.shift)
            case "meta": mods.insert(.command)
            default: return nil
            }
        }
        self.init(code: code, mods: mods)
    }
}

enum KeyNames {
    static let relevant: NSEvent.ModifierFlags = [.control, .option, .shift, .command]

    static func modifiers(_ mods: NSEvent.ModifierFlags) -> String {
        (mods.contains(.control) ? "⌃" : "") + (mods.contains(.option) ? "⌥" : "") + (mods.contains(.shift) ? "⇧" : "") + (mods.contains(.command) ? "⌘" : "")
    }

    // virtual key codes of the keys that print nothing
    private static let special: [UInt16: String] = [
        36: "↩", 76: "⌤", 48: "⇥", 51: "⌫", 117: "⌦", 123: "←", 124: "→", 125: "↓", 126: "↑",
        115: "↖", 119: "↘", 116: "⇞", 121: "⇟", 122: "F1", 120: "F2", 99: "F3", 118: "F4", 96: "F5", 97: "F6",
        98: "F7", 100: "F8", 101: "F9", 109: "F10", 103: "F11", 111: "F12", 105: "F13", 107: "F14", 113: "F15",
        106: "F16", 64: "F17", 79: "F18", 80: "F19", 90: "F20",
    ]

    private static let keypad: [UInt16: String] = [
        82: "0", 83: "1", 84: "2", 85: "3", 86: "4", 87: "5", 88: "6", 89: "7", 91: "8", 92: "9",
        65: ".", 67: "*", 69: "+", 75: "/", 78: "-", 81: "=", 71: "⌧",
    ]
    private static let functionKeys: Set<UInt16> = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90]
    private static let moving: Set<UInt16> = [123, 124, 125, 126, 115, 119, 116, 121, 117, 114]

    /// keys that type nothing, which may be a shortcut with no modifier.
    static func standsAlone(_ code: UInt16) -> Bool { functionKeys.contains(code) || moving.contains(code) || keypad[code] != nil }

    static func isFunctionKey(_ code: UInt16) -> Bool { functionKeys.contains(code) }
    static func isMoving(_ code: UInt16) -> Bool { moving.contains(code) }

    static func name(_ code: UInt16) -> String {
        if code == 49 { return L("Space") }
        if code == 53 { return L("Esc") }
        if code == 114 { return L("Insert") }
        if let pad = keypad[code] { return L("Keypad {key}", ["key": pad]) }
        return special[code] ?? printed(code) ?? "#\(code)"
    }

    /// the key's character with no modifiers, so ⇧⌘1 reads as itself and not ⇧⌘!.
    private static func printed(_ code: UInt16) -> String? {
        guard let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
              let raw = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) else { return nil }
        let data = Unmanaged<CFData>.fromOpaque(raw).takeUnretainedValue() as Data
        var dead: UInt32 = 0
        var chars = [UniChar](repeating: 0, count: 4)
        var length = 0
        let status = data.withUnsafeBytes { bytes in
            UCKeyTranslate(bytes.baseAddress!.assumingMemoryBound(to: UCKeyboardLayout.self), code, UInt16(kUCKeyActionDisplay), 0,
                           UInt32(LMGetKbdType()), OptionBits(kUCKeyTranslateNoDeadKeysBit), &dead, chars.count, &length, &chars)
        }
        guard status == noErr, length > 0 else { return nil }
        let text = String(utf16CodeUnits: chars, count: length).uppercased()
        return text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : text
    }
}

/// keys a global shortcut may not take: the system's own shortcuts that are on, and the keys every app relies on.
enum ReservedKeys {
    private static let standard: [(UInt16, NSEvent.ModifierFlags)] = [
        (12, .command), (13, .command), (4, .command), (46, .command), (48, .command), (50, .command), (49, .command), (43, .command),
        (8, .command), (9, .command), (7, .command), (6, .command), (0, .command), (1, .command), (45, .command), (31, .command),
        (35, .command), (3, .command), (17, .command),
        (4, [.option, .command]), (53, [.option, .command]), (49, [.option, .command]),
        (48, [.shift, .command]), (6, [.shift, .command]), (12, [.shift, .command]), (20, [.shift, .command]),
        (21, [.shift, .command]), (23, [.shift, .command]), (44, [.shift, .command]),
        (12, [.control, .command]), (3, [.control, .command]), (49, [.control, .command]),
        (49, .control), (12, [.option, .shift, .command]),
        (51, .command), (51, .option), (117, .option), (48, .shift),
    ]

    // moving and selecting in text
    private static let arrows: [UInt16] = [123, 124, 125, 126]
    private static let textMods: [NSEvent.ModifierFlags] = [.shift, .command, [.shift, .command], .option, [.shift, .option]]

    /// read when a field records, so a system shortcut switched on meanwhile counts.
    static func contains(_ key: RecordedKey) -> Bool {
        let fixed = standard.map { RecordedKey(code: $0.0, mods: $0.1) } + arrows.flatMap { code in textMods.map { RecordedKey(code: code, mods: $0) } }
        return fixed.contains(key) || symbolic().contains(where: { $0 == key })
    }

    /// the system's symbolic hot keys that are switched on (Spotlight, Mission Control, screenshots, input sources).
    private static func symbolic() -> [RecordedKey] {
        var list: Unmanaged<CFArray>?
        guard CopySymbolicHotKeys(&list) == noErr, let entries = list?.takeRetainedValue() as? [[String: Any]] else { return [] }
        return entries.compactMap { entry in
            guard (entry[kHISymbolicHotKeyEnabled] as? Bool) == true, let code = entry[kHISymbolicHotKeyCode] as? Int, code < 0xFFFF,
                  let carbon = entry[kHISymbolicHotKeyModifiers] as? Int else { return nil }
            // fn comes with the F keys, and with the arrow and page keys along with other modifiers.
            // fn alone on a typing or arrow key is a Globe shortcut that a recorded key never meets.
            if carbon & 0x20000 != 0 && !KeyNames.isFunctionKey(UInt16(code))
                && !(KeyNames.isMoving(UInt16(code)) && carbon & (cmdKey | shiftKey | optionKey | controlKey) != 0) { return nil }
            var mods = NSEvent.ModifierFlags()
            if carbon & cmdKey != 0 { mods.insert(.command) }
            if carbon & shiftKey != 0 { mods.insert(.shift) }
            if carbon & optionKey != 0 { mods.insert(.option) }
            if carbon & controlKey != 0 { mods.insert(.control) }
            return RecordedKey(code: UInt16(code), mods: mods)
        }
    }
}

/// the keys set, registered with Carbon's hot keys, which need no permission. the field that is recording takes every key
/// down first, and the hot keys rest meanwhile so a key already set can be recorded again.
@MainActor @Observable final class GlobalKeys {
    static let shared = GlobalKeys()
    private static let defaultsKey = "globalShortcuts"
    private nonisolated static let signature: OSType = 0x4E41_5649 // "NAVI"

    private(set) var keys: [String: RecordedKey]
    private(set) var recording: String?
    private(set) var held = NSEvent.ModifierFlags()
    private(set) var problem: (id: String, text: String)?
    @ObservationIgnored var frames: [String: CGRect] = [:]
    @ObservationIgnored private weak var window: NSWindow?
    @ObservationIgnored private weak var shell: ShellModel?
    @ObservationIgnored private var registered: [EventHotKeyRef] = []
    @ObservationIgnored private var handler: EventHandlerRef?

    private init() {
        let saved = UserDefaults.standard.dictionary(forKey: Self.defaultsKey) as? [String: String] ?? [:]
        keys = saved.compactMapValues(RecordedKey.init(text:)).filter { GlobalActions.ids.contains($0.key) }
    }

    func start(shell: ShellModel) {
        self.shell = shell
        guard handler == nil else { return }
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
            var id = EventHotKeyID()
            let status = GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID), nil,
                                           MemoryLayout<EventHotKeyID>.size, nil, &id)
            guard status == noErr, id.signature == GlobalKeys.signature, GlobalActions.ids.indices.contains(Int(id.id)) else { return OSStatus(eventNotHandledErr) }
            let action = GlobalActions.ids[Int(id.id)]
            MainActor.assumeIsolated { GlobalKeys.shared.perform(action) }
            return noErr
        }, 1, &spec, nil, &handler)
        register()
        followFavorites()
    }

    /// the server turning favorites off or on takes the Favorite key away or gives it back.
    private func followFavorites() {
        withObservationTracking { _ = shell?.player.favoritesOn } onChange: {
            Task { @MainActor [weak self] in
                guard let self else { return }
                if !self.live("favorite") && self.recording == "favorite" { self.cancel() }
                self.register()
                self.followFavorites()
            }
        }
    }

    /// whether the action is offered now: Favorite only while the server has favorites.
    func live(_ id: String) -> Bool { id != "favorite" || shell?.player.favoritesOn != false }

    private func register() {
        for ref in registered { UnregisterEventHotKey(ref) }
        registered = []
        guard recording == nil else { return }
        for (index, id) in GlobalActions.ids.enumerated() where live(id) {
            guard let key = keys[id] else { continue }
            var ref: EventHotKeyRef?
            let status = RegisterEventHotKey(UInt32(key.code), key.carbonModifiers, EventHotKeyID(signature: Self.signature, id: UInt32(index)),
                                             GetApplicationEventTarget(), OptionBits(kEventHotKeyExclusive), &ref)
            if status == noErr, let ref { registered.append(ref) } else { Log.app.error("global shortcut \(id, privacy: .public) not registered: \(status)") }
        }
    }

    /// no other app holds the key: registering it for a moment works.
    private func free(_ key: RecordedKey) -> Bool {
        var ref: EventHotKeyRef?
        let status = RegisterEventHotKey(UInt32(key.code), key.carbonModifiers, EventHotKeyID(signature: Self.signature, id: UInt32.max),
                                         GetApplicationEventTarget(), OptionBits(kEventHotKeyExclusive), &ref)
        if let ref { UnregisterEventHotKey(ref) }
        return status == noErr
    }

    private func save() {
        UserDefaults.standard.set(keys.mapValues(\.text), forKey: Self.defaultsKey)
        register()
    }

    func toggle(_ id: String) {
        if recording == id { cancel() } else { startRecording(id) }
    }

    private func startRecording(_ id: String) {
        recording = id
        held = []
        problem = nil
        window = NSApp.keyWindow
        register()
    }

    func cancel() {
        problem = nil
        guard recording != nil else { return }
        recording = nil
        held = []
        register()
    }

    func clear(_ id: String) {
        keys[id] = nil
        if problem?.id == id { problem = nil }
        save()
    }

    /// esc alone cancels. anything else is checked, then set, or refused with a note while recording goes on.
    func press(_ event: NSEvent) {
        guard let id = recording else { return }
        let mods = event.modifierFlags.intersection(KeyNames.relevant)
        if event.keyCode == 53 && mods.isEmpty { return cancel() }
        let key = RecordedKey(code: event.keyCode, mods: mods)
        if mods.isEmpty && !KeyNames.standsAlone(event.keyCode) { return refuse(id, L("{key} needs ⌃, ⌥, ⇧ or ⌘.", ["key": key.glyphs])) }
        if ReservedKeys.contains(key) { return refuse(id, L("{key} is reserved by macOS.", ["key": key.glyphs])) }
        if let other = owner(of: key, besides: id) { return refuse(id, L("{key} is already used for {action}.", ["key": key.glyphs, "action": other])) }
        if !free(key) { return refuse(id, L("{key} is already used by another app.", ["key": key.glyphs])) }
        keys[id] = key
        recording = nil
        held = []
        problem = nil
        save()
    }

    func flags(_ event: NSEvent) {
        held = event.modifierFlags.intersection(KeyNames.relevant)
    }

    /// a click anywhere but the recording field ends recording, as the system's own shortcut fields do.
    func click(_ event: NSEvent) {
        guard let id = recording else { return }
        guard let clicked = event.window, clicked === window, let content = clicked.contentView, let frame = frames[id] else { return cancel() }
        let point = CGPoint(x: event.locationInWindow.x, y: content.bounds.height - event.locationInWindow.y)
        if !frame.contains(point) { cancel() }
    }

    private func refuse(_ id: String, _ text: String) {
        problem = (id, text)
        held = []
    }

    private func owner(of key: RecordedKey, besides id: String) -> String? {
        if let other = GlobalActions.all.first(where: { $0.id != id && keys[$0.id] == key }) { return other.title }
        let title = GlobalActions.all.first { $0.id == id }?.title
        // a global key also takes the key inside Navia, so its menu commands count unless they do the same thing.
        // keys with no ⌃ ⌥ ⌘ only act in a list, a player view or Roundup, so they don't.
        guard !key.mods.isDisjoint(with: [.control, .option, .command]) else { return nil }
        for group in MacShortcuts.groups {
            for item in group.items where item.title != title && item.keys.contains(where: { !$0.globe && $0.glyphs == key.glyphs }) {
                return item.title
            }
        }
        return nil
    }

    /// each calls what the app's own control for it calls.
    private func perform(_ id: String) {
        guard let shell, live(id) else { return }
        let player = shell.player
        let station = player.station != nil
        switch id {
        case "volumeUp": player.stepVolume(1)
        case "volumeDown": player.stepVolume(-1)
        case "mute": player.isMuted.toggle()
        case "playPause": player.togglePlayPause()
        case "next": if !station { player.next() }
        case "previous": if !station { player.previous() }
        case "shuffle": if !station { player.shuffle.toggle() }
        case "repeat": if !station { player.repeatMode = player.repeatMode.next }
        case "autoplay": player.autoplayEnabled.toggle()
        case "privateMode": player.privateMode.toggle()
        case "equalizer": shell.toggleEqualizer()
        case "reverb": shell.toggleReverb()
        case "discord": shell.discordStatus.toggle()
        case "favorite": if !station { player.toggleFavorite() }
        case "suggestLess":
            if !station, let song = player.current { shell.toggleRecommending(.song, id: song.id, name: song.title) }
        case "seekBack": if player.current != nil { player.seek(to: max(0, player.position - 10)) }
        case "seekForward": if let song = player.current { player.seek(to: min(Double(song.duration), player.position + 10)) }
        case "miniPlayer": MiniPlayer.shared.toggle(shell: shell)
        case "fullScreenPlayer":
            guard player.current != nil else { return }
            shell.showMainWindow()
            shell.setExpanded(!shell.expanded)
        case "playerPosition": shell.playerMode = shell.playerMode == .dock ? .bar : .dock
        default: break
        }
    }
}
