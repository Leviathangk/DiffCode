import AppKit
import SwiftUI

/// A button offered next to a toast, e.g. "Undo".
struct ToastAction {
    var title: String
    var handler: () -> Void
}

/// One rollback or delete that can still be taken back.
struct UndoItem {
    struct Part {
        var record: WorkingTree.Record
        var projectID: UUID
    }
    /// What it changed in each project: one, or several for a group's list (#32), all taken back at once.
    var parts: [Part]
    /// What it was, for the toast: "Rolled back 3 files".
    var summary: String

    init(record: WorkingTree.Record, projectID: UUID, summary: String) {
        self.init(parts: [Part(record: record, projectID: projectID)], summary: summary)
    }

    init(parts: [Part], summary: String) {
        self.parts = parts
        self.summary = summary
    }

    func discard() { for part in parts { part.record.discard() } }
}

/// The few edits Dif makes itself: rolling changes back, moving new files to the Trash, and undoing either.
extension AppStore {
    static let undoLimit = 20

    nonisolated static func canRollback(_ change: FileChange) -> Bool { change.kind != .untracked && !change.isSubmodule }

    /// Changing files on another computer comes in a later step of #13: says so and refuses.
    func refusesRemoteEdit(_ projects: [Project]) -> Bool {
        guard projects.contains(where: \.isRemote) else { return false }
        showToast(L("Not available for repositories over SSH yet", "通过 SSH 添加的仓库暂时还不支持这个操作"))
        return true
    }
    nonisolated static func canDelete(_ change: FileChange) -> Bool { change.kind == .untracked || change.kind == .added }

    // MARK: What a command applies to

    /// The changes the list shows, i.e. with its filter applied.
    func visibleChanges(in project: Project) -> [FileChange] {
        let needle = project.filter.trimmingCharacters(in: .whitespaces).lowercased()
        return needle.isEmpty ? project.changes : project.changes.filter { $0.path.lowercased().contains(needle) }
    }

    /// Every file selected in the Changes list; a selected folder or group stands for the files under it.
    func selectedChanges(in project: Project) -> [FileChange] {
        var ids = project.selectedChangeIDs
        if let primary = project.selectedChangeID { ids.insert(primary) }
        return ChangeTree.files(for: ids, in: visibleChanges(in: project))
    }

    /// What a row's context menu acts on: the whole selection when the row is part of it, otherwise just that row.
    func editTargets(for row: ChangeRow, in project: Project) -> [FileChange] {
        if project.selectedChangeIDs.count > 1, project.selectedChangeIDs.contains(row.id) {
            return selectedChanges(in: project)
        }
        return ChangeTree.files(for: [row.id], in: visibleChanges(in: project))
    }

    /// The local change the viewer is showing, if that is what it shows.
    func viewerChange(in project: Project) -> FileChange? {
        guard let request = viewer.request, request.root == project.url, request.isAgainstHead || request.isStaged else { return nil }
        // In the staging-area mode (#35), the half on screen.
        return project.changes.first { $0.path == request.path && ($0.stage == .staged) == request.isStaged }
    }

    private var terminalHasFocus: Bool { terminals.focusedID != nil }

    /// Whether a keyboard command acts on the group's list: it is on screen and neither the diff nor the tree has the
    /// keyboard.
    private var groupListHasFocus: Bool {
        guard groupInView != nil else { return false }
        if let canvas = viewer.container?.canvas, window?.firstResponder === canvas { return false }
        return focusedListName != KeyboardListName.tree
    }

    /// The files a keyboard command should act on, going by where the keyboard is.
    private func contextChanges(in project: Project) -> [FileChange] {
        if let canvas = viewer.container?.canvas, window?.firstResponder === canvas {
            return viewerChange(in: project).map { [$0] } ?? []
        }
        if focusedListName == KeyboardListName.tree {
            guard let id = project.treeSelectedID, id.hasPrefix("f:") else { return [] }
            let path = String(id.dropFirst(2))
            return project.changes.filter { $0.path == path }
        }
        // While comparing with another commit, the list holds that comparison, not what rollback and delete act on.
        return project.tab == .changes && project.comparison == nil ? selectedChanges(in: project) : []
    }

