import Foundation

/// Groups of the user's own in the projects' list (#180): made for the projects picked, with a name, beside those that are
/// folders (#32). A project goes in or out by its right-click menu or by a drag. A group is where the first of its projects
/// is, and goes with the last of them.
extension AppStore {
    /// The list's groups. A window of one folder's repositories has none of the user's own.
    var groups: ProjectTree.Groups { ProjectTree.Groups(projectGroups, chosen: projectChoices) }

    /// What a group is called: the name the user gave it, or its folder's.
    func groupName(_ folder: String) -> String { groupNames[folder] ?? (folder as NSString).lastPathComponent }

    /// What a group's name shows under the pointer: where its folder is; one of the user's own has none.
    func groupTip(_ folder: String) -> String { ProjectTree.isOwnGroup(folder) ? groupName(folder) : folder }

    /// A group a menu offers.
    struct GroupChoice: Identifiable, Equatable {
        /// Its key.
        var id: String
        var name: String
    }

    /// What a menu has about groups: into one of `choices`, a new one, or out of theirs.
    struct GroupMenu: Equatable {
        /// The projects it is for.
        var projects: [UUID]
        /// The user's own groups, and the folders these are inside, to go back to; in the list's order.
        var choices: [GroupChoice]
        /// The one they are all in.
        var current: String?
        var canLeave: Bool
    }

    /// What the menus of all the rows offer, worked out once for a list: SwiftUI builds the menus with the rows.
    struct GroupOffers: Equatable {
        struct Member: Equatable {
            var id: UUID
            /// The group it is in, and the one its folder is in.
            var group: String?
            var home: String?
        }

        /// Every group in the order the list shows them, those nothing shows at the end: their projects are under others.
        var groups: [GroupChoice] = []
        /// The projects that can be put in one, in the list's order: those at the top level or in a group. What is under
        /// another project goes where that one is.
        var members: [Member] = []

        /// The menu for these projects; nil when none of them can go in a group.
        func menu(for ids: [UUID]) -> GroupMenu? {
            let these = members.filter { ids.contains($0.id) }
            guard let first = these.first else { return nil }
            let homes = Set(these.compactMap(\.home))
            return GroupMenu(projects: these.map(\.id), choices: groups.filter { ProjectTree.isOwnGroup($0.id) || homes.contains($0.id) },
                             current: these.allSatisfy { $0.group == first.group } ? first.group : nil,
                             canLeave: these.contains { $0.group != nil })
        }
    }

    /// A window of one folder's repositories offers nothing: it has no groups to put them in.
    var groupOffers: GroupOffers {
        guard isMainWindow else { return GroupOffers() }
        let listed = projectGroups.isEmpty ? [] : projectLines.compactMap { line -> String? in
            if case .group(let index, _) = line { return projectGroups[index] } else { return nil }
        }
        let groups = self.groups, parents = projectParents
        let under = Set(projects.indices.filter { parents[$0] != nil || projects[$0].isDerived }.map { projects[$0].id })
        return GroupOffers(groups: (listed + projectGroups.filter { !listed.contains($0) }).map { GroupChoice(id: $0, name: groupName($0)) },
                           members: projectsAsListed.filter { !under.contains($0.id) }.map { project in
            GroupOffers.Member(id: project.id, group: groups.key(of: project.key), home: groups.folder(of: project.key).map { groups.keys[$0] })
        })
    }

    /// Those of `ids` that can be put in a group, in the list's order.
    private func groupable(_ ids: [UUID]) -> [UUID] {
        groupOffers.members.map(\.id).filter(ids.contains)
    }

    private func groupKey(of id: UUID) -> String? {
        projects.first { $0.id == id }.flatMap { groups.key(of: $0.key) }
    }

    // MARK: Making and naming one

    /// Asks for the name of a new group for these projects.
    func askNewGroup(_ ids: [UUID]) {
        guard let first = projects.first(where: { $0.id == ids.first }) else { return }
        var request = DialogRequest(style: .info, symbol: "folder.badge.plus", title: L("New group", "新建分组"),
                                    confirmTitle: L("Create", "新建"))
        request.message = ids.count == 1
            ? L("\(first.name) goes in it. Drag other projects onto it, or use their right-click menu.",
                "\(first.name) 会放进去。其他项目可以拖进来，也可以用右键菜单移进来。")
            : L("The \(ids.count) projects go in it. Drag others onto it, or use their right-click menu.",
                "选中的 \(ids.count) 个项目会放进去。其他项目可以拖进来，也可以用右键菜单移进来。")
        let taken = namesOfOwnGroups()
        request.input = .init(placeholder: L("Name", "分组的名字"), text: "", problem: { Self.ownNameProblem($0, taken: taken) })
        request.onSubmit = { [weak self] text in _ = self?.newGroup(text, with: ids) }
        ask(request)
    }

