import AppKit
import NaviaCoreFFI
import UniformTypeIdentifiers

/// Settings > Backup: saving the settings to a file and loading one. the core decides what goes in and what may come
/// out, this hands it the defaults, asks, and opens the app again.
@MainActor enum SettingsStore {
    /// how the core takes stored bytes.
    private static let dataKey = "$data"
    private static let openAtLogin = "openAtLogin"

    private static var dataDir: String? { CoreMode.dataDir }
    /// a scripted run without a folder of its own leaves the real app's import alone.
    private static var usable: Bool { !CoreMode.useSample && (!CoreMode.isTestRun || dataDir != nil) }

    /// only what this app saved, never the launch arguments or the system's own defaults.
    private static var saved: [String: Any] {
        Bundle.main.bundleIdentifier.flatMap { UserDefaults.standard.persistentDomain(forName: $0) } ?? [:]
    }

    /// the defaults as JSON, with the login item the system keeps.
    static func json() -> String {
        var store = saved.compactMapValues(plain)
        store[openAtLogin] = OpenAtLogin().isOn
        return text(store)
    }

    private static func plain(_ value: Any) -> Any? {
        switch value {
        case let data as Data: [dataKey: data.base64EncodedString()]
        case let map as [String: Any]: map.compactMapValues(plain)
        case let list as [Any]: list.compactMap(plain)
        default: JSONSerialization.isValidJSONObject([value]) ? value : nil
        }
    }

    private static func text(_ object: Any) -> String {
        (try? JSONSerialization.data(withJSONObject: object)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
    }

    /// at launch, before anything reads a default: writes a waiting import.
    static func applyStaged() {
        guard usable, settingsImportWaiting(dataDir: dataDir), let writes = stagedSettings(dataDir: dataDir, store: json()) else { return }
        let defaults = UserDefaults.standard
        for (key, text) in writes {
            guard let value = try? JSONSerialization.jsonObject(with: Data(text.utf8), options: .fragmentsAllowed) else { continue }
            if key == openAtLogin {
                let login = OpenAtLogin()
                if let on = value as? Bool, on != login.isOn { login.set(on) }
            } else if value is NSNull {
                defaults.removeObject(forKey: key)
            } else if let encoded = (value as? [String: Any])?[dataKey] as? String {
                defaults.set(Data(base64Encoded: encoded), forKey: key)
            } else {
                defaults.set(value, forKey: key)
            }
        }
        do { try stagedSettingsDone(dataDir: dataDir) } catch { Log.app.error("settings import: \(error)") }
    }

    /// defaults this app saved that nobody sorted into the settings file or out of it.
    static func unclassified() -> [String] { unclassifiedSettings(names: saved.keys.sorted()) }
}

extension ShellModel {
    private var settingsCore: NaviaCore? { (library as? CoreLibraryModel)?.core }
    var canExportSettings: Bool { settingsCore != nil }
    var canImportSettings: Bool { settingsCore?.canImportSettings() == true }

    func askExportSettings() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = settingsFileName()
        panel.allowedContentTypes = [.json]
        if panel.runModal() == .OK, let url = panel.url { exportSettings(to: url) }
    }

    func exportSettings(to url: URL) {
        guard let core = settingsCore else { return }
        let (store, version) = (SettingsStore.json(), AppUpdates.versionForAgent)
        Task { [weak self] in
            let failure = await Task.detached { () -> String? in
                do { try core.exportSettings(path: url.path, store: store, version: version); return nil } catch { return "\(error)" }
            }.value
            if let failure { Log.app.error("settings export: \(failure)") }
            self?.showToast(failure == nil ? L("Settings exported") : L("Couldn't save the settings file."))
        }
    }

    func askImportSettings() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [.json]
        if panel.runModal() == .OK, let url = panel.url { askToImport(url) }
    }

    func askToImport(_ url: URL) {
        guard let core = settingsCore else { return }
        Task { [weak self] in
            let read = await Task.detached { Result { () -> (NaviaSettingsFile, Bool) in
                let file = try readSettingsFile(path: url.path)
                return (file, core.ownsSettingsFile(file: file))
            } }.value
            guard let self, self.settingsCore === core, core.canImportSettings() else { return }
            switch read {
            case .success(let (file, own)):
                self.confirm(ConfirmRequest(title: L("Replace your settings?"), message: Self.importText(file, name: url.lastPathComponent, own: own),
                                            confirmTitle: L("Import and Restart"), compact: true) { [weak self] in self?.importSettings(file) })
            case .failure(let error):
                self.showToast(Self.problem(error))
            }
        }
    }

    private static func problem(_ error: Error) -> String {
        switch error as? SettingsFileProblem {
        case .NotSettings: L("This isn't a Navia settings file.")
        case .Damaged: L("This settings file is damaged.")
        case .Unreadable, nil: L("That file couldn't be read.")
        }
    }

    /// `own`: saved by this account, so everything in it comes across.
    private static func importText(_ file: NaviaSettingsFile, name: String, own: Bool) -> String {
        var lines = [own ? L("Importing “{file}” will replace your current settings. Your listening history will be merged, and the app will restart to apply the changes.", ["file": name])
            : L("This file is from another account. Only its settings and equalizer presets will be imported, and the app will restart to apply the changes.")]
        if file.newer() { lines.append(L("It's from a newer Navia, so a few settings may be left out.")) }
        return lines.joined(separator: "\n\n")
    }

    /// keeps the file for the next launch and opens the app again: the running app saves its settings until it quits.
    func importSettings(_ file: NaviaSettingsFile) {
        guard let core = settingsCore else { return }
        let (store, version) = (SettingsStore.json(), AppUpdates.versionForAgent)
        Task { [weak self] in
            let failure = await Task.detached { () -> String? in
                do { try core.stageSettingsImport(file: file, store: store, version: version); return nil } catch { return "\(error)" }
            }.value
            if let failure {
                Log.app.error("settings import: \(failure)")
                self?.showToast(L("Couldn't import the settings."))
            } else {
                Relaunch.now()
            }
        }
    }

    /// after the relaunch, once the library has taken its part.
    func tellImported() {
        guard let done = settingsCore?.takeImportedSettings() else { return }
        let connected = (library as? CoreLibraryModel)?.spotify?.isOn == true
        if !done.complete {
            showToast(L("Some settings couldn't be imported."))
        } else if done.twoWay, !connected {
            showToast(L("Settings imported. Connect Spotify in Settings to keep your two-way playlists in sync."))
        } else {
            showToast(L("Settings imported"))
        }
    }
}

/// quits, and opens the app again once this process is gone, so two copies never write the same settings.
enum Relaunch {
    private static let script = "while kill -0 \"$0\" 2>/dev/null; do sleep 0.1; done; app=\"$1\"; shift; exec /usr/bin/open -n \"$app\" --args \"$@\""

    @MainActor static func now() {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        var command = script
        #if DEBUG
        // `open` drops the environment, and a check copy with its own home must come back to it.
        if ProcessInfo.processInfo.environment["CFFIXED_USER_HOME"] != nil {
            command = command.replacingOccurrences(of: "/usr/bin/open -n \"$app\" --args", with: "\"$app/Contents/MacOS/Navia\"")
        }
        #endif
        process.arguments = ["-c", command, String(ProcessInfo.processInfo.processIdentifier), Bundle.main.bundlePath] + ProcessInfo.processInfo.arguments.dropFirst()
        do { try process.run() } catch {
            Log.app.error("relaunch: \(error)")
            return
        }
        NSApp.terminate(nil)
    }
}
