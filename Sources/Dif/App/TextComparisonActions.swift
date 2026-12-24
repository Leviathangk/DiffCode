import AppKit

/// The window that compares two texts (#135) or two files (#174), as far as it is not the viewer's: what is dropped on
/// it, its header's buttons, its menu.
extension AppStore {
    /// The commands that do something in the window; the rest are for projects and stay out of its way.
    static let textComparisonCommands: Set<String> = [
        "file.compareText", "file.compareFiles", "file.compareFolders", "view.whitespace", "view.wrap", "view.minimap", "view.fold", "view.foldBlock", "view.unfoldBlock",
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

    /// File ▸ Compare Files… (#174): two files, picked together or one after the other, beside each other. They need not
    /// be in a repository.
    func presentFileComparison() {
        pickFiles(L("Choose the two files to compare, or the one on the left first.", "选择要比较的两个文件，或先选左侧的一个。"), several: true,
                  in: currentProject.flatMap { $0.url.isSSH ? nil : $0.url }) { [weak self] in self?.comparedFilesPicked($0) }
    }

    func comparedFilesPicked(_ files: [URL]) {
        switch files.count {
        case 0: break
        case 1:
            let left = files[0], name = left.lastPathComponent
            pickFiles(L("Choose the file to compare “\(name)” with.", "选择要和“\(name)”比较的文件。"), several: false,
                      in: left.deletingLastPathComponent()) { [weak self] in
                if let right = $0.first { self?.compareFiles(left, right) }
            }
        case 2: compareFiles(files[0], files[1])
        default: showToast(L("Choose two files, no more", "一次只能比较两个文件"))
        }
    }

    private func pickFiles(_ message: String, several: Bool, in folder: URL?, then take: @escaping ([URL]) -> Void) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = several
        panel.prompt = L("Choose", "选择")
        panel.message = message
        if let folder { panel.directoryURL = folder }
        guard let window else {
            if panel.runModal() == .OK { take(panel.urls) }
            return
        }
        panel.beginSheetModal(for: window) { response in
            guard response == .OK else { return }
            let urls = panel.urls
            // The next panel comes once this one is gone.
            DispatchQueue.main.async { take(urls) }
        }
    }

    /// Two files beside each other in a window that compares texts: this one, when it is one and still empty.
    func compareFiles(_ left: URL, _ right: URL) {
        if viewer.hasBlankTexts {
            readTexts([(left, .left), (right, .right)])
        } else {
            (NSApp.delegate as? AppDelegate)?.openTextComparison(of: [left, right])
        }
    }

    /// Two rows picked in the file tree beside each other, the upper one on the left: two files or two folders. Not one
    /// of each, nor what was deleted, nor on another computer: the window reads them from this one's disk.
    func compareItem(for rows: [TreeRow], in project: Project) -> NSMenuItem? {
        guard rows.count == 2, rows[0].isDirectory == rows[1].isDirectory, !project.url.isSSH,
              rows.allSatisfy({ $0.change?.kind != .deleted }) else { return nil }
        let urls = rows.map { project.url.appendingPathComponent($0.path, isDirectory: $0.isDirectory) }
        if rows[0].isDirectory {
            return ClosureMenuItem(L("Compare These Two Folders", "比较这两个文件夹")) {
                (NSApp.delegate as? AppDelegate)?.openFolderComparison(of: urls)
            }
        }
        return ClosureMenuItem(L("Compare These Two Files", "比较这两个文件")) { [weak self] in self?.compareFiles(urls[0], urls[1]) }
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
            readTexts([(files[0], .left), (files[1], .right)])
        } else if let file = files.first {
            readTexts([(file, side ?? viewer.container?.canvas.editSide ?? .left)])
        }
    }

    /// Reads files into the sides named; two of them are then shown from their first difference on.
    func readTexts(_ files: [(url: URL, side: Side)]) {
        guard !files.isEmpty else { return }
        Task { @MainActor [weak self] in
            let urls = files.map(\.url)
            let read = await Task.detached(priority: .userInitiated) { urls.map { TextComparison.read($0) } }.value
            guard let self else { return }
            var count = 0
            // The left one last: the caret is there then.
            for (file, side) in zip(read, files.map(\.side)).reversed() {
                switch file {
                case .success(let file):
                    self.viewer.putText(file, on: side)
                    count += 1
                case .failure(let refusal):
                    self.showToast(refusal.reason)
                }
            }
            if count > 0 { self.viewer.focusCanvas() }
            if count == 2 { self.viewer.showFirstDifferenceOfTexts() }
        }
    }

    /// Back in this window: a file that was written meanwhile is read again, unless its text was changed here.
    func readWrittenTexts() {
        guard comparesTexts else { return }
        let files = viewer.textFilesToLookAt
        guard !files.isEmpty else { return }
        Task { @MainActor [weak self] in
            let read = await Task.detached(priority: .userInitiated) {
                files.compactMap { file -> (side: Side, text: TextComparison.FileText)? in
                    guard let now = TextComparison.FileState(file.url), now != file.state,
                          case .success(let text) = TextComparison.read(file.url) else { return nil }
                    return (file.side, text)
                }
            }.value
            for (side, text) in read { self?.viewer.putTextAgain(text, on: side) }
        }
    }

    /// The menu's Open File: into the side typed into.
    func chooseComparedFile() {
        let side = viewer.container?.canvas.editSide ?? .left
        let folder = viewer.textFilesToLookAt.first?.url.deletingLastPathComponent()
        pickFiles(side == .left ? L("Choose the file on the left.", "选择左侧的文件。") : L("Choose the file on the right.", "选择右侧的文件。"),
                  several: false, in: folder) { [weak self] files in self?.readTexts(files.prefix(1).map { ($0, side) }) }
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
        add(L("Open File on This Side…", "在这一侧打开文件…")) { [weak self] in self?.chooseComparedFile() }
        add(L("Swap Sides", "交换两侧"), enabled: viewer.hasTexts) { [weak self] in self?.swapTexts() }
        add(L("Clear Both Sides", "清空两侧"), enabled: viewer.hasTexts) { [weak self] in self?.clearTexts() }
        return menu
    }
}
