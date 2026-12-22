import AppKit

/// How the projects are listed (#142): as the user dragged them, or the one changed last first.
enum ProjectOrder: String, CaseIterable {
    case manual, recent
}

extension ProjectTree {
    /// The order in which `rows` lists projects by their last change: the newest first, a repository or a group being as
    /// new as the newest thing inside it. `changed`: seconds since 1970, nil for one that has not been looked at yet; at
    /// the top level that is one just added, which goes first. Ties keep the list's own order.
    static func recentOrder(changed: [TimeInterval?], parents: [Int?]) -> [Int] {
        let own = parents.indices.map { changed[$0] ?? (parents[$0] == nil ? .infinity : 0) }
        var latest = own
        for index in parents.indices {
            for above in ancestors(of: index, parents: parents) { latest[above] = max(latest[above], own[index]) }
        }
        return parents.indices.sorted { latest[$0] != latest[$1] ? latest[$0] > latest[$1] : $0 < $1 }
    }
}

extension HostFiles {
    /// When the newest of `paths` (files git calls changed) was written, in seconds since 1970; for a deleted one, when its
    /// folder last changed. On another computer it is what the last look at the repository found, so nothing is asked.
    static func lastModified(_ paths: [String], in root: URL) async -> TimeInterval? {
        paths.prefix(surveyLimit).compactMap { path -> TimeInterval? in
            if root.isSSH { return stamp(of: root, path: path).split(separator: "|").first.flatMap { TimeInterval($0) } }
            let file = root.appendingPathComponent(path)
            return modified(file.path) ?? modified(file.deletingLastPathComponent().path)
        }.max()
    }

    private static func modified(_ path: String) -> TimeInterval? {
        var info = stat()
        guard lstat(path, &info) == 0 else { return nil }
        return TimeInterval(info.st_mtimespec.tv_sec) + TimeInterval(info.st_mtimespec.tv_nsec) / 1e9
    }
}

extension Git {
    /// When the commit checked out was made, in seconds since 1970.
    static func headTime(in dir: URL) async -> TimeInterval? {
        guard let text = try? await runString(["-c", "log.showSignature=false", "log", "-1", "--format=%ct", "HEAD"], in: dir) else { return nil }
        return TimeInterval(text.trimmingCharacters(in: .whitespacesAndNewlines))
    }
}

extension AppStore {
    /// Whether the user's own order is the one on screen: only then does dragging or moving a project up or down do anything.
    var ordersProjectsByHand: Bool { settings.projectOrder == .manual }

    /// The order the list is read in (indices), nil for the user's own. It comes from `projectChanges`, which stays as it is
    /// while DiffCode is in use, so rows never move under the pointer.
    var projectReadingOrder: [Int]? {
        guard !ordersProjectsByHand else { return nil }
        return ProjectTree.recentOrder(changed: projects.map { projectChanges[$0.key] }, parents: projectParents)
    }

    /// Every project, as the sidebar lists them.
    var projectsAsListed: [Project] {
        guard let order = projectReadingOrder else { return projects }
        let rows = ProjectTree.rows(paths: projects.map(\.key), owners: projectOwners, order: order)
        return ProjectTree.lines(rows: rows, paths: projects.map(\.key), groups: projectGroups).compactMap { line in
            if case .project(let row) = line { return projects[row.index] }
            return nil
        }
    }

    /// Settings › General › Order projects.
    func setProjectOrder(_ order: ProjectOrder) {
        guard settings.projectOrder != order else { return }
        settings.projectOrder = order
        settings.save()
        if order == .recent { projects.forEach { $0.refresh() } }
        reorderProjects(within: 10)
    }

    /// Reads the order again once every project has been looked at, at most `limit` seconds from now, and not before
    /// `wait` is over or while a mouse button is down: the click that brought DiffCode back may be on a project.
    func reorderProjects(after wait: TimeInterval = 0, within limit: TimeInterval) {
        reorderTask?.cancel()
        guard !ordersProjectsByHand else { return }
        // Read before the list went by it: the order was picked in another window.
        for project in projects where project.lastChange == nil && !project.isBeingRead { project.refresh() }
        let start = Date() + wait
        // Coming to the front while the launch still reads: it has the time it was given.
        let end = max(Date() + limit, reorderTask == nil ? .distantPast : reorderEnd)
        reorderEnd = end
        reorderTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                let now = Date()
                if now >= start, NSEvent.pressedMouseButtons == 0, now >= end || !self.projects.contains(where: \.isBeingRead) {
                    self.reorderTask = nil
                    self.takeProjectChanges()
                    return
                }
                try? await Task.sleep(for: .milliseconds(50))
            }
        }
    }

    /// The last change of every project as known now is what the list goes by from here on, and at the next launch.
    func takeProjectChanges() {
        var taken: [String: TimeInterval] = [:]
        for project in projects { taken[project.key] = project.lastChange ?? projectChanges[project.key] ?? 0 }
        guard taken != projectChanges else { return }
        projectChanges = taken
        if isMainWindow { UserDefaults.standard.set(taken, forKey: "projectChanges") }
    }
}