    // MARK: Commands

    /// ⌥⌘Z, as in the IDE: in the diff it rolls back the change under the highlight, elsewhere the selected files.
    func rollbackInContext() {
        guard let project = currentProject, !terminalHasFocus else { return }
        if let canvas = viewer.container?.canvas, window?.firstResponder === canvas,
           viewer.canRevertHunks, let hunk = viewer.focusedHunk {
            rollbackHunk(hunk)
            return
        }
        if groupListHasFocus {
            rollbackInGroup(groupSelectedFiles())
            return
        }
        let targets = contextChanges(in: project).filter(Self.canRollback)
        if targets.isEmpty {
            showToast(L("Select changed files to roll back", "先选中要回滚的变更文件"))
        } else {
            rollback(targets, in: project)
        }
    }

    /// ⌫ in the Changes list or the tree.
    func deleteInContext() {
        guard let project = currentProject, !terminalHasFocus else { return }
        if groupListHasFocus {
            deleteInGroup(groupSelectedFiles())
            return
        }
        let selected = contextChanges(in: project)
        let targets = selected.filter(Self.canDelete)
        if targets.isEmpty {
            showToast(selected.isEmpty
                ? L("Select new files to delete", "先选中要删除的新文件")
                : L("Only new files can be deleted here · ⌥⌘Z rolls changes back", "这里只能删除新增的文件 · 修改请用 ⌥⌘Z 回滚"))
        } else {
            delete(targets, in: project)
        }
    }

    func rollbackCurrentHunk() {
        guard viewer.canRevertHunks, let hunk = viewer.focusedHunk else {
            showToast(L("No change is highlighted in the diff", "diff 里没有选中的变更"))
            return
        }
        rollbackHunk(hunk)
    }

    // MARK: Rollback

    func rollback(_ changes: [FileChange], in project: Project, confirm: Bool = true) {
        let targets = changes.filter(Self.canRollback)
        guard !targets.isEmpty, !refusesRemoteEdit([project]) else { return }
        let run: () -> Void = { [weak self] in self?.rollbackNow([(project, targets)]) }
        guard confirm else {
            run()
            return
        }
        var message = targets.count == 1
            ? L("Its local changes will be discarded. ⌘Z brings them back.", "本地修改会被丢弃，可以用 ⌘Z 撤销。")
            : L("Their local changes will be discarded. ⌘Z brings them back.", "这些文件的本地修改会被丢弃，可以用 ⌘Z 撤销。")
        if project.isStaging {
            // #35: an unstaged change goes back to what is staged; a staged one, and all of its file, to HEAD.
            let staged = targets.contains { $0.stage == .staged }, unstaged = targets.contains { $0.stage != .staged }
            message = staged && unstaged
                ? L("Staged files go back to the last commit, the others to what is staged. ⌘Z brings it all back.",
                    "已暂存的文件回到上次提交的样子，其余的回到暂存区里的样子。可以用 ⌘Z 撤销。")
                : staged
                ? L("Staged and unstaged changes are discarded: back to the last commit. ⌘Z brings them back.",
                    "已暂存和未暂存的修改都会丢弃，回到上次提交的样子。可以用 ⌘Z 撤销。")
                : L("Unstaged changes are discarded; what is staged stays. ⌘Z brings them back.",
                    "未暂存的修改会被丢弃，暂存区里的保留。可以用 ⌘Z 撤销。")
        }
        if targets.contains(where: { $0.kind == .added }) {
            message += " " + L("Newly added files stay on disk, unversioned.", "新增的文件会保留在磁盘上，变为未跟踪。")
        }
        let (items, hidden) = DialogRequest.files(targets)
        ask(DialogRequest(style: .destructive, symbol: "arrow.uturn.backward",
                          title: targets.count == 1
                              ? L("Roll back “\(targets[0].name)”?", "回滚“\(targets[0].name)”？")
                              : L("Roll back \(targets.count) files?", "回滚 \(targets.count) 个文件？"),
                          message: message, items: items, hiddenCount: hidden,
                          confirmTitle: L("Roll Back", "回滚"), onConfirm: run))
    }

