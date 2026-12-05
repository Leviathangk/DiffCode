import SwiftUI

/// Left column: the projects, and under them the file tree of the one that is selected.
struct SidebarView: View {
    @Environment(AppStore.self) private var store
    /// The projects' height when a drag of the divider under them began.
    @State private var dragStart: CGFloat?
    /// What the projects are searched for; nil while there is no search field.
    @State private var search: String?
    /// Bumped to bring the selected project into sight in the list, once a search ends.
    @State private var revealToken = 0

    var body: some View {
        GeometryReader { proxy in
            VStack(spacing: 0) {
                // Clear space for the traffic lights; still draggable.
                WindowDragArea().frame(height: store.titlebarHeight)

                HStack {
                    SectionLabel(text: L("Projects", "项目"))
                    Spacer()
                    HStack(spacing: 1) {
                        IconButton(symbol: "magnifyingglass", help: L("Search Projects", "搜索项目"), isActive: search != nil, size: 11.5) {
                            if search == nil { search = "" } else { endSearch(refocus: false) }
                        }
                        IconButton(symbol: "plus", help: L("Add Project (⌘N) · right-click for SSH", "添加项目 (⌘N) · 右键可通过 SSH 添加"), size: 12) {
                            store.presentAddProject()
                        }
                        .contextMenu {
                            Button(L("Add Project…", "添加项目…")) { store.presentAddProject() }
                            Button(L("Add Repository over SSH…", "通过 SSH 添加仓库…")) { store.presentAddSSHProject() }
                        }
                    }
                }
                .padding(.leading, 16)
                .padding(.trailing, 8)
                .padding(.bottom, 4)

                if search != nil {
                    searchField
                }

                if let project = store.currentProject, !project.needsAccess, !store.gitMissing {
                    GeometryReader { middle in
                        // The projects take the room they need, up to about a third; once the divider has been
                        // dragged, exactly that much, blank space and all. The tree keeps at least its bar.
                        let height = Self.projectsHeight(count: store.projectLines.count, available: proxy.size.height,
                                                         chosen: store.settings.projectsHeight, room: middle.size.height)
                        VStack(spacing: 0) {
                            projects.frame(height: height)
                            DividerGrip(axis: .rows, color: .difHairline, onDrag: { translation in
                                guard let translation else {
                                    dragStart = nil
                                    store.settings.save()
                                    return
                                }
                                let start = dragStart ?? height
                                if dragStart == nil { dragStart = height }
                                store.settings.projectsHeight = Self.clampedChoice(start + translation, room: middle.size.height)
                            }, onDoubleClick: {
                                // Back to the height that follows the number of projects.
                                store.settings.projectsHeight = nil
                                store.settings.save()
                            })
                            FileTreePanel(project: project)
                                .id(project.id)
                                .clipped()
                        }
                    }
                } else {
                    projects
                }

                Divider().opacity(0.5)
                SidebarFooter()
            }
        }
        // Opaque, like the other panels. The system's translucent sidebar material let a bright wallpaper or
        // window behind show through, and the text, coloured for a dark panel, faded into it.
        .background(Color.difSidebar)
    }

