import AppKit

/// The window that compares two texts (#135), as far as it is not the viewer's: what is dropped on it, its header's
/// buttons, its menu.
extension AppStore {
    /// The commands that do something in the window; the rest are for projects and stay out of its way.
    static let textComparisonCommands: Set<String> = [
        "file.compareText", "file.compareFolders", "view.whitespace", "view.wrap", "view.minimap", "view.fold", "view.foldBlock", "view.unfoldBlock",
        "view.foldAll", "view.unfoldAll", "view.fontUp", "view.fontDown", "view.uiFontUp", "view.uiFontDown", "view.theme",
        "nav.action", "nav.line", "nav.nextDiff", "nav.prevDiff",
    ]

    /// Whether a command does something in this window.
    func offers(_ command: String) -> Bool {
        if folders != nil { return Self.folderComparisonCommands.contains(command) }
        return !comparesTexts || Self.textComparisonCommands.contains(command)
    }

    /// The commands of this window, for Find Action.
    var offeredCommands: [AppCommand] { isComparisonWindow ? commands.filter { offers($0.id) } : commands + scriptCommands }

    /// File ▸ Compare Text…: two texts of the user's own compared, in a new window.
    func presentTextComparison() {
        (NSApp.delegate as? AppDelegate)?.openTextComparison()
    }

    /// The viewer of such a window asks nothing of the lists and panels the others have beside it.
    func setUpTextComparison() {
        viewer.onExit = nil
        viewer.onStepFile = nil
        viewer.onPeekFile = nil
        viewer.onWantsKeyboard = nil
        viewer.onDocumentChanged = nil
        viewer.onEdit = nil
        viewer.onLeave = nil
    }

    /// Files dropped on the window: read into the side they were dropped on; two at once fill both sides.
    func dropTexts(_ urls: [URL], on side: Side?) {
        let files = urls.filter(\.isFileURL)
        if files.count > 1 {
            readText(files[0], on: .left)
            readText(files[1], on: .right)
        } else if let file = files.first {
            readText(file, on: side ?? viewer.container?.canvas.editSide ?? .left)
        }
    }

    func readText(_ url: URL, on side: Side) {
        Task { @MainActor [weak self] in
            let read = await Task.detached(priority: .userInitiated) { TextComparison.read(url) }.value
            guard let self else { return }
            switch read {
            case .success(let file):
                self.viewer.putText(file, on: side)
                self.viewer.focusCanvas()
            case .failure(let refusal):
                self.showToast(refusal.reason)
            }
        }
    }

    func swapTexts() {
        viewer.swapTexts()
        viewer.focusCanvas()
    }

    func clearTexts() {
        viewer.focusCanvas()
        guard let cleared = viewer.clearTexts() else { return }
        showToast(L("Cleared", "已清空"), action: ToastAction(title: L("Undo", "撤销")) { [weak self] in
            self?.viewer.restoreTexts(cleared)
            self?.viewer.focusCanvas()
        })
    }

    func textContextMenu() -> NSMenu {
        let menu = NSMenu()
        let canvas = viewer.container?.canvas
        func add(_ title: String, enabled: Bool = true, _ action: @escaping () -> Void) {
            let item = ClosureMenuItem(title, handler: action)
            item.enabledWhen = { enabled }
            menu.addItem(item)
        }
        // With nothing selected, the line of the caret, as in the viewer.
        add(L("Cut", "剪切")) { [weak canvas] in canvas?.cut(nil) }
        add(L("Copy", "复制")) { [weak canvas] in canvas?.copy(nil) }
        add(L("Paste", "粘贴"), enabled: NSPasteboard.general.availableType(from: [.string]) != nil) { [weak canvas] in canvas?.paste(nil) }
        add(L("Select All", "全选")) { [weak canvas] in canvas?.selectAll(nil) }
        menu.addItem(.separator())
        add(L("Swap Sides", "交换两侧"), enabled: viewer.hasTexts) { [weak self] in self?.swapTexts() }
        add(L("Clear Both Sides", "清空两侧"), enabled: viewer.hasTexts) { [weak self] in self?.clearTexts() }
        return menu
    }
}
