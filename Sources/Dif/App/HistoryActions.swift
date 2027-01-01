import AppKit
import SwiftUI

/// A file's history and its lines' history (in the Log), Annotate, and comparing the working tree with another
/// commit or branch (in the Changes tab).
extension AppStore {
    // MARK: History

    /// Lists in the Log the commits that changed a file, or some of its lines, and shows the file's diff in the first.
    /// - Parameter hash: a commit to pick instead of the newest (one clicked in the Annotate column).
    func showHistory(_ filter: HistoryFilter, in project: Project, select hash: String? = nil) {
        if selectedProjectID != project.id {
            selectedProjectID = project.id
        }
        project.history = filter
        project.historyPaths = [:]
        project.logRange = nil
        project.logQuery = ""
        project.browsedPath = nil
        project.tab = .log
        project.commits = []
        project.pickCommit(hash)
        project.selectedCommitFileID = nil
        if !listVisible { withAnimation(.snappy(duration: 0.2)) { listVisible = true } }
        // A commit asked for by name may be far down a long history: load enough of it in one go.
        project.loadLog(reset: true, atLeast: hash == nil ? 0 : 2000) { [weak self, weak project] in
            guard let self, let project, project.history == filter else { return }
            guard let hash, !project.commits.contains(where: { $0.hash == hash }) else {
                self.commitSelectionChanged(project)
                return
            }
            // Not in the file's history as listed (a commit on another branch, say): shown at the top anyway.
            Task { @MainActor [weak self, weak project] in
                guard let self, let project, project.history == filter else { return }
                if let commit = await Git.commit(hash, in: project.url) {
                    project.commits.insert(commit, at: 0)
                    project.pickCommit(hash)
                }
                self.commitSelectionChanged(project)
            }
        }
        focusList()
    }

    /// Back from a file's history to the branch the Log listed before.
    func endHistory() {
        guard let project = currentProject, project.history != nil else { return }
        project.history = nil
        project.historyPaths = [:]
        project.commits = []
        project.loadLog(reset: true) { [weak self, weak project] in
            guard let self, let project else { return }
            self.commitSelectionChanged(project)
        }
    }

    /// What the viewer compares, when it shows a file of the project. In three panes (#178) the result is beside HEAD's
    /// version, whichever one two panes would show.
    private func viewerRequest(in project: Project) -> DiffRequest? {
        guard var request = viewer.request, request.root == project.url else { return nil }
        if viewer.threeWay != nil { request.source = .worktree(base: "HEAD") }
        return request
    }

    /// The history of the file on screen.
    func showHistoryForCurrentFile() {
        guard let project = currentProject, let request = viewerRequest(in: project) else { return }
        guard let filter = historyFilter(for: request, lines: nil, in: project) else {
            showToast(L("Not committed yet · no history", "这个文件还没有提交过 · 没有历史"))
            return
        }
        showHistory(filter, in: project)
    }

    /// The lines selected in the file on screen, or the one with the caret. None in the incoming version of three panes
    /// (#178): those are in no commit of this branch to start from.
    private var selectedLinesInViewer: (side: Side, range: ClosedRange<Int>)? {
        guard let container = viewer.container, container.activeCanvas === container.canvas else { return nil }
        return container.canvas.selectedLines()
    }

    /// The history of the selected lines of the file on screen, or of the line with the caret.
    func showHistoryForSelection() {
        guard let project = currentProject, let request = viewerRequest(in: project), viewer.container != nil else { return }
        guard let selected = selectedLinesInViewer else {
            showHistoryForCurrentFile()
            return
        }
        let notCommitted = L("These lines are not committed yet · no history", "这些行还没有提交过 · 没有历史")
        guard !countsInHead(request, side: selected.side) else {
            // The screen does not show these lines next to HEAD's, so git matches them up from the file on disk.
            guard !isNewSinceHead(request.path, in: project), viewer.saveEdits() else {
                if isNewSinceHead(request.path, in: project) { showToast(notCommitted) }
                return
            }
            let headPath = project.changes.first { $0.path == request.path }?.oldPath ?? request.path
            Task { @MainActor [weak self] in
                guard let self else { return }
                guard let lines = await Git.headLines(of: request.path, headPath: headPath, lines: selected.range, in: project.url) else {
                    self.showToast(notCommitted)
                    return
                }
                self.showHistory(HistoryFilter(path: headPath, lines: (lines.lowerBound + 1)...(lines.upperBound + 1)), in: project)
            }
            return
        }
        guard let filter = historyFilter(for: request, lines: selected, in: project) else {
            showToast(notCommitted)
            return
        }
        showHistory(filter, in: project)
    }