    /// Rolls back files, of one project or of several (a group's list), without asking: one ⌘Z takes all of it back.
    func rollbackNow(_ parts: [(project: Project, files: [FileChange])]) {
        // Typing not yet written goes to the file first, so the backup ⌘Z restores from has it.
        guard !isApplyingEdit, !refusesRemoteEdit(parts.map(\.project)), viewer.saveEdits() else { return }
        let total = parts.reduce(0) { $0 + $1.files.count }
        var work: [(Project, Work)] = []
        for (project, files) in parts {
            let targets = files.filter(Self.canRollback)
            guard !targets.isEmpty else { continue }
            moveSelection(awayFrom: targets.filter { $0.kind != .added }, in: project)
            let root = project.url
            let staging = project.isStaging
            work.append((project, {
                let (record, failure) = staging ? try await WorkingTree.rollbackStaging(targets, in: root)
                                                : try await WorkingTree.rollback(targets, in: root)
                let summary = targets.count == 1
                    ? L("Rolled back \(targets[0].name)", "已回滚 \(targets[0].name)")
                    : L("Rolled back \(targets.count) files", "已回滚 \(targets.count) 个文件")
                return Outcome(record: record, summary: summary, failure: failure)
            }))
        }
        perform(work, failure: L("Rollback failed", "回滚失败"),
                summary: L("Rolled back \(total) files in \(parts.count) repositories", "已回滚 \(parts.count) 个仓库里的 \(total) 个文件"))
    }

    /// Puts one change of the diff on screen back the way the left side has it. No question asked: ⌘Z undoes it.
    func rollbackHunk(_ index: Int) {
        guard let project = currentProject, let request = viewer.request, request.root == project.url,
              viewer.canRevertHunks, let document = viewer.document, document.hunks.indices.contains(index),
              !isApplyingEdit else { return }
        let name = (request.path as NSString).lastPathComponent
        if viewer.canEdit {
            // In the text being edited: an edit like any other, written at once, and ⌘Z in the diff takes it back.
            guard viewer.revertHunkInEditor(index) else { return }
            if viewer.textMatchesBase, request.oldPath == nil, case .worktree(let base) = request.source, base == "HEAD" {
                // With the last change gone the file is HEAD's again; drop anything still staged for it, so it leaves the list.
                Task { @MainActor [weak project] in
                    try? await WorkingTree.git(["checkout", "HEAD"], paths: [request.path], in: request.root)
                    project?.refresh()
                }
            } else {
                project.refresh()
            }
            viewer.focusCanvas()
            showToast(L("Rolled back a change in \(name)", "已回滚 \(name) 里的一处变更"),
                      action: ToastAction(title: L("Undo", "撤销")) { [weak self] in self?.viewer.undoInEditor() })
            return
        }
        let hunk = document.hunks[index]
        isApplyingEdit = true
        Task { @MainActor [weak self] in
            guard let self else { return }
            defer { self.isApplyingEdit = false }
            do {
                let result = try await WorkingTree.revertHunk(request: request, hunk: hunk,
                                                              expectedLeft: document.left.lines, expectedRight: document.right.lines)
                switch result {
                case .reverted(let record):
                    self.pushUndo(UndoItem(record: record, projectID: project.id,
                                           summary: L("Rolled back a change in \((request.path as NSString).lastPathComponent)",
                                                      "已回滚 \((request.path as NSString).lastPathComponent) 里的一处变更")))
                    self.viewer.reload()
                    project.refresh()
                    self.showUndoToast()
                case .stale:
                    self.viewer.reload()
                    self.showToast(L("The file changed on disk · reloaded, nothing rolled back", "文件已在磁盘上变化 · 已重新加载，未做回滚"))
                }
            } catch {
                self.showFailure(L("Rollback failed", "回滚失败"), error)
            }
        }
    }

    // MARK: Delete

