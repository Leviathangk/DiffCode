import Foundation

/// The less used projects, below a divider at the end of the sidebar's list (#64): set aside by a drag across it or from
/// a row's menu, and folded away under it when not wanted. Only the list's order and look change.
extension AppStore {
    /// The path of the block a top-level line starts: its project's, or its group's folder.
    func lineKey(_ line: ProjectTree.Line) -> String {
        switch line {
        case .group(let index, _): return projectGroups[index]
        case .project(let row): return projects[row.index].key
        }
    }

    func isSetAside(_ key: String) -> Bool { setAsideProjects.contains(key) }

    /// The lines in the two parts of the list: above the divider, and below it (all of them, folded or not).
    func projectSections(_ lines: [ProjectTree.Line]) -> (kept: [ProjectTree.Line], aside: [ProjectTree.Line]) {
        let aside = Set(setAsideProjects)
        guard !aside.isEmpty else { return (lines, []) }
        return ProjectTree.sections(lines) { aside.contains(lineKey($0)) }
    }

    /// The lines on screen: those below the divider only while it is unfolded.
    var visibleProjectLines: [ProjectTree.Line] {
        let parts = projectSections(projectLines)
        return setAsideFolded ? parts.kept : parts.kept + parts.aside
    }

    /// Below the divider, or back above it; at the end of its part unless a drag put it elsewhere.
    func setAside(_ key: String, _ aside: Bool) {
        setAsideProjects.removeAll { $0 == key }
        if aside { setAsideProjects.append(key) }
        updateDormancy()
        persistProjects()
    }

    /// Everything below the divider back above it; the divider goes with the last.
    func bringAllBack() {
        setAsideProjects.removeAll()
        updateDormancy()
        persistProjects()
    }

    func toggleSetAsideFolded() {
        setAsideFolded.toggle()
        updateDormancy()
        persistProjects()
    }

    /// Unfolds the less used at the bottom of the column of pictures, or folds them away (#177).
    func toggleRailLessUsed() {
        railLessUsed.toggle()
        persistProjects()
    }

    /// A project or group picked that is not in the tab on screen: one of the less used comes with the others beside it,
    /// as in the list, so that it is still there once something else is picked (#177).
    func unfoldRail(for key: String) {
        guard usesRail, !railLessUsed, setAsideProjects.contains(key), activeTab != key else { return }
        railLessUsed = true
        persistProjects()
    }

    /// The changes in the projects below the divider, counted on it while they are folded away.
    var setAsideChanges: Int {
        var ids = Set<UUID>()
        for line in projectSections(projectLines).aside {
            switch line {
            case .group(_, let members): projects(inGroup: members).forEach { ids.insert($0.id) }
            case .project(let row): ids.insert(projects[row.index].id)
            }
        }
        return projects.filter { ids.contains($0.id) }.reduce(0) { $0 + $1.changedFiles.count }
    }

    /// The top-level projects a block moves with: the project, or its group's, in order.
    func blockRoots(_ line: ProjectTree.Line) -> [UUID] {
        switch line {
        case .group(_, let members): return members.map { projects[$0].id }
        case .project(let row): return [projects[row.index].id]
        }
    }

    /// Moves top-level projects (one, or a group's) together before `before`, or to the end of the list; what is under
    /// them follows, being shown under them wherever they are.
    func moveProjects(_ roots: [UUID], before: UUID?) {
        if let before, roots.contains(before) { return }
        var moved: [Project] = []
        for id in roots {
            if let index = projects.firstIndex(where: { $0.id == id }) { moved.append(projects.remove(at: index)) }
        }
        let at = before.flatMap { id in projects.firstIndex { $0.id == id } } ?? projects.count
        projects.insert(contentsOf: moved, at: at)
        persistProjects()
    }
}