    /// Lines of the working tree that the screen does not show next to HEAD's: in a plain file, or in the working
    /// tree compared with another commit. Their history is counted from HEAD all the same, so that it lists the
    /// commits after that one too.
    func countsInHead(_ request: DiffRequest, side: Side) -> Bool {
        switch request.source {
        case .file: return true
        // The working tree beside the index (#35) is still the working tree.
        case .worktree(let base): return side == .right && (!request.isAgainstHead || base == Git.indexRev)
        case .commit, .staged, .revision, .folders, .turn: return false
        }
    }

    /// A file HEAD does not have.
    func isNewSinceHead(_ path: String, in project: Project) -> Bool {
        guard let local = project.changes.first(where: { $0.path == path }) else { return false }
        return local.kind == .untracked || local.kind == .added
    }

    /// Whether the selected lines may have a history, without asking git.
    func selectionMayHaveHistory(_ request: DiffRequest, _ lines: (side: Side, range: ClosedRange<Int>), in project: Project) -> Bool {
        countsInHead(request, side: lines.side) ? !isNewSinceHead(request.path, in: project)
                                                 : historyFilter(for: request, lines: lines, in: project) != nil
    }

    /// The history of a folder in the project: the commits that changed anything under it.
    func showFolderHistory(path: String, in project: Project) {
        showHistory(HistoryFilter(path: path, isFolder: true), in: project)
    }

    /// The history of a file in the project, by its path in the working tree.
    func showHistory(path: String, in project: Project) {
        if let change = project.changes.first(where: { $0.path == path }), change.kind == .untracked || change.kind == .added {
            showToast(L("Not committed yet · no history", "这个文件还没有提交过 · 没有历史"))
            return
        }
        let local = project.changes.first { $0.path == path }
        showHistory(HistoryFilter(path: local?.oldPath ?? path), in: project)
    }

    /// What to list for the history of the file a document shows, or of some of its lines (0-based, on one side).
    /// Nil when there is nothing committed to list, and for lines that `countsInHead`, which need git to match up.
    func historyFilter(for request: DiffRequest, lines: (side: Side, range: ClosedRange<Int>)?, in project: Project) -> HistoryFilter? {
        func oneBased(_ range: ClosedRange<Int>) -> ClosedRange<Int> { (range.lowerBound + 1)...(range.upperBound + 1) }
        switch request.source {
        case .file, .worktree:
            if isNewSinceHead(request.path, in: project) || (request.kind == .untracked && !project.changes.contains { $0.path == request.path }) {
                return nil
            }
            let headPath = project.changes.first { $0.path == request.path }?.oldPath ?? request.path
            guard let lines else {
                // The whole file: its history up to HEAD, under the name HEAD knows it by.
                return HistoryFilter(path: headPath)
            }
            // The index's lines (#35), and those of a conflict's versions in it, are in no commit to start a history from.
            guard case .worktree(let base) = request.source, base != Git.emptyTree, !base.hasPrefix(":") else { return nil }
            if lines.side == .left {
                // Lines of the version compared with, where their history starts.
                return HistoryFilter(path: request.oldPath ?? request.path, lines: oneBased(lines.range), rev: base)
            }
            guard request.isAgainstHead, let doc = viewer.document, let mapped = doc.leftLines(forRight: lines.range) else { return nil }
            return HistoryFilter(path: headPath, lines: oneBased(mapped), rev: "HEAD")
        case .staged(let base):
            if request.kind == .added { return nil }
            guard let lines else { return HistoryFilter(path: request.oldPath ?? request.path) }
            guard lines.side == .left, base != Git.emptyTree else { return nil }
            return HistoryFilter(path: request.oldPath ?? request.path, lines: oneBased(lines.range), rev: base)
        case .commit(let hash, let parent):
            guard let lines else {
                if request.kind == .deleted {
                    return parent.map { HistoryFilter(path: request.oldPath ?? request.path, rev: $0) }
                }
                // From HEAD while the file is still there under that name, which shows what came after too.
                // (On another computer, #13, from the commit itself: the working tree is not looked at from here.)
                let exists = !project.isRemote && FileManager.default.fileExists(atPath: project.url.appendingPathComponent(request.path).path)
                return HistoryFilter(path: request.path, rev: exists ? "HEAD" : hash)
            }
            if lines.side == .left {
                guard let parent else { return nil }
                return HistoryFilter(path: request.oldPath ?? request.path, lines: oneBased(lines.range), rev: parent)
            }
            return HistoryFilter(path: request.path, lines: oneBased(lines.range), rev: hash)
        case .folders, .turn: return nil
        case .revision(let hash):
            // The file as a commit has it (#119): like the right side of that commit's diff.
            guard let lines else {
                let exists = !project.isRemote && FileManager.default.fileExists(atPath: project.url.appendingPathComponent(request.path).path)
                return HistoryFilter(path: request.path, rev: exists ? "HEAD" : hash)
            }
            return HistoryFilter(path: request.path, lines: oneBased(lines.range), rev: hash)
        }
    }

