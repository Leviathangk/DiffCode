import Foundation

extension AppStore {
    /// The titles over the two sides of the diff on screen. Where branches are compared, their names go before the commits.
    func titlesOnScreen(_ document: DiffDocument) -> (left: String, right: String) {
        var titles = document.titles { countedOnScreen }
        guard let request = viewer.request, let comparison = projects.first(where: { $0.url == request.root })?.comparison,
              comparison.stash == nil else { return titles }
        let sides: (base: String?, head: String?)
        switch request.source {
        case .worktree(let base): sides = (base, nil)
        case .commit(let hash, let parent): sides = (parent, hash)
        default: return titles
        }
        guard sides.base == comparison.base, sides.head == comparison.head else { return titles }
        if comparison.target.hasPrefix("refs/") {
            titles.left = comparison.forkPoint ? L("Fork from \(comparison.title) · \(titles.left)", "与 \(comparison.title) 的分叉点 · \(titles.left)")
                                               : "\(comparison.title) · \(titles.left)"
        }
        if let other = comparison.other, other.target.hasPrefix("refs/") { titles.right = "\(other.title) · \(titles.right)" }
        return titles
    }

    /// The names of the three panes of a file in conflict (#178): the sides as git's marker lines call them, HEAD with the
    /// branch it is on.
    func mergeTitles(_ threeWay: ThreeWayText) -> (left: String, middle: String, right: String) {
        let branch = viewer.request.flatMap { request in projects.first { $0.url == request.root } }?.status.branch
        let ours = threeWay.names.ours.isEmpty ? "HEAD" : threeWay.names.ours
        return (ours == "HEAD" ? branch.map { "HEAD · \($0)" } ?? ours : ours, L("Result · editable", "合并结果 · 可编辑"),
                threeWay.names.theirs.isEmpty ? L("Incoming", "传入") : L("Incoming · \(threeWay.names.theirs)", "传入 · \(threeWay.names.theirs)"))
    }

    /// The switch over a file in conflict was set to three panes or two. Three need room: where the viewer is narrow, it
    /// takes the window, as ⇧⌘F12 does.
    func showThreePanes(_ on: Bool) {
        if on, viewer.container?.fitsThreePanes == false, shownRegions != [.viewer] {
            showAlone(.viewer)
            let keys = shortcutLabel("view.maximize")
            if !keys.isEmpty { showToast(L("The viewer has the window now · \(keys) brings the rest back", "已让查看器占满窗口 · 按 \(keys) 恢复")) }
        }
        viewer.setThreePanes(on)
    }

    /// How many lines git says were added to and removed from the working tree's file on screen, against the version it is
    /// shown with. Nil while the diff leaves out spaces, which git's count does not.
    var countedOnScreen: (additions: Int, deletions: Int)? {
        guard let request = viewer.request, !request.ignoreWhitespace, case .worktree(let base) = request.source,
              let project = projects.first(where: { $0.url == request.root }) else { return nil }
        let change = project.comparison?.base == base ? project.compareChanges.first { $0.path == request.path }
            : project.changes.first { $0.path == request.path && $0.stage != .staged }
        guard let change, let additions = change.additions, let deletions = change.deletions else { return nil }
        return (additions, deletions)
    }
}