    private func namesOfOwnGroups(except: String? = nil) -> [String] {
        projectGroups.filter { ProjectTree.isOwnGroup($0) && $0 != except }.map(groupName)
    }

    /// What is wrong with a name typed for a group of the user's own.
    nonisolated static func ownNameProblem(_ text: String, taken: [String]) -> String? {
        let name = oneLine(text)
        if name.isEmpty { return L("Type a name", "请输入名称") }
        return taken.contains(name) ? L("There is a group called \(name) already", "已经有叫“\(name)”的分组了") : nil
    }

    /// A name as it is kept: on one line, without the spaces around it.
    private nonisolated static func oneLine(_ text: String) -> String {
        String(text.map { $0.isNewline || $0 == "\t" ? " " : $0 }).trimmingCharacters(in: .whitespaces)
    }

    /// A new group with these projects in it, where the first of them was; its key.
    @discardableResult
    func newGroup(_ text: String, with projects: [UUID]) -> String? {
        let name = Self.oneLine(text)
        tidyProjects()
        let ids = groupable(projects)
        guard let first = ids.first, !name.isEmpty else { return nil }
        var key: String
        repeat { key = ProjectTree.ownGroup + UUID().uuidString.prefix(8).lowercased() } while projectGroups.contains(key)
        // Below the divider (#64) if the first was.
        let aside = self.projects.first { $0.id == first }.flatMap(tabKey(of:)).map(isSetAside) ?? false
        let next = root(after: first, except: ids)
        projectGroups.append(key)
        groupNames[key] = name
        if aside { setAsideProjects.append(key) }
        for id in ids { chooseGroup(key, for: id) }
        moveProjects(ids, before: next)
        updateDormancy()
        return key
    }

    /// Asks for the name a group goes by, with the one it has now picked, ready to be typed over.
    func askGroupName(_ folder: String) {
        let name = groupName(folder)
        var request = DialogRequest(style: .info, symbol: "pencil", title: L("Rename “\(name)”", "重命名“\(name)”"),
                                    confirmTitle: L("Rename", "重命名"))
        if ProjectTree.isOwnGroup(folder) {
            let taken = namesOfOwnGroups(except: folder)
            request.input = .init(placeholder: L("Name", "分组的名字"), text: name, problem: { Self.ownNameProblem($0, taken: taken) })
        } else {
            let own = (folder as NSString).lastPathComponent
            request.message = L("The name it goes by in \(appName). The folder keeps its name, \(own); leave the field empty to go back to it.",
                                "这是它在 \(appName) 里显示的名字，文件夹本身不改名（\(own)）。留空就恢复成文件夹的名字。")
            request.input = .init(placeholder: own, text: name)
        }
        request.onSubmit = { [weak self] text in self?.setGroupName(text, of: folder) }
        ask(request)
    }

    /// Names a group; a folder goes back to its own name with an empty one.
    func setGroupName(_ text: String, of folder: String) {
        let name = Self.oneLine(text)
        if ProjectTree.isOwnGroup(folder) {
            if name.isEmpty { return }
            groupNames[folder] = name
        } else {
            groupNames[folder] = name.isEmpty || name == (folder as NSString).lastPathComponent ? nil : name
        }
        persistProjects()
    }

    // MARK: In and out

    /// Puts projects in a group, at its end.
    func moveToGroup(_ ids: [UUID], _ folder: String) {
        tidyProjects()
        let ids = groupable(ids).filter { groupKey(of: $0) != folder }
        for id in ids { chooseGroup(folder, for: id) }
        moveToEnd(of: folder, ids)
    }

    /// Takes projects out of their groups: each after its own, on the same side of the divider.
    func takeOutOfGroups(_ ids: [UUID]) {
        tidyProjects()
        // From the last one, so that those of one group stay in their order.
        for id in groupable(ids).reversed() {
            guard let group = groupKey(of: id) else { continue }
            let next = after(group: group) ?? nil
            chooseGroup(nil, for: id)
            if isSetAside(group), let key = projects.first(where: { $0.id == id })?.key { setAsideProjects.append(key) }
            moveProjects([id], before: next)
        }
        updateDormancy()
    }

    /// What is dragged in the projects' list: a project, or a group.
    struct DraggedProject: Equatable {
        /// What a drop moves: the project, or the group's projects that are under no other one, in order.
        var roots: [UUID]
        /// Its path, or the group's key: what is set aside for it.
        var key: String
        var isGroup: Bool
    }