    /// A line's commit was clicked in the Annotate column: the file's history, with that commit picked.
    func openAnnotation(_ entry: LineAnnotations.Entry) {
        guard let project = currentProject, let request = viewerRequest(in: project) else { return }
        let filter = historyFilter(for: request, lines: nil, in: project) ?? HistoryFilter(path: request.path)
        showHistory(filter, in: project, select: entry.hash)
    }

    // MARK: Comparison

    /// The Changes tab lists everything that differs between `target` and the working tree, committed or not.
    /// - Parameters:
    ///   - target: a full ref name or a commit hash.
    ///   - forkPoint: compare with where HEAD and `target` forked (for a branch), rather than with `target` itself.
    func compare(with target: String, title: String, forkPoint: Bool, in project: Project? = nil) {
        guard let project = project ?? currentProject else { return }
        Task { @MainActor [weak self] in
            guard let self else { return }
            let base = forkPoint ? await Git.mergeBase("HEAD", target, in: project.url) : await Git.resolveCommit(target, in: project.url)
            guard let base else {
                self.showToast(forkPoint ? L("\(title) and HEAD have no commit in common", "\(title) 和 HEAD 没有共同的提交")
                                         : L("No commit named “\(title)”", "找不到“\(title)”这个提交"))
                return
            }
            self.startComparison(Comparison(target: target, title: title, forkPoint: forkPoint, base: base), in: project)
        }
    }

    /// The Changes tab lists what differs between two commits, the older one on the left (as the IDE's Compare Versions).
    func compareCommits(_ older: Commit, _ newer: Commit, in project: Project? = nil) {
        guard let project = project ?? currentProject else { return }
        startComparison(Comparison(target: older.hash, title: older.shortHash, forkPoint: false, base: older.hash,
                                   other: .init(target: newer.hash, title: newer.shortHash, hash: newer.hash)), in: project)
    }

    /// The Changes tab lists what differs between two branches or tags, whichever is checked out: `first` on the left,
    /// `second` on the right. `forkPoint`: what `second` changed since it forked from `first`.
    func compareRefs(_ first: GitRef, _ second: GitRef, forkPoint: Bool, in project: Project) {
        compare(.init(first), .init(second), forkPoint: forkPoint, in: project)
    }

    /// Compares `compared`, or the working tree where there is none, with what was picked for it, on the left. A branch is
    /// compared from where the two forked: what this side changed, not what the other did since.
    func compare(_ compared: QuickOpenModel.Compared?, with picked: QuickOpenModel.Compared) {
        guard let compared else { return compare(with: picked.name, title: picked.title, forkPoint: picked.isBranch) }
        guard let project = currentProject else { return }
        compare(picked, compared, forkPoint: compared.isBranch && picked.isBranch, olderFirst: true, in: project)
    }