    func delete(_ changes: [FileChange], in project: Project, confirm: Bool = true) {
        let targets = changes.filter(Self.canDelete)
        guard !targets.isEmpty, !refusesRemoteEdit([project]) else { return }
        let run: () -> Void = { [weak self] in self?.deleteNow([(project, targets)]) }
        guard confirm else {
            run()
            return
        }
        let (items, hidden) = DialogRequest.files(targets)
        ask(DialogRequest(style: .destructive, symbol: "trash",
                          title: targets.count == 1
                              ? L("Move “\(targets[0].name)” to the Trash?", "把“\(targets[0].name)”移到废纸篓？")
                              : L("Move \(targets.count) files to the Trash?", "把 \(targets.count) 个文件移到废纸篓？"),
                          message: L("New files only. They can be taken out of the Trash, or brought back with ⌘Z.",
                                     "只会移动新增的文件。可以从废纸篓里找回，也可以用 ⌘Z 撤销。"),
                          items: items, hiddenCount: hidden,
                          confirmTitle: L("Move to Trash", "移到废纸篓"), onConfirm: run))
    }

    /// Moves new files, of one project or of several (a group's list), to the Trash without asking: one ⌘Z brings all
    /// of them back.
    func deleteNow(_ parts: [(project: Project, files: [FileChange])]) {
        guard !isApplyingEdit, !refusesRemoteEdit(parts.map(\.project)), viewer.saveEdits() else { return }
        let total = parts.reduce(0) { $0 + $1.files.count }
        var work: [(Project, Work)] = []
        for (project, files) in parts {
            let targets = files.filter(Self.canDelete)
            guard !targets.isEmpty else { continue }
            moveSelection(awayFrom: targets, in: project)
            let root = project.url
            work.append((project, {
                let (record, failed) = try await WorkingTree.trash(targets, in: root)
                if record.entries.isEmpty, let first = failed.first {
                    throw WorkingTree.Failure(message: L("“\(first)” could not be moved to the Trash.", "“\(first)”无法移到废纸篓。"))
                }
                let moved = record.entries.count
                var summary = moved == 1
                    ? L("Moved \((record.entries[0].path as NSString).lastPathComponent) to the Trash",
                        "已把 \((record.entries[0].path as NSString).lastPathComponent) 移到废纸篓")
                    : L("Moved \(moved) files to the Trash", "已把 \(moved) 个文件移到废纸篓")
                if !failed.isEmpty { summary += L(" · \(failed.count) could not be moved", " · \(failed.count) 个未能移动") }
                return Outcome(record: record, summary: summary, failure: nil)
            }))
        }
        perform(work, failure: L("Could not delete", "删除失败"),
                summary: L("Moved \(total) files in \(parts.count) repositories to the Trash",
                           "已把 \(parts.count) 个仓库里的 \(total) 个文件移到废纸篓"))
    }

    // MARK: Undo

    var canUndoEdit: Bool { !undoStack.isEmpty && !isApplyingEdit }

    /// What ⌘Z would take back, for the menu.
    var undoEditTitle: String? { undoStack.last?.summary }

    func undoEdit() {
        guard !isApplyingEdit, !undoStack.isEmpty else {
            showToast(L("Nothing to undo", "没有可撤销的操作"))
            return
        }
        // The undo puts files back only if nothing changed them since; typing on screen counts once written.
        guard viewer.saveEdits(), let item = undoStack.popLast() else { return }
        isApplyingEdit = true
        Task { @MainActor [weak self] in
            guard let self else { return }
            var restoredCount = 0, skipped = 0
            for part in item.parts {
                let result = await WorkingTree.undo(part.record)
                // An earlier operation on the same file expects to find what it left behind; it is back, with a new
                // timestamp.
                let root = part.record.root
                for (path, stamp) in result.restored {
                    guard let index = self.undoStack.lastIndex(where: { other in
                        other.parts.contains { $0.record.root == root && $0.record.entries.contains { $0.path == path } }
                    }) else { continue }
                    for p in self.undoStack[index].parts.indices where self.undoStack[index].parts[p].record.root == root {
                        for entry in self.undoStack[index].parts[p].record.entries.indices
                        where self.undoStack[index].parts[p].record.entries[entry].path == path {
                            self.undoStack[index].parts[p].record.entries[entry].after = stamp
                        }
                    }
                }
                restoredCount += result.restored.count
                skipped += result.skipped
                if let project = self.project(part.projectID) {
                    project.invalidateFiles()
                    project.refresh()
                }
            }
            item.discard()
            self.isApplyingEdit = false
            self.viewer.reload()
            if skipped == 0 {
                self.showToast(L("Undone · \(item.summary)", "已撤销 · \(item.summary)"))
            } else if restoredCount == 0 {
                self.showToast(L("Not undone: the files have changed since", "未撤销：这些文件之后又被改过"))
            } else {
                self.showToast(L("Undone, except \(skipped) files that have changed since",
                                 "已撤销，但有 \(skipped) 个文件之后又被改过，保持原样"))
            }
        }
    }