    /// The end of a drag in the list, dropped where it shows.
    func drop(_ dragged: DraggedProject, at target: ProjectDrop) {
        let byHand = ordersProjectsByHand
        let before = target.before.flatMap { dragged.roots.contains($0) ? nil : $0 }
        // Onto itself, or beside itself.
        let stays = target.before != nil && before == nil
        let to = target.group.map { projectGroups[$0] }
        let from = dragged.isGroup ? nil : groups.key(of: dragged.key)
        if to == nil, isSetAside(dragged.key) != target.aside { setAside(dragged.key, target.aside) }
        guard !dragged.isGroup, let id = dragged.roots.first, from != to || to != nil else {
            // Ordered by the last change (#142), a drag only takes it across the divider.
            if byHand, !stays { moveProjects(dragged.roots, before: before) }
            return
        }
        if from == to, stays || !byHand { return }
        tidyProjects()
        let beside = from.flatMap { after(group: $0) ?? nil }
        if from != to { chooseGroup(to, for: id) }
        if byHand, let before {
            moveProjects([id], before: before)
        } else if let to {
            moveToEnd(of: to, [id])
        } else if byHand, stays {
            // Just above its group, the first in it: out of it where it is.
            persistProjects()
        } else {
            // The user's own order is not on screen: beside the group it was in.
            moveProjects([id], before: byHand ? nil : beside)
        }
        updateDormancy()
    }

    /// Whether a drop of it on a group goes in it: one of the user's own takes any project, a folder those inside it.
    func takes(_ dragged: DraggedProject, group: Int) -> Bool {
        guard !dragged.isGroup else { return false }
        return ProjectTree.isOwnGroup(projectGroups[group]) || groups.folder(of: dragged.key) == group
    }

    /// Keeps where the user put a project: nothing if that is where its folder is anyway.
    private func chooseGroup(_ group: String?, for id: UUID) {
        guard let key = projects.first(where: { $0.id == id })?.key else { return }
        let groups = self.groups
        let home = groups.folder(of: key).map { groups.keys[$0] }
        // The group is above the divider or below it, not what is in it.
        if group != nil { setAsideProjects.removeAll { $0 == key } }
        projectChoices[key] = group == home ? nil : group ?? ""
    }

    /// The projects in the order the list shows them when it goes by the user's own, so that those of a group are together:
    /// taking one out or putting one in then moves nothing else.
    private func tidyProjects() {
        let paths = projects.map(\.key)
        let owners = projects.map { project in project.worktreeOf.flatMap { id in projects.firstIndex { $0.id == id } } }
        let lines = ProjectTree.lines(rows: ProjectTree.rows(paths: paths, owners: owners), paths: paths, groups: groups)
        let order = lines.compactMap { line -> Int? in if case .project(let row) = line { return row.index } else { return nil } }
        guard order.count == projects.count, order != Array(projects.indices) else { return }
        projects = order.map { projects[$0] }
    }

    /// The first project past `id`, not one of `except`, that is under no other one.
    private func root(after id: UUID, except: [UUID]) -> UUID? {
        let parents = projectParents
        guard let start = projects.firstIndex(where: { $0.id == id }) else { return nil }
        return projects.indices[(start + 1)...].first { parents[$0] == nil && !except.contains(projects[$0].id) }.map { projects[$0].id }
    }

    /// What comes after a group's projects, `except` aside, in tidied order: nil inside for the end of the list; nil if there
    /// is none in it.
    private func after(group: String, except: [UUID] = []) -> UUID?? {
        let parents = projectParents, groups = self.groups
        let last = projects.indices.last { parents[$0] == nil && !except.contains(projects[$0].id) && groups.key(of: projects[$0].key) == group }
        return last.map { root(after: projects[$0].id, except: except) }
    }

    private func moveToEnd(of group: String, _ ids: [UUID]) {
        if let next = after(group: group, except: ids) {
            moveProjects(ids, before: next)
        } else {
            // The first in it: they stay where they are, and the group with them.
            persistProjects()
        }
        updateDormancy()
    }

    /// Drops what is kept of groups and projects no longer listed. `paths`: the projects'.
    func forgetGoneGroups(_ paths: [String]) {
        // A group goes with the last of its projects: a folder's, those inside it, wherever the user put them.
        projectGroups.removeAll { group in
            !paths.contains { ProjectTree.isOwnGroup(group) ? projectChoices[$0] == group : $0.hasPrefix(group + "/") }
        }
        let folders = ProjectTree.Groups(projectGroups), listed = Set(paths)
        let choices = projectChoices.filter { path, group in
            listed.contains(path) && (group.isEmpty ? folders.folder(of: path) != nil : projectGroups.contains(group))
        }
        if choices != projectChoices { projectChoices = choices }
        let names = groupNames.filter { projectGroups.contains($0.key) }
        if names != groupNames { groupNames = names }
    }
}