    private var projects: some View {
        let all = store.projectLines
        let query = searchQuery
        let found = query.isEmpty ? [] : store.projectMatches(query)
        let lines = query.isEmpty ? all : store.projectLines(matching: found)
        // Room for the arrows only when something can be folded, so a plain list looks as it always did.
        let nested = all.contains { line in
            if case .project(let row) = line { return row.hasChildren || row.depth > 0 }
            return true
        }
        let paths = store.projects.map(\.key)
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: Self.rowSpacing) {
                    ForEach(lines.map { ProjectLineItem(line: $0, store: store) }) { item in
                        switch item.line {
                        case .group(let index, let members):
                            // While searching nothing folds; the group is there for the projects found in it.
                            GroupRow(folder: store.projectGroups[index], members: members, canFold: query.isEmpty)
                                .frame(height: Self.rowHeight)
                                .opacity(query.isEmpty ? 1 : 0.5)
                                .id(item.id)
                        case .project(let row):
                            let project = store.projects[row.index]
                            let group = row.parent == nil ? ProjectTree.group(of: paths[row.index], in: store.projectGroups) : nil
                            // While searching nothing folds, so there are no arrows; a project shown only because one
                            // found is inside it is dimmed.
                            ProjectRow(project: project, isSelected: project.id == store.selectedProjectID && store.groupInView == nil,
                                       depth: row.depth, hasChildren: query.isEmpty && row.hasChildren, nested: nested,
                                       parent: row.parent.map { store.projects[$0] },
                                       groupFolder: group.map { store.projectGroups[$0] })
                                .frame(height: Self.rowHeight)
                                .opacity(query.isEmpty || found.contains(row.index) ? 1 : 0.5)
                                .id(item.id)
                        }
                    }
                }
                .padding(.horizontal, 8)
                .padding(.bottom, Self.bottomPadding)
            }
            .overlay {
                if !query.isEmpty, lines.isEmpty {
                    Text(L("No projects match", "没有匹配的项目"))
                        .font(.ui(size: 12))
                        .foregroundStyle(Color.difText3)
                }
            }
            .onChange(of: revealToken) { _, _ in
                // After the list is back in full.
                guard let id = store.selectedProjectID else { return }
                DispatchQueue.main.async { proxy.scrollTo(id.uuidString) }
            }
        }
    }

    private var searchQuery: String { search?.trimmingCharacters(in: .whitespaces) ?? "" }

    /// The search over the projects: by name, and for a repository inside another by its path from there. Up and
    /// Down select the projects found in turn, Return picks one and ends the search, Escape ends it.
    private var searchField: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.ui(size: 11, weight: .medium))
                .foregroundStyle(Color.difText3)
            SearchField(text: Binding(get: { search ?? "" }, set: { search = $0 }), placeholder: L("Search projects", "搜索项目"),
                        font: .systemFont(ofSize: 12 * UI.scale), focusToken: 0,
                        onMove: { step($0) }, onSubmit: { pick() }, onCancel: { endSearch(refocus: true) })
                .frame(height: UI.s(18))
            if search?.isEmpty == false {
                Button { search = "" } label: {
                    Image(systemName: "xmark.circle.fill").font(.ui(size: 11)).foregroundStyle(Color.difText3)
                }
                .buttonStyle(.plain)
                .help(L("Clear", "清除"))
            }
        }
        .padding(.horizontal, 9)
        .frame(height: UI.s(26))
        .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Color.difChip))
        .padding(.horizontal, 8)
        .padding(.bottom, 6)
    }

    /// The projects the search finds, in the order the list shows them.
    private var foundProjects: [Project] {
        let query = searchQuery
        guard !query.isEmpty else { return [] }
        let matches = store.projectMatches(query)
        return store.projectRows(matching: matches).filter { matches.contains($0.index) }.map { store.projects[$0.index] }
    }

    /// Up or Down in the search field: the project found above or below the selected one.
    private func step(_ delta: Int) {
        let found = foundProjects
        guard !found.isEmpty else { return }
        let next: Int
        if let at = found.firstIndex(where: { $0.id == store.selectedProjectID }) {
            next = min(max(at + delta, 0), found.count - 1)
        } else {
            next = delta > 0 ? 0 : found.count - 1
        }
        store.select(found[next])
    }

    /// Return in the search field: the selected project if the search found it, else the first one found.
    private func pick() {
        let found = foundProjects
        guard let first = found.first else { return }
        store.select(found.first { $0.id == store.selectedProjectID } ?? first)
        endSearch(refocus: true)
    }

    /// Closes the search field, and brings the selected project into sight in the whole list. `refocus`: the
    /// keyboard was in the field, and goes to the list.
    private func endSearch(refocus: Bool) {
        search = nil
        revealToken += 1
        if refocus, store.listVisible { store.focusList() }
    }

    static var rowHeight: CGFloat { UI.s(40) }
    private static let rowSpacing: CGFloat = 2
    private static let bottomPadding: CGFloat = 6

    /// The file tree's least: its filter bar and the project's name under it, so it can be put nearly out of the
    /// way and still be found.
    static var treeMinimum: CGFloat { UI.s(56) }

    /// The least the column can be shown in: the title bar's strip, the heading, the row and a half a dragged
    /// divider keeps, the divider, the tree's bar and the footer. The terminals never take more than leaves this.
    static func minimumHeight(titlebar: CGFloat) -> CGFloat {
        let heading = UI.s(24) + 4
        return titlebar + heading + ((rowHeight + rowSpacing) * 1.5).rounded() + 1 + treeMinimum + 1 + UI.s(34)
    }

    /// What a drag of the divider may ask for: a row and a half at least, and room left for the tree's bar.
    static func clampedChoice(_ height: CGFloat, room: CGFloat) -> Double {
        let step = rowHeight + rowSpacing
        return Double(max(step * 1.5, min(height, room - 1 - treeMinimum)).rounded())
    }

    /// Every project when they fit; otherwise a cut that leaves half a row showing, so the list reads as scrollable.
    /// A height the user dragged to (`chosen`) is kept as it is, even where it leaves room below the projects: that
    /// room takes folders dropped to add them. `room` is what the projects, the divider and the tree share.
    static func projectsHeight(count: Int, available: CGFloat, chosen: Double? = nil, room: CGFloat = .infinity) -> CGFloat {
        let step = rowHeight + rowSpacing
        let all = CGFloat(max(1, count)) * step - rowSpacing + bottomPadding
        if let chosen {
            return CGFloat(clampedChoice(CGFloat(chosen), room: room))
        }
        let limit = max(step * 2.5, min(step * 6.5, available * 0.34))
        return max(0, min(room - 1 - treeMinimum, all <= limit ? all : ((limit / step - 0.5).rounded(.down) + 0.5) * step))
    }
}

