import Foundation

extension AppStore {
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
