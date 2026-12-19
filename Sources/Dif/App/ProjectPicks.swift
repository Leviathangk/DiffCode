import AppKit

/// Several rows of the projects' list picked at once (#121), to remove them together: ⌘-click adds a row or takes it out
/// again, ⇧-click takes every row from the last one clicked. Rows go by their keys (`AppStore.lineKey`). Nothing is
/// picked while there is only the row on screen: that one is the project (or group) selected.
struct ProjectPicks: Equatable {
    /// Two rows or more, or none.
    private(set) var keys: Set<String> = []
    /// Where a ⇧-click starts: the row ⌘-clicked last; without one, the row on screen.
    private var anchor: String?

    /// The rows picked among those the list shows: one folded away or left out by a search doesn't count.
    func picked(in shown: [String]) -> Set<String> {
        let visible = keys.intersection(shown)
        return visible.count > 1 ? visible : []
    }

    /// ⌘-click on `key`, with the row of `current` on screen. Returns the one row left when the others are taken out,
    /// for it to come on screen.
    mutating func toggle(_ key: String, current: String?, shown: [String]) -> String? {
        var all = picked(in: shown)
        if all.isEmpty, let current, shown.contains(current) { all = [current] }
        if all.remove(key) == nil { all.insert(key) }
        anchor = key
        keys = all.count > 1 ? all : []
        return all.count == 1 ? all.first : nil
    }

    /// ⇧-click on `key`: every row from the anchor to it. Returns it when that is no other row.
    mutating func extend(to key: String, current: String?, shown: [String]) -> String? {
        let start = [anchor, current].compactMap { $0 }.first(where: shown.contains) ?? key
        let range = ListSelection.range(in: shown, from: start, to: key)
        anchor = start
        keys = range.count > 1 ? range : []
        return range.count == 1 ? key : nil
    }

    mutating func clear() { self = ProjectPicks() }
}

extension AppStore {
    /// A click on a row of the projects' list, whose rows are `shown` (their keys, top to bottom).
    func clickProjectRow(_ key: String, shown: [String], flags: NSEvent.ModifierFlags = NSApp.currentEvent?.modifierFlags ?? []) {
        let current = groupInView ?? currentProject?.key
        let single: String?
        if flags.contains(.command) {
            single = projectPicks.toggle(key, current: current, shown: shown)
            // The row on screen is the only one left: it already is.
            if single == current { return }
        } else if flags.contains(.shift) {
            single = projectPicks.extend(to: key, current: current, shown: shown)
        } else {
            single = key
        }
        guard let single else { return }
        if projectGroups.contains(single) {
            selectGroup(single)
        } else if let project = projects.first(where: { $0.key == single }) {
            select(project)
        }
    }

    /// The projects the rows `keys` stand for, to take out of the list: a group's, every one under it. Not the worktrees
    /// git lists: those follow their repository, as when one project is removed.
    func removableProjects(_ keys: Set<String>) -> [Project] {
        let grouped = Set(projectGroups.filter(keys.contains).flatMap(groupProjects).map(\.id))
        return projects.filter { !$0.isDerived && (grouped.contains($0.id) || keys.contains($0.key)) }
    }

    /// Takes the rows picked out of the list, once confirmed. Nothing on disk changes.
    func removePickedProjects(_ keys: Set<String>) {
        let gone = removableProjects(keys)
        guard !gone.isEmpty else { return }
        var request = DialogRequest(style: .destructive, symbol: "folder",
                                    title: gone.count == 1 ? L("Remove 1 project from \(appName)?", "从 \(appName) 中移除 1 个项目？")
                                        : L("Remove \(gone.count) projects from \(appName)?", "从 \(appName) 中移除 \(gone.count) 个项目？"),
                                    confirmTitle: L("Remove", "移除"))
        request.message = L("Only the list changes: the folders and their files stay as they are.", "只是从列表中移除：文件夹和其中的文件都不会改动。")
        request.items = gone.prefix(8).map { DialogRequest.Item(title: $0.name, detail: $0.url.displayPath, symbol: "folder") }
        request.hiddenCount = max(0, gone.count - 8)
        let groups = projectGroups.filter(keys.contains)
        request.onConfirm = { [weak self] in self?.remove(gone, groups: groups) }
        ask(request)
    }

    /// Takes projects out of the list together, and the groups given. What was on screen gives way once, to a project
    /// that stays.
    private func remove(_ gone: [Project], groups: [String]) {
        projectPicks.clear()
        let ids = Set(gone.map(\.id))
        let stays = { (project: Project) in !ids.contains(project.id) && !(project.isDerived && project.worktreeOf.map(ids.contains) == true) }
        if let current = currentProject, !stays(current) {
            selectedProjectID = projects.first(where: stays)?.id
            syncViewer()
        }
        for project in gone where projects.contains(where: { $0.id == project.id }) { remove(project) }
        groups.forEach(ungroup)
    }
}