/// The branch under a project's name. A click opens that project's branches and commit graph just below it.
private struct BranchLabel: View {
    let project: Project
    @Environment(AppStore.self) private var store
    @State private var hovering = false
    @State private var frame: CGRect = .zero

    var body: some View {
        let open = store.popup == .gitGraph && store.gitGraph.projectID == project.id
        let lit = hovering || open
        Button {
            store.toggleGitGraph(for: project, anchor: CGPoint(x: frame.minX, y: frame.maxY + 4))
        } label: {
            HStack(spacing: 3) {
                Image(systemName: "arrow.triangle.branch").font(.ui(size: 9, weight: .semibold))
                Text(project.branchLabel).font(.ui(size: 11)).lineLimit(1).truncationMode(.middle)
                if let activity = project.activity {
                    // A checkout, fetch, pull or push at work.
                    ProgressView().controlSize(.mini).scaleEffect(0.7).frame(width: UI.s(10), height: UI.s(10))
                        .help(activity)
                } else {
                    // Commits not yet pushed, and not yet pulled.
                    if project.status.ahead > 0 { Text("↑\(project.status.ahead)").font(.ui(size: 10.5, weight: .medium)).fixedSize() }
                    if project.status.behind > 0 { Text("↓\(project.status.behind)").font(.ui(size: 10.5, weight: .medium)).fixedSize() }
                }
                if let operation = project.status.operation {
                    Text(operation.title).font(.ui(size: 10.5, weight: .medium)).foregroundStyle(Color.orange).lineLimit(1).fixedSize()
                }
                // Always laid out, so nothing moves when it appears.
                Image(systemName: "chevron.down").font(.ui(size: 7, weight: .bold)).opacity(lit ? 1 : 0)
            }
            .foregroundStyle(lit ? Color.difText : Color.difText2)
            .padding(.horizontal, 4)
            .padding(.vertical, 1.5)
            .background(RoundedRectangle(cornerRadius: 4, style: .continuous).fill(lit ? Color.difText.opacity(0.1) : Color.clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // The text stays in line with the project name; only the highlight reaches past it.
        .padding(.horizontal, -4)
        .onHover { hovering = $0 }
        .help(help)
        .background(GeometryReader { proxy in
            Color.clear
                .onAppear { remember(proxy.frame(in: .global)) }
                .onChange(of: proxy.frame(in: .global)) { _, value in remember(value) }
        })
    }

    private var help: String {
        let tracking = project.status.upstream.map { L("Tracking \($0)", "跟踪 \($0)") }
        let action = L("Branches and commit graph (⌥⌘B)", "分支与提交树 (⌥⌘B)")
        return [tracking, action].compactMap { $0 }.joined(separator: "\n")
    }

    private func remember(_ value: CGRect) {
        frame = value
        store.branchLabelFrames[project.id] = value
    }
}

/// A line of the projects' list, known by its project (or its group's folder) whatever its place.
private struct ProjectLineItem: Identifiable {
    let line: ProjectTree.Line
    let id: String

    @MainActor init(line: ProjectTree.Line, store: AppStore) {
        self.line = line
        switch line {
        case .group(let index, _): id = "group:" + store.projectGroups[index]
        case .project(let row): id = store.projects[row.index].id.uuidString
        }
    }
}

/// A plain folder the user added, with its repositories under it (#32): it folds them away, and counts their changes.
private struct GroupRow: View {
    let folder: String
    let members: [Int]
    var canFold = true
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    var body: some View {
        let collapsed = canFold && store.collapsedProjects.contains(folder)
        let inside = store.projects(inGroup: members)
        let changes = inside.reduce(0) { $0 + $1.changedFiles.count }
        let repositories = inside.filter { $0.worktreeOf == nil }.count
        let isSelected = store.groupInView == folder
        HStack(spacing: 9) {
            Group {
                if canFold {
                    Button { store.toggleCollapsed(group: folder) } label: {
                        Image(systemName: "chevron.right")
                            .font(.ui(size: 9, weight: .semibold))
                            .rotationEffect(.degrees(collapsed ? 0 : 90))
                            .foregroundStyle(Color.difText3)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help(collapsed ? L("Expand", "展开") : L("Collapse", "折叠"))
                } else {
                    Color.clear
                }
            }
            .frame(width: UI.s(12))
            .padding(.leading, -3)
            .padding(.trailing, -5)
            RoundedRectangle(cornerRadius: UI.s(24) * 0.28, style: .continuous)
                .fill(Color.difChip)
                .frame(width: UI.s(24), height: UI.s(24))
                .overlay(Image(systemName: collapsed ? "folder.fill" : "folder").font(.ui(size: 11, weight: .medium)).foregroundStyle(Color.difText2))
            VStack(alignment: .leading, spacing: 1) {
                Text((folder as NSString).lastPathComponent)
                    .font(.ui(size: 13, weight: .medium))
                    .foregroundStyle(Color.difText)
                    .lineLimit(1)
                Text(repositories == 1 ? L("1 repository", "1 个仓库") : L("\(repositories) repositories", "\(repositories) 个仓库"))
                    .font(.ui(size: 11))
                    .foregroundStyle(Color.difText2)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            if changes > 0 {
                Text("\(changes)")
                    .font(.ui(size: 10.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(isSelected ? Color.difOnAccent : Color.difText2)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1.5)
                    .background(Capsule().fill(isSelected ? Color.difAccent : Color.difChip))
                    .help(L("Changes in its repositories", "其中各仓库的改动"))
            }
        }
        .padding(.horizontal, 8)
        .frame(maxHeight: .infinity)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous)
            .fill(isSelected ? Color.difSelection : (hovering ? Color.difHover : Color.clear)))
        .contentShape(Rectangle())
        // A click shows the changes of all its repositories; the arrow folds them away in the list.
        .onTapGesture { store.selectGroup(folder) }
        .onHover { hovering = $0 }
        .help(folder)
        .contextMenu {
            Button(L("Show Changes of All Repositories", "查看所有仓库的改动")) { store.selectGroup(folder) }
            Button(collapsed ? L("Expand", "展开") : L("Collapse", "折叠")) { store.toggleCollapsed(group: folder) }
            Button(L("Reveal in Finder", "在 Finder 中显示")) { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder)]) }
            Button(L("Copy Path", "复制路径")) {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(folder, forType: .string)
            }
            Button(L("Refresh", "刷新")) { store.refreshAndDiscover(group: folder) }
            Divider()
            Button(L("Ungroup", "取消分组")) { store.ungroup(folder) }
            Button(L("Remove from \(appName)…", "从 \(appName) 中移除…"), role: .destructive) { store.removeGroup(folder, members: members) }
        }
    }
}

private struct ProjectRow: View {
    let project: Project
    var isSelected: Bool
    var depth = 0
    var hasChildren = false
    /// Whether any project is inside another: then every row leaves room for the arrow.
    var nested = false
    var parent: Project?
    /// The group's folder, for a project at the top of a group.
    var groupFolder: String?
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    /// Under its parent a repository goes by its path from there ("services/core"), and so it does in a group; a
    /// work tree by its folder's name, wherever that folder is.
    private var title: String {
        guard project.worktreeOf == nil, let above = parent?.key ?? groupFolder, project.key.hasPrefix(above + "/") else { return project.name }
        return String(project.key.dropFirst(above.count + 1))
    }

