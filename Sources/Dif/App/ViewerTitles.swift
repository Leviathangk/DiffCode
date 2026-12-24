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