    // MARK: Ignoring files git does not track

    enum IgnoreFile {
        /// The repository's `.gitignore`, shared with everyone who clones it.
        case gitignore
        /// `.git/info/exclude`: this clone only, never committed.
        case exclude

        var name: String { self == .gitignore ? ".gitignore" : ".git/info/exclude" }
    }

    /// Adds files and folders git does not track to the repository's `.gitignore` or to `.git/info/exclude`, each as a
    /// line that leaves out exactly it; ⌘Z or the toast's Undo gives the file back as it was.
    func addToIgnore(_ items: [(path: String, isDirectory: Bool)], file: IgnoreFile, in project: Project) {
        let patterns = items.map { GitIgnore.pattern(for: $0.path, isDirectory: $0.isDirectory) }
        guard !patterns.isEmpty, !isApplyingEdit, !refusesRemoteEdit([project]), viewer.saveEdits() else { return }
        isApplyingEdit = true
        let root = project.url
        let summary = patterns.count == 1 ? L("Added \(patterns[0]) to \(file.name)", "已把 \(patterns[0]) 添加到 \(file.name)")
                                          : L("Added \(patterns.count) paths to \(file.name)", "已把 \(patterns.count) 个路径添加到 \(file.name)")
        Task { @MainActor [weak self] in
            guard let self else { return }
            defer { self.isApplyingEdit = false }
            do {
                let url = file == .gitignore ? root.appendingPathComponent(".gitignore") : try await WorkingTree.excludeFile(in: root)
                let record = try await Task.detached(priority: .userInitiated) { try WorkingTree.addIgnorePatterns(patterns, to: url) }.value
                guard let record else {
                    self.showToast(L("Already in \(file.name)", "已经在 \(file.name) 里了"))
                    return
                }
                self.pushUndo(UndoItem(record: record, projectID: project.id, summary: summary))
                project.invalidateFiles()
                project.refresh()
                self.viewer.reload()
                self.showUndoToast()
            } catch {
                self.showFailure(L("Could not add to \(file.name)", "无法添加到 \(file.name)"), error)
            }
        }
    }

    /// The menu items that add `items` to `.gitignore` or to `.git/info/exclude`; nothing when there are none.
    func addIgnoreItems(_ items: [(path: String, isDirectory: Bool)], in project: Project, to menu: NSMenu) {
        guard !items.isEmpty, !project.isRemote else { return }
        let what = items.count == 1 ? "" : L(" (\(items.count))", "（\(items.count) 项）")
        menu.addItem(ClosureMenuItem(L("Add to .gitignore", "添加到 .gitignore") + what) { [weak self] in
            self?.addToIgnore(items, file: .gitignore, in: project)
        })
        menu.addItem(ClosureMenuItem(L("Add to .git/info/exclude (This Clone Only)", "添加到 .git/info/exclude（仅本机）") + what) { [weak self] in
            self?.addToIgnore(items, file: .exclude, in: project)
        })
    }