    /// `olderFirst`: the other way round where `second`, all of it in `first`, has nothing of its own to show.
    private func compare(_ first: QuickOpenModel.Compared, _ second: QuickOpenModel.Compared, forkPoint: Bool, olderFirst: Bool = false,
                         in project: Project) {
        Task { @MainActor [weak self] in
            async let fork = Git.mergeBase(first.name, second.name, in: project.url)
            async let firstHash = Git.resolveCommit(first.name, in: project.url)
            async let secondHash = Git.resolveCommit(second.name, in: project.url)
            let (base, left, right) = await (fork, firstHash, secondHash)
            guard let self else { return }
            guard let left, let right else {
                let missing = left == nil ? first.title : second.title
                self.showToast(L("No commit named “\(missing)”", "找不到“\(missing)”这个提交"))
                return
            }
            let isTurned = olderFirst && base == right && left != right
            let (from, to) = isTurned ? (second, first) : (first, second)
            guard let start = forkPoint ? base : isTurned ? right : left else {
                self.showToast(L("\(first.title) and \(second.title) have no commit in common", "\(first.title) 和 \(second.title) 没有共同的提交"))
                return
            }
            self.startComparison(Comparison(target: from.name, title: from.title, forkPoint: forkPoint, base: start,
                                            other: .init(target: to.name, title: to.title, hash: isTurned ? left : right)), in: project)
        }
    }

    /// The other way round: what was on the left on the right. The file on screen stays on it.
    func swapComparison(in project: Project) {
        guard let swapped = project.comparison?.swapped else { return }
        // The Log's commits of one side go by which side that is.
        endComparisonCommits(in: project)
        project.comparison = swapped
        project.compareCounts = project.compareCounts.map { CompareCounts(newer: $0.older, older: $0.newer) }
        project.clearCompared()
        project.compareError = nil
        project.loadComparison()
    }

    /// Shows `comparison` in the project's Changes tab, from the top.
    func startComparison(_ comparison: Comparison, in project: Project) {
        if popup == .gitGraph || popup == .quickOpen { dismissPopup(restoreFocus: false) }
        if selectedProjectID != project.id { select(project) }
        endComparisonCommits(in: project)
        project.comparison = comparison
        project.compareCounts = nil
        project.compareAuthor = nil
        project.clearCompared()
        project.compareSelectedID = nil
        project.compareCollapsed = ChangeTree.apartHeaders
        project.compareError = nil
        project.browsedPath = nil
        project.tab = .changes
        if !listVisible { withAnimation(.snappy(duration: 0.2)) { listVisible = true } }
        project.loadComparison()
        focusList()
    }

    /// The two commits picked together in a list, older first (lists run newest first), or nil unless exactly two are.
    func pickedPair(_ ids: Set<String>, in list: [Commit]) -> (older: Commit, newer: Commit)? {
        guard ids.count == 2 else { return nil }
        let picked = list.enumerated().filter { ids.contains($0.element.hash) }
        guard picked.count == 2 else { return nil }
        return (picked[1].element, picked[0].element)
    }

    /// Back to the local changes.
    func endComparison(in project: Project? = nil) {
        guard let project = project ?? currentProject, project.comparison != nil else { return }
        endComparisonCommits(in: project)
        project.comparison = nil
        project.compareCounts = nil
        project.clearCompared()
        project.compareSelectedID = nil
        project.compareError = nil
        project.loadComparison()
        syncViewer()
    }

    /// The Log lists the commits only one side of the comparison has (#37): the newer side's (what HEAD is ahead by),
    /// or the side compared with (what HEAD is behind by). Its commits open as any in the Log do.
    func showComparisonCommits(newerSide: Bool, in project: Project) {
        guard let comparison = project.comparison, comparison.stash == nil else { return }
        let newer = comparison.other.map { ($0.hash, $0.title) } ?? ("HEAD", project.status.branch ?? "HEAD")
        let older = (comparison.target, comparison.title)
        let range = newerSide ? LogRange(include: newer.0, exclude: older.0, includeTitle: newer.1, excludeTitle: older.1, newerSide: true)
                              : LogRange(include: older.0, exclude: newer.0, includeTitle: older.1, excludeTitle: newer.1, newerSide: false)
        if selectedProjectID != project.id { select(project) }
        project.history = nil
        project.historyPaths = [:]
        project.logRange = range
        project.logRefs = []
        project.logAllBranches = false
        project.logQuery = ""
        project.browsedPath = nil
        project.tab = .log
        project.commits = []
        project.pickCommit(nil)
        project.selectedCommitFileID = nil
        if !listVisible { withAnimation(.snappy(duration: 0.2)) { listVisible = true } }
        project.loadLog(reset: true) { [weak self, weak project] in
            guard let self, let project else { return }
            self.commitSelectionChanged(project)
        }
        focusList()
    }

