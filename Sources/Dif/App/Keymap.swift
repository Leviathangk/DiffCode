import AppKit
import UniformTypeIdentifiers

/// The user's own shortcuts (#74): any command's key changed, taken away or given one where it had none, each back to
/// its default on its own or all at once, and carried to another Mac in a file.
enum Keymap {
    /// Puts the user's shortcuts in place of the defaults; an empty one leaves a command none. Keys handled outside the
    /// menu stay as they are.
    static func apply(_ shortcuts: [String: String], to commands: [AppCommand]) -> [AppCommand] {
        guard !shortcuts.isEmpty else { return commands }
        return commands.map { command in
            guard !command.isFixed, let label = shortcuts[command.id] else { return command }
            var changed = command
            let parsed = KeyLabel.parse(label)
            changed.key = parsed?.key ?? ""
            changed.modifiers = parsed?.modifiers ?? []
            return changed
        }
    }

    /// Keys the system, the Edit and Window menus or every text field keep for themselves.
    static let reserved: Set<String> = ["⌘C", "⌘V", "⌘X", "⌘A", "⌘Z", "⇧⌘Z", "⌘Q", "⌘W", "⌘H", "⌥⌘H", "⌘M", "⌘,",
                                        "⌘F", "⌘G", "⇧⌘G", "⌃⌘F", "⌘`", "⌘⇥"]

    /// Why a key can't be a command's shortcut, when it can't.
    static func refusal(key: String, modifiers: NSEvent.ModifierFlags) -> String? {
        let label = KeyLabel.describe(key: key, modifiers: modifiers)
        if reserved.contains(label) {
            return L("\(label) is kept by macOS or for editing.", "\(label) 留给系统或复制、粘贴、撤销等编辑操作。")
        }
        let function = key.unicodeScalars.first.map { (NSF1FunctionKey...NSF35FunctionKey).contains(Int($0.value)) } ?? false
        if modifiers.isDisjoint(with: [.command, .control, .option]) && !function {
            return L("A shortcut needs ⌘, ⌃ or ⌥, unless it is an F key.", "快捷键要带 ⌘、⌃ 或 ⌥，F1–F12 等功能键除外。")
        }
        return nil
    }

    static let fileHeader = "# DiffCode keymap: a command and its keys on each line; nothing after = no shortcut"

    /// The keymap file: the shortcuts the user changed, one "id=keys" a line, "id=" for one taken away.
    static func fileText(_ shortcuts: [String: String]) -> String {
        ([fileHeader] + shortcuts.keys.sorted().map { "\($0)=\(shortcuts[$0] ?? "")" }).joined(separator: "\n") + "\n"
    }

    /// The shortcuts a keymap file holds, for the commands `known`; lines that aren't one are passed over.
    static func parseFile(_ text: String, known: Set<String>) -> [String: String] {
        var out: [String: String] = [:]
        for line in text.split(whereSeparator: \.isNewline) {
            let line = line.trimmingCharacters(in: .whitespaces)
            guard !line.isEmpty, !line.hasPrefix("#"), let equals = line.firstIndex(of: "=") else { continue }
            let id = line[..<equals].trimmingCharacters(in: .whitespaces)
            let keys = line[line.index(after: equals)...].trimmingCharacters(in: .whitespaces)
            guard known.contains(id) else { continue }
            if keys.isEmpty {
                out[id] = ""
            } else if let parsed = KeyLabel.parse(keys) {
                out[id] = KeyLabel.describe(key: parsed.key, modifiers: parsed.modifiers)
            }
        }
        return out
    }

    /// The user's shortcut for `id` written into `shortcuts`, or nothing at all when it is the default again.
    static func put(_ shortcuts: inout [String: String], defaults: [AppCommand], id: String, key: String, modifiers: NSEvent.ModifierFlags) {
        if let command = defaults.first(where: { $0.id == id }), command.key == key, command.modifiers == modifiers || key.isEmpty {
            shortcuts[id] = nil
        } else {
            shortcuts[id] = key.isEmpty ? "" : KeyLabel.describe(key: key, modifiers: modifiers)
        }
    }
}

extension Notification.Name {
    /// The user changed a shortcut (#74): the menu bar is built again with it.
    static let difShortcutsChanged = Notification.Name("DifShortcutsChanged")
}

extension AppStore {
    /// A command's keys as they are now ("⌘F"), empty when it has none.
    func shortcutLabel(_ id: String) -> String {
        commands.first { $0.id == id }?.shortcut ?? ""
    }

    /// A tooltip with the command's keys after it, "Find in File (⌘F)", or just the text when it has none: the keys
    /// the user gave it, not the default (#74).
    func tip(_ text: String, _ id: String) -> String {
        let keys = shortcutLabel(id)
        return keys.isEmpty ? text : "\(text) (\(keys))"
    }

    func shortcutChanged(_ id: String) -> Bool { settings.shortcuts[id] != nil }

    private func shortcutsChanged() {
        settings.save()
        NotificationCenter.default.post(name: .difShortcutsChanged, object: nil)
    }