    var body: some View {
        let collapsed = store.collapsedProjects.contains(project.key)
        let changes = project.changedFiles.count + store.hiddenChanges(under: project)
        HStack(spacing: 9) {
            if nested {
                Group {
                    if hasChildren {
                        Button { store.toggleCollapsed(project) } label: {
                            Image(systemName: "chevron.right")
                                .font(.ui(size: 9, weight: .semibold))
                                .rotationEffect(.degrees(collapsed ? 0 : 90))
                                .foregroundStyle(Color.difText3)
                                .frame(maxWidth: .infinity, maxHeight: .infinity)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .help(collapsed ? L("Expand", "展开") : L("Collapse", "折叠"))
                    } else {
                        Color.clear
                    }
                }
                .frame(width: UI.s(12))
                .padding(.leading, CGFloat(depth) * UI.s(14) - 3)
                .padding(.trailing, -5)
            }
            if project.worktreeOf != nil {
                // A work tree of the repository above, not a repository of its own: a quiet mark, no monogram.
                RoundedRectangle(cornerRadius: UI.s(24) * 0.28, style: .continuous)
                    .fill(Color.difChip)
                    .frame(width: UI.s(24), height: UI.s(24))
                    .overlay(Image(systemName: "square.on.square").font(.ui(size: 11, weight: .medium)).foregroundStyle(Color.difText2))
            } else {
                ProjectAvatar(name: project.name)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                    .font(.ui(size: 13, weight: .medium))
                    .foregroundStyle(Color.difText)
                    .lineLimit(1)
                BranchLabel(project: project)
            }
            Spacer(minLength: 4)
            if let target = project.url.sshTarget {
                // On another computer (#13).
                Image(systemName: "network")
                    .font(.ui(size: 10, weight: .medium))
                    .foregroundStyle(Color.difText3)
                    .help(L("On \(target.label), over SSH", "在 \(target.label) 上，通过 SSH"))
            }
            if store.terminals.hasSessions(project) {
                // A terminal is open here; orange once it rings for attention (an agent waiting on you).
                let waiting = store.terminals.needsAttention(project)
                Image(systemName: waiting ? "terminal.fill" : "terminal")
                    .font(.ui(size: 10, weight: .medium))
                    .foregroundStyle(waiting ? Color.orange : Color.difText3)
                    .help(waiting ? L("A terminal here wants attention", "这里有终端在等你") : L("Has open terminals", "有打开的终端"))
            }
            if project.errorMessage != nil {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.ui(size: 11))
                    .foregroundStyle(.orange)
                    .help(project.errorMessage ?? "")
            } else if changes > 0 {
                Text("\(changes)")
                    .font(.ui(size: 10.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(isSelected ? Color.difOnAccent : Color.difText2)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1.5)
                    .background(Capsule().fill(isSelected ? Color.difAccent : Color.difChip))
            }
        }
        .padding(.horizontal, 8)
        .frame(maxHeight: .infinity)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(isSelected ? Color.difSelection : (hovering ? Color.difHover : Color.clear))
        )
        .contentShape(Rectangle())
        .onTapGesture { store.select(project) }
        .onHover { hovering = $0 }
        .help(collapsed && changes > project.changedFiles.count
              ? project.url.displayPath + "\n" + L("\(changes - project.changedFiles.count) changes folded away under it",
                                                    "折叠起来的项目里有 \(changes - project.changedFiles.count) 处改动")
              : (project.worktreeOf != nil ? L("Work tree", "工作树") + " · " + project.url.displayPath : project.url.displayPath))
        .contextMenu {
            if AppEnvironment.canOpenEditors && !project.isRemote {
                Button(store.openProjectInEditorTitle) { store.openProjectInEditor(project) }
            }
            if !project.isRemote {
                Button(L("Reveal in Finder", "在 Finder 中显示")) { NSWorkspace.shared.activateFileViewerSelecting([project.url]) }
            }
            Button(L("Copy Path", "复制路径")) {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(project.url.displayPath, forType: .string)
            }
            Button(L("Refresh", "刷新")) { store.refreshAndDiscover(project) }
            Divider()
            if hasChildren {
                Button(collapsed ? L("Expand", "展开") : L("Collapse", "折叠")) { store.toggleCollapsed(project) }
            }
            // A work tree git lists follows git: nothing to order or to remove here.
            if !project.isDerived {
                Button(L("Move Up", "上移")) { store.move(project, by: -1) }.disabled(!store.canMove(project, by: -1))
                Button(L("Move Down", "下移")) { store.move(project, by: 1) }.disabled(!store.canMove(project, by: 1))
                Divider()
            }
            if !project.isDerived {
                Button(L("Remove from \(appName)", "从 \(appName) 中移除"), role: .destructive) { store.remove(project) }
            }
        }
    }
}

/// A coloured monogram so projects are recognisable at a glance.
struct ProjectAvatar: View {
    var name: String
    var size: CGFloat = 24