    /// What a right-click in the Changes list would ignore: untracked files, and folders under Unversioned Files — the
    /// selection if the row is in it, else the row. A file inside a folder that is ignored too is left to the folder.
    func ignoreTargets(for row: ChangeRow, in project: Project) -> [(path: String, isDirectory: Bool)] {
        let ids = project.selectedChangeIDs.count > 1 && project.selectedChangeIDs.contains(row.id) ? project.selectedChangeIDs : [row.id]
        var folders: [String] = []
        var files: [String] = []
        let untracked = Set(project.changes.filter { $0.kind == .untracked }.map { ChangeRow.fileID($0) })
        for id in ids {
            if untracked.contains(id) {
                files.append(ChangeRow.path(ofFileID: id))
            } else if id.hasPrefix("d:unversioned:") {
                folders.append(String(id.dropFirst("d:unversioned:".count)))
            }
        }
        folders = folders.filter { folder in !folders.contains { $0 != folder && folder.hasPrefix($0 + "/") } }
        files = files.filter { file in !folders.contains { file.hasPrefix($0 + "/") } }
        return folders.sorted().map { ($0, true) } + files.sorted().map { ($0, false) }
    }

    func pushUndo(_ item: UndoItem) {
        undoStack.append(item)
        while undoStack.count > Self.undoLimit { undoStack.removeFirst().discard() }
    }

    func showUndoToast() {
        guard let item = undoStack.last else { return }
        showToast(item.summary, action: ToastAction(title: L("Undo", "撤销")) { [weak self] in self?.undoEdit() })
    }

    // MARK: Plumbing

    /// What an operation did. `failure` is set when it stopped part of the way: the record covers the part that was done.
    private struct Outcome {
        var record: WorkingTree.Record
        var summary: String
        var failure: Error?
    }

    /// An operation in one project, run away from the window.
    private typealias Work = () async throws -> Outcome

    /// Runs one operation at a time, in one project or one after another in several, then refreshes them and offers to
    /// undo all of it at once. `summary`: what the toast says when it did something in more than one.
    private func perform(_ work: [(Project, Work)], failure: String, summary: String) {
        guard !isApplyingEdit, !work.isEmpty else { return }
        isApplyingEdit = true
        Task { @MainActor [weak self] in
            guard let self else { return }
            defer { self.isApplyingEdit = false }
            var parts: [UndoItem.Part] = []
            var summaries: [String] = []
            var error: Error?
            for (project, run) in work {
                do {
                    let outcome = try await run()
                    parts.append(UndoItem.Part(record: outcome.record, projectID: project.id))
                    summaries.append(outcome.summary)
                    project.invalidateFiles()
                    if error == nil { error = outcome.failure }
                } catch let e {
                    if error == nil { error = e }
                }
                project.refresh()
            }
            if !parts.isEmpty {
                self.pushUndo(UndoItem(parts: parts, summary: parts.count == 1 ? summaries[0] : summary))
            }
            if let error {
                self.showFailure(failure, error, note: parts.isEmpty ? nil
                    : L("Part of it was done. ⌘Z takes that part back.", "有一部分已经完成，按 ⌘Z 可以撤销这一部分。"))
            } else {
                self.showUndoToast()
            }
        }
    }

    /// Before files leave the list, move its highlight to the nearest file that stays.
    private func moveSelection(awayFrom leaving: [FileChange], in project: Project) {
        let gone = Set(leaving.map { ChangeRow.fileID($0) })
        guard !gone.isEmpty else { return }
        let ordered = ChangeTree.orderedFiles(changes: project.changes, flat: settings.flatList,
                                              filter: project.filter, splitUnversioned: true).map { ChangeRow.fileID($0) }
        defer { project.selectedChangeIDs = project.selectedChangeID.map { [$0] } ?? [] }
        guard let current = project.selectedChangeID, gone.contains(current) || !current.hasPrefix("f:"),
              let last = ordered.lastIndex(where: gone.contains) else { return }
        let next = ordered[(last + 1)...].first { !gone.contains($0) } ?? ordered[..<last].last { !gone.contains($0) }
        guard let next, project.browsedPath == nil else { return }
        project.selectedChangeID = next
        if project.id == selectedProjectID, project.tab == .changes { changeSelectionChanged(project) }
    }
}