    /// Gives a command a shortcut, or none (an empty key), and takes the key from any other command that had it,
    /// saying which. A command that counts only in a terminal and one that doesn't can have the same key (#121).
    func setShortcut(_ id: String, key: String, modifiers: NSEvent.ModifierFlags) {
        let defaults = defaultCommands
        var shortcuts = settings.shortcuts
        var taken: [String] = []
        if !key.isEmpty {
            let inTerminal = defaults.first { $0.id == id }?.inTerminal ?? false
            for command in commands where command.id != id && !command.isFixed && command.inTerminal == inTerminal
                && command.matches(key: key, modifiers: modifiers) {
                Keymap.put(&shortcuts, defaults: defaults, id: command.id, key: "", modifiers: [])
                taken.append(command.title.replacingOccurrences(of: "…", with: ""))
            }
        }
        Keymap.put(&shortcuts, defaults: defaults, id: id, key: key, modifiers: modifiers)
        settings.shortcuts = shortcuts
        shortcutsChanged()
        if !taken.isEmpty {
            let keys = KeyLabel.describe(key: key, modifiers: modifiers)
            let names = taken.joined(separator: L(", ", "、"))
            showToast(L("\(keys) no longer runs \(names)", "\(keys) 不再用于「\(names)」"))
        }
    }

    /// Puts a command's default shortcut back.
    func resetShortcut(_ id: String) {
        settings.shortcuts[id] = nil
        shortcutsChanged()
    }

    /// Puts every default shortcut back, with a way to undo it.
    func resetAllShortcuts() {
        let before = settings.shortcuts
        guard !before.isEmpty else { return }
        settings.shortcuts = [:]
        shortcutsChanged()
        showToast(L("Default shortcuts are back", "已恢复默认快捷键"), action: ToastAction(title: L("Undo", "撤销")) { [weak self] in
            self?.settings.shortcuts = before
            self?.shortcutsChanged()
        })
    }

    func presentImportShortcuts() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [.plainText]
        panel.prompt = L("Import", "导入")
        panel.message = L("Choose a DiffCode keymap file.", "选择一个 DiffCode 快捷键文件。")
        let done: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            if response == .OK, let url = panel.url { self?.importShortcuts(from: url) }
        }
        if let window { panel.beginSheetModal(for: window, completionHandler: done) } else { done(panel.runModal()) }
    }

    func presentExportShortcuts() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.plainText]
        panel.nameFieldStringValue = "DiffCode keymap.txt"
        let done: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            if response == .OK, let url = panel.url { self?.exportShortcuts(to: url) }
        }
        if let window { panel.beginSheetModal(for: window, completionHandler: done) } else { done(panel.runModal()) }
    }

    /// Takes the shortcuts in a keymap file in place of the user's own; the rest go back to their defaults.
    func importShortcuts(from url: URL) {
        guard let data = try? Data(contentsOf: url), let text = String(data: data, encoding: .utf8) else {
            showToast(L("Couldn't read the file", "无法读取这个文件"))
            return
        }
        let known = Set(defaultCommands.filter { !$0.isFixed }.map(\.id))
        let shortcuts = Keymap.parseFile(text, known: known)
        if shortcuts.isEmpty && !text.contains(Keymap.fileHeader) {
            showToast(L("This file holds no DiffCode shortcuts", "这个文件里没有 DiffCode 的快捷键"))
            return
        }
        settings.shortcuts = shortcuts
        shortcutsChanged()
        showToast(L("Imported \(shortcuts.count) shortcuts; the others are the defaults", "已导入 \(shortcuts.count) 个快捷键，其余为默认"))
    }

    func exportShortcuts(to url: URL) {
        do {
            try Keymap.fileText(settings.shortcuts).write(to: url, atomically: true, encoding: .utf8)
            showToast(L("Exported \(settings.shortcuts.count) changed shortcuts", "已导出 \(settings.shortcuts.count) 个改过的快捷键"))
        } catch {
            showToast(L("Couldn't write the file: \(error.localizedDescription)", "无法写入文件：\(error.localizedDescription)"))
        }
    }
}

/// Waits for the keys of a command's new shortcut while the keymap shows (#74): Esc stops, ⌫ takes the shortcut away,
/// anything else becomes it unless it is a key DiffCode can't give away. The keys go nowhere else meanwhile.
@MainActor @Observable
final class ShortcutRecorder {
    private(set) var commandID: String?
    @ObservationIgnored private var monitor: Any?

    func start(_ id: String, in store: AppStore) {
        stop()
        commandID = id
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .leftMouseDown]) { [weak self, weak store] event in
            guard let self, let store, let id = self.commandID else { return event }
            // A click anywhere stops it; a click on a line starts it again there.
            if event.type == .leftMouseDown {
                self.stop()
                return event
            }
            let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
            if modifiers.isEmpty, event.keyCode == 53 {
                self.stop()
                return nil
            }
            if modifiers.isEmpty, event.keyCode == 51 || event.keyCode == 117 {
                self.stop()
                store.setShortcut(id, key: "", modifiers: [])
                return nil
            }
            guard let key = KeyLabel.key(of: event) else { return nil }
            if let why = Keymap.refusal(key: key, modifiers: modifiers) {
                store.showToast(why)
                return nil
            }
            self.stop()
            store.setShortcut(id, key: key, modifiers: modifiers)
            return nil
        }
    }

    func stop() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        commandID = nil
    }
}