    private static let gradients: [(UInt32, UInt32)] = [
        (0x5B8DEF, 0x3A5FD9), (0x34C8A0, 0x1E9E84), (0xF2994A, 0xE5683B), (0xB57BEE, 0x8B55D6),
        (0xEF6F8E, 0xD9456E), (0x4FC3E8, 0x2D95D1), (0xE6B93D, 0xD9952A), (0x7ED06F, 0x4DAE4E),
    ]

    var body: some View {
        // A stable hash: `hashValue` is reseeded on every launch, which would reshuffle the colours.
        let seed = name.utf8.reduce(5381) { ($0 &* 33) &+ Int($1) }
        let pair = Self.gradients[abs(seed) % Self.gradients.count]
        RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
            .fill(LinearGradient(colors: [Color(NSColor(hex: pair.0)), Color(NSColor(hex: pair.1))],
                                 startPoint: .topLeading, endPoint: .bottomTrailing))
            .frame(width: UI.s(size), height: UI.s(size))
            .overlay(
                Text(String(name.first ?? "?").uppercased())
                    .font(.ui(size: size * 0.5, weight: .bold, design: .rounded))
                    .foregroundStyle(.white)
            )
    }
}

private struct SidebarFooter: View {
    @Environment(AppStore.self) private var store

    var body: some View {
        HStack(spacing: 2) {
            // The whole point of Dif is being light; keep the number honest and visible.
            HStack(spacing: 4) {
                Image(systemName: "bolt.fill").font(.ui(size: 9))
                Text(String(format: "%.0f MB", store.memoryMB)).font(.ui(size: 11, weight: .medium, design: .rounded))
            }
            .foregroundStyle(Color.difText3)
            .help(L("Memory used by \(appName) right now", "\(appName) 当前占用的内存"))
            Spacer()
            IconButton(symbol: "keyboard", help: L("Keymap Reference (⌘/)", "快捷键一览 (⌘/)"), size: 12) { store.present(.keymap) }
            IconButton(symbol: "gearshape", help: L("Settings (⌘,)", "设置 (⌘,)"), size: 12) { store.present(.settings) }
        }
        .padding(.leading, 14)
        .padding(.trailing, 8)
        .frame(height: UI.s(34))
    }
}

/// Shown when there are no projects yet.
struct WelcomeView: View {
    @Environment(AppStore.self) private var store

