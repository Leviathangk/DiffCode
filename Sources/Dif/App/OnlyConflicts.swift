import Foundation

// The Changes list with the files in conflict alone (#195): a click in the banner over it, for a merge of so many files
// that the ones waiting for an answer are hard to find. Only the list is shorter: a commit still takes what it takes.

extension Project {
    /// Whether the list leaves out what is not in conflict. Never with no conflict left: the list is whole again then.
    var showsOnlyConflicts: Bool { onlyConflicts && status.conflictCount > 0 }

    /// The files the list has rows for, before the words typed over it are looked for.
    var shown: [FileChange] { showsOnlyConflicts ? listed.filter { $0.kind == .conflicted } : listed }
}

extension AppStore {
    /// Shows the files in conflict alone, with none of them in a folded folder and one of them picked, or every file again.
    func showOnlyConflicts(_ on: Bool, in project: Project) {
        project.onlyConflicts = on
        guard project.showsOnlyConflicts else { return }
        let hidden = Set(project.shown.flatMap { ChangeTree.ancestors(of: $0.path, in: project.collapsed) })
        if !hidden.isEmpty { project.collapsed.subtract(hidden) }
        let rows = shownInOrder(project)
        guard let pick = rows.first(where: { $0 == project.selectedChangeID }) ?? rows.first else { return }
        project.selectedChangeIDs = [pick]
        guard pick != project.selectedChangeID else { return }
        project.selectedChangeID = pick
        changeSelectionChanged(project)
    }

    /// Where the highlight goes from the file at `path` once that is resolved, and with it out of a list of conflicts
    /// alone: to the next of them, or the one before the last. nil when it stays, as it does on the last one of all, which
    /// brings the whole list back.
    func conflictAfter(_ path: String, in project: Project) -> String? {
        guard project.showsOnlyConflicts, groupInView == nil else { return nil }
        let rows = shownInOrder(project)
        guard let index = rows.firstIndex(of: ChangeRow.fileID(path)) else { return nil }
        return index + 1 < rows.count ? rows[index + 1] : index > 0 ? rows[index - 1] : nil
    }

    /// Goes there, unless the user has gone elsewhere since.
    func goOn(to next: String?, from path: String, in project: Project) {
        guard let next, project.browsedPath == nil, let current = project.selectedChangeID, current.hasPrefix("f:"),
              ChangeRow.path(ofFileID: current) == path else { return }
        project.selectedChangeID = next
        project.selectedChangeIDs = [next]
        changeSelectionChanged(project)
    }

    private func shownInOrder(_ project: Project) -> [String] {
        ChangeTree.orderedFiles(from: project.listedFrom, changes: project.shown, flat: settings.flatList, filter: project.filter,
                                splitUnversioned: true).map { ChangeRow.fileID($0) }
    }
}
