import AppKit
import SwiftUI

/// The Annotate column's own right-click menu (#119): what can be done with the commit of the line under the pointer,
/// as the JetBrains IDEs offer it in theirs.
extension AppStore {
    /// The menu for `line` of the right side (0-based; nil below the last line), as `annotations` has it. A line not
    /// committed yet leaves only the item that turns Annotate off.
    func annotationMenu(line: Int?, in annotations: LineAnnotations?) -> NSMenu {
        let menu = NSMenu()
        let entry = line.flatMap { annotations?.entry(atLine: $0) }
        let origin = line.flatMap { annotations?.origin(atLine: $0) }
        func add(_ title: String, enabled: Bool = true, _ action: @escaping (AppStore) -> Void) {
            let item = ClosureMenuItem(title) { [weak self] in if let self { action(self) } }
            item.isAvailable = enabled
            menu.addItem(item)
        }
        add(L("Close Annotations", "关闭追溯")) { store in
            if store.viewer.annotating { store.viewer.toggleAnnotate() }
        }
        menu.addItem(.separator())
        add(L("Show Diff", "查看这次提交的改动"), enabled: entry != nil) { store in
            if let entry { store.showAnnotationDiff(entry) }
        }
        add(L("Copy Hash", "复制哈希"), enabled: entry != nil) { store in
            if let entry { store.copyText(entry.hash) }
        }
        menu.addItem(.separator())
        add(L("Annotate Revision", "追溯这个版本"), enabled: entry != nil) { store in
            if let entry { store.openRevision(entry.hash, path: entry.path, line: origin) }
        }
        // Not for the commit that added the file: there is nothing before it.
        add(L("Annotate Previous Revision", "追溯上一版本"), enabled: entry?.previousHash != nil) { store in
            if let entry { store.annotatePreviousRevision(entry, line: origin) }
        }
        menu.addItem(.separator())
        add(L("Show in File History", "在文件历史中显示"), enabled: entry != nil) { store in
            if let entry { store.openAnnotation(entry) }
        }
        return menu
    }

    /// Show Diff: the commit in the Log as the branch lists it (not the file's history), with this file's change in
    /// it on screen and the commit's other files beside it.
    func showAnnotationDiff(_ entry: LineAnnotations.Entry) {
        guard let project = currentProject, let request = viewer.request, request.root == project.url else { return }
        let hash = entry.hash
        let file = ChangeRow.fileID(entry.path.isEmpty ? request.path : entry.path)
        project.history = nil
        project.historyPaths = [:]
        project.logRange = nil
        project.logQuery = ""
        project.browsedPath = nil
        project.tab = .log
        project.commits = []
        project.pickCommit(hash)
        project.selectedCommitFileID = file
        if !listVisible { withAnimation(.snappy(duration: 0.2)) { listVisible = true } }
        markInDockedGraph(hash)
        // A commit far down a long history: enough of it in one go.
        project.loadLog(reset: true, atLeast: 2000) { [weak self, weak project] in
            guard let self, let project, project.history == nil else { return }
            guard !project.commits.contains(where: { $0.hash == hash }) else {
                self.pickAnnotationCommit(hash, file: file, in: project)
                return
            }
            // Not on the branches the Log lists (or hidden by its filters): shown at the top anyway.
            Task { @MainActor [weak self] in
                guard project.history == nil else { return }
                if let commit = await Git.commit(hash, in: project.url) { project.commits.insert(commit, at: 0) }
                self?.pickAnnotationCommit(hash, file: file, in: project)
            }
        }
        focusList()
    }

    private func pickAnnotationCommit(_ hash: String, file: String, in project: Project) {
        project.askForCommitFile(hash, ChangeRow.path(ofFileID: file))
        project.pickCommit(hash)
        // Kept by the files' loading, as the commit has it.
        project.selectedCommitFileID = file
        commitSelectionChanged(project)
    }

    /// Annotate Revision: the file as commit `hash` has it at `path`, on its own (read-only, no diff) and annotated,
    /// at `line` (0-based). It stays on screen until something else is picked.
    func openRevision(_ hash: String, path: String, line: Int?) {
        guard let project = currentProject, let current = viewer.request, current.root == project.url else { return }
        let request = DiffRequest(root: project.url, path: path.isEmpty ? current.path : path, oldPath: nil, kind: nil,
                                  source: .revision(hash: hash))
        project.browsedPath = nil
        // Into the preview tab (#120), or the tab kept open that has it.
        if keptTabTakes(request, in: project, line: line.map { $0 + 1 }) { return }
        project.revisionView = request
        viewer.open(request, line: line.map { $0 + 1 })
        notePreview(in: project)
    }

    /// Annotate Previous Revision: the file as it was just before the line's commit (the commit and path git blame
    /// names as `previous`, so a rename is followed), at the line where the commit's line was: an unchanged line where
    /// it stood, a changed one where its change starts.
    func annotatePreviousRevision(_ entry: LineAnnotations.Entry, line: Int?) {
        guard let previous = entry.previousHash, let project = currentProject, let from = viewer.request else { return }
        let path = entry.path.isEmpty ? from.path : entry.path
        let previousPath = entry.previousPath ?? path
        let root = project.url
        Task { @MainActor [weak self] in
            var mapped: Int?
            if let line {
                async let newData = Git.blob(rev: entry.hash, path: path, in: root)
                async let oldData = Git.blob(rev: previous, path: previousPath, in: root)
                let (new, old) = await (newData, oldData)
                if let new, let old {
                    mapped = await Self.previousLine(line, new: new, old: old)
                }
            }
            // Moved on meanwhile: what was picked stays.
            guard let self, self.viewer.request == from else { return }
            self.openRevision(previous, path: previousPath, line: mapped)
        }
    }

    /// Where `line` (0-based) of `new` was in `old`, by the diff the viewer shows; nil when the two cannot be compared.
    nonisolated static func previousLine(_ line: Int, new: Data, old: Data) async -> Int? {
        guard let hunks = await DiffLoader.computeHunks(old: old, new: new, ignoreWhitespace: false) else { return nil }
        return Hunk.oldLine(forNew: line, in: hunks, oldCount: Git.lineCount(of: old))
    }
}
