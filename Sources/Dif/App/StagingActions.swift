import AppKit

/// The staging-area mode (#35) in the window: a tick in the list stages a file or takes it out of the index, a tick in
/// the diff does the same for one change, and selected lines go in or out on their own. Each of it is on the ⌘Z list,
/// since a staged version that is in no file would otherwise be lost by unstaging it.
extension AppStore {
    /// What to say when nothing would go into a commit.
    func nothingToCommitHint(staging: Bool) -> String {
        staging ? L("Stage the files to commit first", "先暂存要提交的文件") : L("Tick the files to commit", "先勾选要提交的文件")
    }

    /// A tick in the list, Space, or a folder's tick: stages the files (their unstaged half), or takes them out of the
    /// index (their staged half).
    func setStaged(_ staged: Bool, _ changes: [FileChange], in project: Project) {
        setStaged(staged, [(project, changes)])
    }

    /// The same in several repositories at once (a group's list, #32): one ⌘Z takes all of it back.
    func setStaged(_ staged: Bool, _ parts: [(project: Project, files: [FileChange])]) {
        let wanted: FileChange.Stage = staged ? .unstaged : .staged
        var work: [(Project, [FileChange])] = []
        for (project, changes) in parts {
            var seen = Set<String>()
            let targets = changes.filter { $0.stage == wanted && $0.kind != .conflicted && seen.insert($0.path).inserted }
            if !targets.isEmpty { work.append((project, targets)) }
        }
        let all = work.flatMap(\.1)
        guard !all.isEmpty else {
            if parts.contains(where: { $0.files.contains { $0.kind == .conflicted } }) {
                showToast(L("Resolve the conflict, then Mark as Resolved", "先解决冲突，再“标记为已解决”"))
            }
            return
        }
        guard !isApplyingEdit else { return }
        // Staging takes the file from disk: what was just typed goes with it.
        if staged, !viewer.saveEdits() { return }
        let name = all.count == 1 ? all[0].name : nil
        let summary = staged
            ? (name.map { L("Staged \($0)", "已暂存 \($0)") } ?? L("Staged \(all.count) files", "已暂存 \(all.count) 个文件"))
            : (name.map { L("Unstaged \($0)", "已取消暂存 \($0)") } ?? L("Unstaged \(all.count) files", "已取消暂存 \(all.count) 个文件"))
        // Unstaging a file that was changed again after it was staged drops a version that is nowhere else: say how to
        // get it back. Everything else is plain to see in the list and needs no word.
        let losesVersion = !staged && all.contains { $0.worktreeState != " " }
        runStaging(work.map { project, targets in
            (project, { root in staged ? try await WorkingTree.stage(targets, in: root) : try await WorkingTree.unstage(targets, in: root) })
        }, summary: summary, announce: losesVersion)
    }

    /// Stages or unstages some lines of the change on screen: those of an unstaged change go into the index, those of a
    /// staged one come out of it.
    func moveStagingLines(_ lines: Set<ChangeLine>, of change: FileChange, in project: Project, whole: Bool) {
        guard !isApplyingEdit, !lines.isEmpty, viewer.saveEdits() else { return }
        let staging = change.stage != .staged
        let summary = whole
            ? (staging ? L("Staged a change in \(change.name)", "已暂存 \(change.name) 里的一处变更")
                       : L("Unstaged a change in \(change.name)", "已取消暂存 \(change.name) 里的一处变更"))
            : (staging ? L("Staged lines of \(change.name)", "已暂存 \(change.name) 的部分行")
                       : L("Unstaged lines of \(change.name)", "已取消暂存 \(change.name) 的部分行"))
        runStaging([(project, { root in try await WorkingTree.moveLines(lines, of: change, in: root) })],
                   summary: summary, announce: false)
    }

    /// Runs changes of the index, one repository after another, then puts them on the ⌘Z list as one step and reads the
    /// lists again.
    private func runStaging(_ work: [(Project, (URL) async throws -> WorkingTree.IndexSnapshot)], summary: String, announce: Bool) {
        isApplyingEdit = true
        Task { @MainActor [weak self] in
            guard let self else { return }
            defer { self.isApplyingEdit = false }
            var parts: [UndoItem.Part] = []
            var failure: Error?
            for (project, run) in work {
                do {
                    var record = WorkingTree.Record(root: project.url)
                    record.index = try await run(project.url)
                    parts.append(UndoItem.Part(record: record, projectID: project.id))
                } catch {
                    if failure == nil { failure = error }
                }
                project.refresh()
            }
            if !parts.isEmpty { self.pushUndo(UndoItem(parts: parts, summary: summary)) }
            if let failure {
                self.showFailure(L("Could not change the staging area", "无法修改暂存区"), failure,
                                 note: parts.isEmpty ? nil : L("Part of it was done. ⌘Z takes that part back.", "有一部分已经完成，按 ⌘Z 可以撤销这一部分。"))
            } else if announce {
                self.showUndoToast()
            }
        }
    }

    /// After a commit, what ⌘Z would put back into the index belongs to the commit before: those steps are dropped.
    func dropStagingUndo(for project: Project) {
        let (drop, keep) = undoStack.reduce(into: ([UndoItem](), [UndoItem]())) { result, item in
            let touches = item.parts.contains { $0.projectID == project.id && $0.record.index != nil && $0.record.entries.isEmpty }
            if touches { result.0.append(item) } else { result.1.append(item) }
        }
        guard !drop.isEmpty else { return }
        for item in drop { item.discard() }
        undoStack = keep
    }
}