    /// Back to HEAD's history from a comparison's commits.
    func endComparisonCommits(in project: Project) {
        guard project.logRange != nil else { return }
        project.logRange = nil
        project.commits = []
        project.pickCommit(nil)
        project.loadLog(reset: true) { [weak self, weak project] in
            guard let self, let project, project.tab == .log else { return }
            self.commitSelectionChanged(project)
        }
    }

    /// Picks a branch or tag (or types a commit) to compare the working tree with, or `compared`: the branch, tag or commit
    /// "Compare with Branch…" was chosen on.
    func showComparePicker(for compared: QuickOpenModel.Compared? = nil) {
        guard currentProject != nil else { return }
        guard let compared else { return showQuickOpen(.branches) }
        quickOpen.prepare(scope: .branches, comparing: compared)
        present(.quickOpen)
    }

    func compareSelectionChanged(_ project: Project) {
        guard project.id == selectedProjectID, project.tab == .changes, project.followsList, let comparison = project.comparison,
              let id = project.compareSelectedID,
              let change = project.compareChanges.first(where: { ChangeRow.fileID($0) == id }) else { return }
        if project.browsedPath != change.path { project.browsedPath = nil }
        showCompared(change, with: comparison, in: project)
        noteRecent(project, change.path)
    }

    func showCompared(_ change: FileChange, with comparison: Comparison, in project: Project) {
        let request = project.request(compared: change, with: comparison, ignoreWhitespace: settings.ignoreWhitespace)
        if keptTabTakes(request, in: project) { return }
        if request == viewer.request {
            viewer.reloadIfStale(base: comparison.base)
        } else {
            let sameFile = viewer.request?.path == request.path && viewer.request?.root == request.root
            viewer.open(request, preserveScroll: sameFile)
        }
        notePreview(in: project)
    }

    /// The comparison list's part of `syncViewer`.
    func syncComparison(_ project: Project, _ comparison: Comparison) {
        if let id = project.compareSelectedID {
            if !id.hasPrefix("f:") { return } // a folder or group row; leave the viewer alone
            if let change = project.compareChanges.first(where: { ChangeRow.fileID($0) == id }) {
                showCompared(change, with: comparison, in: project)
                return
            }
            if viewer.isEditing(root: project.url, path: String(id.dropFirst(2))) {
                viewer.reloadIfStale(base: comparison.base)
                return
            }
        }
        if let first = project.comparedInOrder(flat: settings.flatList).first {
            project.compareSelectedID = ChangeRow.fileID(first)
            showCompared(first, with: comparison, in: project)
        } else if !project.isLoadingCompare {
            project.compareSelectedID = nil
            clearFollowed(project)
        }
    }

    // MARK: Menus

