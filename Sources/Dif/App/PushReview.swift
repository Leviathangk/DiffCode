import SwiftUI

/// What a push sends, before it goes (#96): its commits, then the files they change together, each with the lines it
/// gains and loses; and the way to look at those changes in the Log.
extension AppStore {
    /// The push dialog's list. `base`: what the remote has now (the upstream), against which the files are counted;
    /// nil for a branch the remote does not have yet, whose commits' own changes are put together.
    func pushItems(_ commits: [Commit], base: String?, head: String, in project: Project) async -> (items: [DialogRequest.Item], hidden: Int) {
        let changes: [FileChange]
        if let base {
            changes = (try? await Git.compareFiles(base: base, head: head, in: project.url)) ?? []
        } else {
            changes = ((try? await Git.combinedFiles(commits, in: project.url)) ?? []).map(\.change)
        }
        return Self.pushItems(commits, files: changes)
    }

    /// The commits, all of them, and the first `limit` files, under a heading each; the files left out are counted.
    static func pushItems(_ commits: [Commit], files: [FileChange], limit: Int = 300) -> (items: [DialogRequest.Item], hidden: Int) {
        var items: [DialogRequest.Item] = []
        let count = commits.count
        items.append(.init(title: count == 1 ? L("1 commit", "1 个提交") : L("\(count) commits", "\(count) 个提交"), isHeader: true))
        items += commits.map { DialogRequest.Item(title: $0.subject, detail: $0.shortHash, symbol: "smallcircle.filled.circle") }
        guard !files.isEmpty else { return (items, 0) }
        let added = files.reduce(0) { $0 + ($1.additions ?? 0) }, removed = files.reduce(0) { $0 + ($1.deletions ?? 0) }
        let n = files.count
        items.append(.init(title: n == 1 ? L("1 file changed", "改动了 1 个文件") : L("\(n) files changed", "改动了 \(n) 个文件"),
                           isHeader: true, lines: .init(added: added, removed: removed)))
        items += files.prefix(limit).map { change in
            DialogRequest.Item(title: change.name, detail: change.directory, path: change.path, kind: change.kind,
                               lines: change.additions.map { .init(added: $0, removed: change.deletions ?? 0) })
        }
        return (items, max(0, n - limit))
    }

    /// View Changes in the push dialog: the Log lists the commits the push sends and no others (as a comparison's
    /// commits are listed, #37), all of them picked, so that their changes show together. The push bar over the Log
    /// then pushes them.
    /// - Parameters:
    ///   - include: what is pushed ("HEAD", a branch's full name); `exclude`: what the remote has (the upstream), or
    ///     with none the parent of the first commit the push sends; nil when that is the first commit of all.
    ///   - push: what the heading's Push asks about, where the push bar would push something else: a branch that is not
    ///     checked out, or one that goes to a branch it does not follow (#143).
    func showPushedCommits(_ hashes: [String], include: String, exclude: String?, includeTitle: String, excludeTitle: String,
                           in project: Project, push: LogRange.Push? = nil) {
        if popup != nil { dismissPopup(restoreFocus: false) }
        if selectedProjectID != project.id { select(project) }
        project.history = nil
        project.historyPaths = [:]
        let n = hashes.count
        let heading = n == 1 ? L("1 commit to push to \(excludeTitle)", "要推送到 \(excludeTitle) 的 1 个提交")
                             : L("\(n) commits to push to \(excludeTitle)", "要推送到 \(excludeTitle) 的 \(n) 个提交")
        project.logRange = exclude.map {
            LogRange(include: include, exclude: $0, includeTitle: includeTitle, excludeTitle: excludeTitle, newerSide: true, heading: heading, push: push)
        }
        project.logRefs = exclude == nil && include != "HEAD" ? [include] : []
        project.logAllBranches = false
        project.logQuery = ""
        project.logAuthor = nil
        project.browsedPath = nil
        project.tab = .log
        project.commits = []
        project.pickCommit(nil)
        project.selectedCommitFileID = nil
        // The docked graph lists them itself when the push sends all there is, and picks them with the Log (#179).
        clearDockedPick(project)
        if !listVisible { withAnimation(.snappy(duration: 0.2)) { listVisible = true } }
        project.loadLog(reset: true, atLeast: hashes.count + 1) { [weak self, weak project] in
            guard let self, let project else { return }
            let wanted = Set(hashes)
            let listed = project.commits.map(\.hash).filter(wanted.contains)
            project.selectedCommitIDs = Set(listed)
            project.selectedCommitID = listed.first
            self.showLogPickInGraph(project)
            self.commitSelectionChanged(project)
        }
        focusList()
    }

    /// Once they are pushed, the Log lists the whole history again, the pushed commits still picked in it.
    func endPushedCommits(in project: Project) {
        guard project.logRange?.heading != nil else { return }
        project.logRange = nil
        showLogPickInGraph(project)
    }
}
