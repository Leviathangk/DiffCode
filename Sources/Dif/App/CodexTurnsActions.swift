import AppKit

/// What the window with a file's Codex turns (#206) shows: the turns that changed it, and where the list stands.
@MainActor
@Observable
final class CodexTurnsModel {
    /// The project's folder, and the file in it.
    let root: URL
    let path: String
    /// The latest first.
    fileprivate(set) var turns: [CodexRecords.Turn] = []
    fileprivate(set) var isLooking = false
    /// Nobody asked for the look under way, so it does not show.
    fileprivate var isQuiet = false
    var showsLook: Bool { isLooking && !isQuiet }
    /// How many of Codex's sessions were looked through, while it is looking.
    fileprivate(set) var progress: (done: Int, total: Int)?
    var selectedID: String?
    var listWidth = 320.0
    /// A turn was picked by hand: one found later that is newer leaves it on screen.
    @ObservationIgnored fileprivate var isPicked = false
    @ObservationIgnored fileprivate var task: Task<Void, Never>?

    init(root: URL, path: String) {
        self.root = root
        self.path = path
    }

    var title: String { L("Codex Edit History", "Codex 修改记录") + " · " + (path as NSString).lastPathComponent }

    var selected: CodexRecords.Turn? { turns.first { $0.id == selectedID } }

    /// The turn `delta` further down the list; nil at either end.
    func step(_ delta: Int) -> CodexRecords.Turn? {
        guard let at = turns.firstIndex(where: { $0.id == selectedID }) else { return turns.first }
        return turns.indices.contains(at + delta) ? turns[at + delta] : nil
    }

    fileprivate func take(_ found: CodexSessions.Progress, isLast: Bool) {
        progress = isLast ? nil : (found.done, found.total)
        // Looked for again: what shows stays until all is known.
        if turns.isEmpty || isLast || !isRepeated { turns = found.turns }
        // The latest one, until the sessions about this repository are through: after that a newer one is rare.
        if selected == nil || !isPicked { selectedID = turns.first?.id }
        if found.isNearlyAll { isPicked = true }
    }

    @ObservationIgnored fileprivate var isRepeated = false
}

extension Project {
    /// Looks in the background in which of these repositories Codex was ever used: only there files' menus have what it did.
    /// Where it was, that stays so.
    static func checkForCodex(_ projects: [Project]) {
        let unknown = projects.filter { !$0.usesCodex && !$0.isAskingForCodex && !$0.isRemote && !$0.needsAccess }
        guard !unknown.isEmpty, !AppEnvironment.isAppStore else { return }
        unknown.forEach { $0.isAskingForCodex = true }
        let roots = unknown.map(\.url)
        Task { @MainActor in
            let used = await Task.detached(priority: .utility) { () -> [Bool] in
                guard CodexRecords.exist() else { return [] }
                var places: [CodexRecords.Place] = []
                for root in roots { await places.append(CodexRecords.Place(root: root, path: "", remotes: Array(Git.remoteURLs(in: root).values))) }
                return await CodexSessions.shared.know(places)
            }.value
            for (project, used) in zip(unknown, used) { project.usesCodex = used }
            unknown.forEach { $0.isAskingForCodex = false }
        }
    }
}

extension AppStore {
    /// The file's menu item, in a project where Codex was used.
    func addCodexItem(to menu: NSMenu, path: String, in project: Project) {
        // Used for the first time since DiffCode came to the front, in its own terminal say: the next menu has it.
        guard project.usesCodex else { return Project.checkForCodex([project]) }
        menu.addItem(ClosureMenuItem(L("Codex Edit History", "Codex 修改记录")) {
            (NSApp.delegate as? AppDelegate)?.openCodexTurns(root: project.url, path: path)
        })
    }

    /// The window came to the front, and Codex may have been at work meanwhile.
    func lookAgainForCodexTurns() {
        if codexTurns?.isLooking == false { lookForCodexTurns(quietly: true) }
    }

    /// Looks through Codex's sessions, for the first time or once more.
    func lookForCodexTurns(quietly: Bool = false) {
        guard let model = codexTurns else { return }
        model.task?.cancel()
        model.isQuiet = quietly
        model.isLooking = true
        model.isRepeated = !model.turns.isEmpty
        model.progress = nil
        let (root, path) = (model.root, model.path)
        model.task = Task { @MainActor [weak self, weak model] in
            // In the order they were sent: one that comes late is not to undo a later one.
            let (reports, report) = AsyncStream.makeStream(of: CodexSessions.Progress.self, bufferingPolicy: .bufferingNewest(1))
            let work = Task.detached(priority: .userInitiated) {
                let place = await CodexRecords.Place(root: root, path: path, remotes: Array(Git.remoteURLs(in: root).values))
                await CodexSessions.shared.look(for: place) { report.yield($0) }
                report.finish()
            }
            await withTaskCancellationHandler {
                var last: CodexSessions.Progress?
                for await found in reports {
                    guard let self, let model, !Task.isCancelled else { return }
                    model.take(found, isLast: false)
                    self.codexTurnChanged()
                    last = found
                }
                guard let self, let model, !Task.isCancelled else { return }
                model.isLooking = false
                if let last { model.take(last, isLast: true) }
                self.codexTurnChanged()
            } onCancel: { work.cancel() }
        }
    }

    func stopLookingForCodexTurns() { codexTurns?.task?.cancel() }

    func pickCodexTurn(_ id: String?) {
        guard let codexTurns else { return }
        codexTurns.isPicked = true
        codexTurns.selectedID = id
        codexTurnChanged()
    }

    /// Shows what the turn picked in the list did.
    func codexTurnChanged() {
        guard let model = codexTurns else { return }
        guard let turn = model.selected else { return viewer.clear() }
        let request = DiffRequest(root: model.root, path: model.path, kind: turn.isGone ? .deleted : turn.isNew ? .added : .modified,
                                  source: .turn(turn), ignoreWhitespace: settings.ignoreWhitespace)
        if viewer.request != request { viewer.open(request) }
    }

    func stepCodexTurn(_ delta: Int) -> Bool {
        guard let turn = codexTurns?.step(delta) else { return false }
        pickCodexTurn(turn.id)
        return true
    }

    // MARK: Menus

    func codexTurnMenu(_ turn: CodexRecords.Turn) -> NSMenu? {
        guard !turn.prompt.isEmpty else { return nil }
        let menu = NSMenu()
        menu.addItem(ClosureMenuItem(L("Copy Prompt", "复制提问")) { [weak self] in self?.copyText(turn.prompt) })
        return menu
    }

    func codexViewerMenu() -> NSMenu? {
        guard let model = codexTurns, viewer.request != nil else { return nil }
        let menu = NSMenu()
        let canvas = viewer.container?.canvas
        if canvas?.selectedText() != nil {
            menu.addItem(ClosureMenuItem(L("Copy", "复制")) { [weak canvas] in canvas?.copy(nil) })
        }
        if let hunk = canvas?.contextHunk, viewer.changeText(hunk) != nil {
            menu.addItem(ClosureMenuItem(L("Copy This Change", "复制这一处变更")) { [weak self] in self?.copyChange(hunk) })
        }
        if menu.numberOfItems > 0 { menu.addItem(.separator()) }
        let file = model.root.appendingPathComponent(model.path)
        if FileManager.default.fileExists(atPath: file.path) {
            menu.addItem(ClosureMenuItem(L("Reveal in Finder", "在 Finder 中显示")) { NSWorkspace.shared.activateFileViewerSelecting([file]) })
        }
        addCopyPathItems(to: menu, paths: [model.path], in: model.root)
        return menu
    }
}