    /// A commit's right-click menu in the Log.
    func logCommitMenu(_ commit: Commit, in project: Project) -> NSMenu {
        let menu = NSMenu()
        if project.selectedCommitIDs.contains(commit.hash), let pair = pickedPair(project.selectedCommitIDs, in: project.commits) {
            menu.addItem(ClosureMenuItem(L("Compare \(pair.older.shortHash) with \(pair.newer.shortHash)",
                                           "比较 \(pair.older.shortHash) 与 \(pair.newer.shortHash)")) { [weak self] in
                self?.compareCommits(pair.older, pair.newer, in: project)
            })
            menu.addItem(.separator())
        }
        menu.addItem(ClosureMenuItem(L("Compare with Working Tree", "与工作区比较")) { [weak self] in
            self?.compare(with: commit.hash, title: commit.shortHash, forkPoint: false, in: project)
        })
        menu.addItem(ClosureMenuItem(L("Compare with Branch…", "与分支比较…")) { [weak self] in self?.showComparePicker(for: .init(commit)) })
        menu.addItem(.separator())
        menu.addItem(ClosureMenuItem(L("New Branch Here…", "在此新建分支…")) { [weak self] in
            self?.newBranch(from: commit.hash, startTitle: commit.shortHash, in: project)
        })
        menu.addItem(ClosureMenuItem(L("New Tag Here…", "在此新建标签…")) { [weak self] in
            self?.newTag(at: commit, in: project)
        })
        addTagItems(to: menu, commit: commit, in: project, remotes: project.remoteNames)
        menu.addItem(ClosureMenuItem(L("Checkout Revision…", "检出此版本…")) { [weak self] in
            self?.checkoutRevision(commit.hash, title: commit.shortHash, in: project)
        })
        menu.addItem(.separator())
        let picked = menuCommits(commit, picked: project.selectedCommitIDs, in: project.commits)
        addHistoryEditItems(to: menu, commit: commit, commits: picked, list: project.commits, project: project)
        menu.addItem(.separator())
        addPatchItems(to: menu, .commits(picked), in: project)
        menu.addItem(ClosureMenuItem(L("Export Archive…", "导出压缩包…")) { [weak self] in
            self?.exportArchive(commit.hash, title: commit.shortHash, in: project)
        })
        addReviewItem(to: menu, hash: commit.hash, shortHash: commit.shortHash, in: project)
        menu.addItem(.separator())
        menu.addItem(ClosureMenuItem(L("Copy Hash", "复制哈希")) { [weak self] in self?.copyText(commit.hash) })
        menu.addItem(ClosureMenuItem(L("Copy Message", "复制提交信息")) { [weak self] in self?.copyText(commit.subject) })
        return menu
    }

    /// A file's right-click menu in a commit's file list.
    func commitFileMenu(_ change: FileChange, in commit: Commit, project: Project) -> NSMenu {
        let menu = NSMenu()
        let request = project.request(for: change, in: commit, ignoreWhitespace: settings.ignoreWhitespace)
        let history = ClosureMenuItem(L("Show History", "查看历史")) { [weak self] in
            guard let self, let filter = self.historyFilter(for: request, lines: nil, in: project) else { return }
            self.showHistory(filter, in: project)
        }
        history.isAvailable = historyFilter(for: request, lines: nil, in: project) != nil
        menu.addItem(history)
        addCodexItem(to: menu, path: change.path, in: project)
        addMarkItems(to: menu, [change.path], in: project)
        menu.addItem(.separator())
        addCopyPathItems(to: menu, paths: [change.path], in: project.url)
        return menu
    }

    func copyText(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        showToast(L("Copied", "已复制"))
    }

    /// History, Annotate and comparison items for the viewer's right-click menu.
    func addHistoryItems(to menu: NSMenu, project: Project, on canvas: CodeCanvasView?) {
        guard let request = viewerRequest(in: project) else { return }
        let annotate = ClosureMenuItem(L("Annotate with Git Blame", "逐行追溯 (Blame)")) { [weak self] in self?.viewer.toggleAnnotate() }
        annotate.state = viewer.annotating ? .on : .off
        annotate.isAvailable = viewer.annotating || viewer.canAnnotate
        menu.addItem(annotate)
        let file = ClosureMenuItem(L("Show History", "查看历史")) { [weak self] in self?.showHistoryForCurrentFile() }
        file.isAvailable = historyFilter(for: request, lines: nil, in: project) != nil
        menu.addItem(file)
        if let canvas, canvas === viewer.container?.canvas, let lines = canvas.selectedLines(), canvas.selectedText() != nil {
            let selection = ClosureMenuItem(L("Show History for Selection", "查看所选内容的历史")) { [weak self] in
                self?.showHistoryForSelection()
            }
            selection.isAvailable = selectionMayHaveHistory(request, lines, in: project)
            menu.addItem(selection)
        }
        menu.addItem(.separator())
    }
}

extension DiffDocument {
    /// The lines of the left side that `lines` of the right side stand for (0-based). Nil when all of them are new.
    func leftLines(forRight lines: ClosedRange<Int>) -> ClosedRange<Int>? {
        Hunk.oldLines(forNew: lines, in: hunks, oldCount: left.lines.count)
    }
}