    var body: some View {
        VStack(spacing: 18) {
            // The app's own icon; its tile fills about 80% of the image (Apple's grid), so it shows at about 54 pt.
            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .interpolation(.high)
                .frame(width: UI.s(68), height: UI.s(68))
            VStack(spacing: 6) {
                Text(L("Welcome to \(appName)", "欢迎使用 \(appName)"))
                    .font(.ui(size: 22, weight: .semibold))
                    .foregroundStyle(Color.difText)
                Text(L("A featherweight viewer for Git changes.", "一个极轻量的 Git 变更查看器。"))
                    .font(.ui(size: 13))
                    .foregroundStyle(Color.difText2)
            }
            Button {
                store.presentAddProject()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "plus")
                    Text(L("Add a Git Repository", "添加 Git 仓库"))
                    KeyCaps(shortcut: "⌘N")
                }
                .font(.ui(size: 13, weight: .medium))
                .padding(.horizontal, 16)
                .padding(.vertical, 9)
                .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.difSelection))
                .foregroundStyle(Color.difText)
            }
            .buttonStyle(.plain)
            Text(L("…or drop folders anywhere in this window", "…或者把文件夹拖进这个窗口"))
                .font(.ui(size: 12))
                .foregroundStyle(Color.difText3)
            if !AppEnvironment.isAppStore {
                Button(L("Add a repository on another computer, over SSH…", "添加另一台电脑上的仓库（通过 SSH）…")) { store.presentAddSSHProject() }
                    .buttonStyle(.link)
                    .font(.ui(size: 12))
            }
            if FolderAccess.shared.isNeeded {
                // The sandbox asks once per folder chosen; the folder of all the repositories asks once for all of them.
                Text(L("Tip: choose the folder that holds all your repositories. \(appName) finds every one in it, and you grant access only once.",
                       "提示：直接选存放所有仓库的文件夹，\(appName) 会找出其中的每个仓库，只需授权一次。"))
                    .font(.ui(size: 12))
                    .foregroundStyle(Color.difText3)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 380)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(WindowDragArea())
    }
}
