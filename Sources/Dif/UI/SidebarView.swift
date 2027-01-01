import SwiftUI

/// Left column: the projects, and under them the file tree of the one that is selected.
struct SidebarView: View {
    @Environment(AppStore.self) private var store
    /// The projects' height when a drag of the divider under them began.
    @State private var dragStart: CGFloat?
    /// The projects' list with the keyboard (#132): arrows, Return, and typing to search.
    @State private var projectsFocus = ListFocus()
    /// Bumped to bring the selected project into sight in the list, once a search ends.
    @State private var revealToken = 0
    /// A top-level project or group being dragged in the list (#64), once it has moved.
    @State private var drag: ListDrag?
    /// The press being dragged did not start on a top-level row: it moves nothing.
    @State private var ignoringDrag = false
    /// Where the list's content is scrolled to, and its scroll view: read during a drag, without drawing again.
    @State private var listScroll = ListScroll()

    var body: some View {
        GeometryReader { proxy in
            VStack(spacing: 0) {
                // Clear space for the traffic lights; still draggable. The layout button comes here when the sidebar is
                // the top right part (#43). Below the projects' tabs (#64) only that button needs the row.
                let tabs = store.usesTabs, oneTab = store.hasProjectTabs
                if !tabs || store.hostsSwitches(.sidebar) {
                    WindowDragArea()
                        .frame(height: store.titlebarHeight)
                        .overlay(alignment: .trailing) {
                            if store.hostsSwitches(.sidebar) {
                                LayoutSwitches()
                                    .padding(.leading, store.isFullScreen || tabs ? 8 : store.trafficLightsRoom)
                                    .padding(.trailing, 8)
                            }
                        }
                }

                if !oneTab {
                    HStack {
                        SectionLabel(text: L("Projects", "项目"))
                        Spacer()
                        HStack(spacing: 1) {
                            // Only once something can fold (#132): a plain list looks as it always did.
                            if store.hasFoldingProjects {
                                IconButton(symbol: "arrow.up.and.line.horizontal.and.arrow.down", help: L("Expand All", "全部展开"),
                                           size: 11, isEnabled: store.canExpandAllProjects) { store.expandAllProjects() }
                                IconButton(symbol: "arrow.down.and.line.horizontal.and.arrow.up", help: L("Collapse All", "全部折叠"),
                                           size: 11, isEnabled: store.canCollapseAllProjects) { store.collapseAllProjects() }
                            }
                            IconButton(symbol: "magnifyingglass", help: L("Search Projects", "搜索项目"), isActive: store.projectSearch != nil, size: 11.5) {
                                if store.projectSearch == nil {
                                    store.projectSearchFromList = false
                                    store.projectSearch = ""
                                } else {
                                    endSearch(refocus: false)
                                }
                            }
                            IconButton(symbol: "plus", help: AddProjectMenu.help, size: 12) {
                                store.presentAddProject()
                            }
                            .contextMenu {
                                AddProjectMenu()
                            }
                        }
                    }
                    .padding(.leading, 16)
                    .padding(.trailing, 8)
                    .padding(.bottom, 4)

                    if store.projectSearch != nil {
                        searchField
                    }
                }

                if oneTab {
                    // What is in the tab on screen, then the file tree unless that is a tab of the list (#167).
                    if let key = store.activeTab {
                        GeometryReader { middle in
                            let project = store.currentProject.flatMap { $0.needsAccess || store.gitMissing || store.settings.treeInList ? nil : $0 }
                            let height = Self.tabProjectsHeight(count: store.tabLines(key).count, room: middle.size.height,
                                                                tree: project != nil)
                            VStack(spacing: 0) {
                                projects(tab: key).frame(height: height).padding(.top, 6)
                                if let project {
                                    Rectangle().fill(Color.difHairline).frame(height: 1)
                                    FileTreePanel(project: project)
                                        .id(project.id)
                                        .clipped()
                                } else {
                                    Spacer(minLength: 0)
                                }
                            }
                        }
                    } else {
                        Spacer(minLength: 0)
                    }
                } else if let project = store.currentProject, !project.needsAccess, !store.gitMissing, !store.settings.treeInList {
                    GeometryReader { middle in
                        // The projects take the room they need, up to about a third; once the divider has been
                        // dragged, exactly that much, blank space and all. The tree keeps at least its bar.
                        let size = listSize
                        let height = Self.projectsHeight(count: size.rows, extra: size.extra, available: proxy.size.height,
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
                ForEach(store.clones) { CloneRow(job: $0) }
                SidebarFooter()
            }
        }
        // Opaque, like the other panels. The system's translucent sidebar material let a bright wallpaper or
        // window behind show through, and the text, coloured for a dark panel, faded into it.
        .background(Color.difSidebar)
    }

    /// The rows the list shows when nothing is searched for, and the room the divider takes: what its height follows.
    /// Not the divider a drag shows at the end while nothing is set aside: the list keeps its height meanwhile.
    private var listSize: (rows: Int, extra: CGFloat) {
        let parts = store.projectSections(store.projectLines)
        let rows = parts.kept.count + (store.setAsideFolded ? 0 : parts.aside.count)
        return (rows, parts.aside.isEmpty ? 0 : Self.dividerHeight + Self.rowSpacing)
    }

    private var projects: some View { projects(tab: nil) }

    /// The projects' list: all of them, or with the projects as tabs (#64) only those in the tab `tab` (its key), which
    /// neither searches, nor shows the divider, nor drags.
    private func projects(tab: String?) -> some View {
        let all = tab.map(store.tabLines) ?? store.projectLines
        let query = tab == nil ? store.projectSearchQuery : ""
        let searching = !query.isEmpty
        let found = query.isEmpty ? [] : store.projectMatches(query)
        let lines = query.isEmpty ? all : store.projectLines(matching: found)
        // Room for the arrows only when something can be folded, so a plain list looks as it always did.
        let nested = all.contains { line in
            if case .project(let row) = line { return row.hasChildren || row.depth > 0 }
            return true
        }
        // What the lines' places are in, held for the rows: SwiftUI can draw a row once more as its list goes away, when the
        // store has fewer projects than that already (#159).
        let (everyProject, groups) = (store.projects, store.groups)
        let paths = everyProject.map(\.key)
        // The same for every row's menu (#180).
        let offers = store.groupOffers
        // SwiftUI builds menus as rows come into view, so share these bounds across every row, even during a search.
        let siblings = store.projectSiblingGroups
        let firstSiblings = Set(siblings.compactMap(\.first))
        let lastSiblings = Set(siblings.compactMap(\.last))
        // Below the divider, the less used (#64); it shows once something is there, or while a drag could put it there.
        // While searching nothing folds, and nothing is dragged.
        let parts = tab == nil ? store.projectSections(lines) : (kept: lines, aside: [])
        let asideCount = parts.aside.filter(ProjectTree.isTopLevel).count
        let folded = store.setAsideFolded && !searching
        var entries = parts.kept.map { ListEntry.line(ProjectLineItem(line: $0, store: store, groups: groups), aside: false) }
        if !parts.aside.isEmpty || drag != nil { entries.append(.divider) }
        if !folded { entries += parts.aside.map { ListEntry.line(ProjectLineItem(line: $0, store: store, groups: groups), aside: true) } }
        // The rows picked with ⌘ or ⇧ (#121), of those shown.
        let shown = entries.compactMap { entry -> String? in if case .line(let item, _) = entry { return store.lineKey(item.line) } else { return nil } }
        let picked = store.projectPicks.picked(in: shown)
        let layout = Self.listLayout(entries, folded: folded, firstAside: parts.aside.first.flatMap { store.blockRoots($0).first })
        let target = drag.map { drag in
            layout.drop(at: drag.pointer.y + listScroll.offset) { store.takes(drag.dragged, group: $0) }
        }
        // The group a drop goes in shows it: always, where its projects are not in the user's order; else where no line can.
        let lit = target.flatMap { $0.line == nil || !store.ordersProjectsByHand ? $0.group : nil }
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: Self.rowSpacing) {
                    ForEach(entries) { entry in
                        switch entry {
                        case .divider:
                            SetAsideDivider(count: asideCount, folded: folded, dropHere: target?.isOnDivider == true, canFold: !searching)
                                .frame(height: Self.dividerHeight)
                                .id(entry.id)
                        case .line(let item, _):
                            switch item.line {
                            case .group(let index, let members):
                                // While searching it folds for the search only (#132); it is there for the projects found in it.
                                GroupRow(folder: groups.keys[index], members: members, query: query,
                                         focusesList: tab == nil, shown: shown, picked: picked, offers: offers)
                                    .frame(height: Self.rowHeight)
                                    .overlay {
                                        if lit == index {
                                            RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.difAccent.opacity(0.12))
                                                .strokeBorder(Color.difAccent, lineWidth: 1.5)
                                                .allowsHitTesting(false)
                                        }
                                    }
                                    .opacity(query.isEmpty ? 1 : 0.5)
                                    .opacity(drag?.entryID == entry.id ? 0.45 : 1)
                                    .id(item.id)
                            case .project(let row):
                                let project = everyProject[row.index]
                                // While searching the arrows fold for the search only (#132); a project shown only because
                                // one found is inside it is dimmed, and what was found is marked in the names.
                                ProjectRow(project: project, isSelected: project.id == store.selectedProjectID && store.groupInView == nil,
                                           depth: row.depth, hasChildren: row.hasChildren, nested: nested, query: query,
                                           focusesList: tab == nil,
                                           parent: row.parent.map { everyProject[$0] },
                                           groupFolder: row.parent == nil ? groups.key(of: paths[row.index]) : nil,
                                           canMoveUp: store.ordersProjectsByHand && !firstSiblings.contains(row.index),
                                           canMoveDown: store.ordersProjectsByHand && !lastSiblings.contains(row.index),
                                           shown: shown, picked: picked, offers: offers)
                                    .frame(height: Self.rowHeight)
                                    .opacity(query.isEmpty || found.contains(row.index) ? 1 : 0.5)
                                    .opacity(drag?.entryID == entry.id ? 0.45 : 1)
                                    .id(item.id)
                            }
                        }
                    }
                }
                .overlay(alignment: .topLeading) {
                    // Where a drop would go; one step in for a place in a group (#180).
                    if let target, let y = target.line, store.ordersProjectsByHand {
                        RoundedRectangle(cornerRadius: 1)
                            .fill(Color.difAccent)
                            .frame(height: 2)
                            .padding(.leading, target.group == nil ? 2 : UI.s(22))
                            .padding(.trailing, 2)
                            .offset(y: max(0, y - 1))
                            .allowsHitTesting(false)
                    }
                }
                .background(alignment: .topLeading) {
                    ScrollProbeView { listScroll.probe = $0 }.frame(width: 1, height: 1)
                }
                // A row pulled along moves it, but for one under a project: up or down among the others, into a group or out
                // of one (#180), and across the divider.
                .simultaneousGesture(DragGesture(minimumDistance: 5, coordinateSpace: .named(Self.listSpace))
                    .onChanged { value in dragChanged(value, entries: entries, layout: layout, searching: searching || tab != nil) }
                    .onEnded { _ in dragEnded(layout: layout) })
                .padding(.horizontal, 8)
                .padding(.bottom, Self.bottomPadding)
            }
            .coordinateSpace(name: Self.listSpace)
            .background {
                // The keyboard, once a row is clicked (#132): Up and Down, Return, and typing to search.
                if tab == nil {
                    KeyCatcher(focus: projectsFocus, focusToken: store.projectsFocusToken, name: KeyboardListName.projects,
                               onKey: { store.handleProjectsKey($0) }, onFocusChange: { _ in })
                }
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

    /// Each entry's place in the list, top to bottom, for working out where a drop goes.
    private static func listLayout(_ entries: [ListEntry], folded: Bool, firstAside: UUID?) -> ProjectDrop.Rows {
        var layout = ProjectDrop.Rows(height: rowHeight, spacing: rowSpacing, folded: folded, firstAside: firstAside)
        var y: CGFloat = 0
        for entry in entries {
            switch entry {
            case .divider:
                layout.divider = y
                y += dividerHeight + rowSpacing
            case .line(let item, let aside):
                layout.slots.append(.init(top: y, aside: aside, spot: item.spot))
                y += rowHeight + rowSpacing
            }
        }
        layout.end = y
        return layout
    }

    private func dragChanged(_ value: DragGesture.Value, entries: [ListEntry], layout: ProjectDrop.Rows, searching: Bool) {
        if drag == nil {
            guard !ignoringDrag else { return }
            // Not a row under a project, and not while searching.
            let y = value.startLocation.y + listScroll.offset
            var top: CGFloat = 0
            var pressed: ListEntry?
            for entry in entries {
                let height = entry.id == ListEntry.divider.id ? Self.dividerHeight : Self.rowHeight
                if y >= top && y < top + height { pressed = entry }
                top += height + Self.rowSpacing
            }
            guard !searching, let pressed, case .line(let item, _) = pressed, let dragged = item.dragged else {
                ignoringDrag = true
                return
            }
            drag = ListDrag(entryID: pressed.id, dragged: dragged, pointer: value.location)
            startAutoScroll()
        }
        drag?.pointer = value.location
    }

    private func dragEnded(layout: ProjectDrop.Rows) {
        ignoringDrag = false
        listScroll.timer?.invalidate()
        listScroll.timer = nil
        guard let drag else { return }
        self.drag = nil
        store.drop(drag.dragged, at: layout.drop(at: drag.pointer.y + listScroll.offset) { store.takes(drag.dragged, group: $0) })
    }

    /// Near the list's top or bottom edge during a drag, the list scrolls along.
    private func startAutoScroll() {
        listScroll.timer?.invalidate()
        listScroll.timer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60, repeats: true) { _ in
            MainActor.assumeIsolated {
                guard let pointer = drag?.pointer, let scrollView = listScroll.scrollView,
                      let document = scrollView.documentView else { return }
                let edge = UI.s(24)
                let clip = scrollView.contentView
                let step: CGFloat = pointer.y < edge ? -UI.s(8) : (pointer.y > clip.bounds.height - edge ? UI.s(8) : 0)
                guard step != 0 else { return }
                let most = max(0, document.frame.height - clip.bounds.height)
                var origin = clip.bounds.origin
                // SwiftUI's document view is flipped: y grows downwards, as the list does.
                let delta = document.isFlipped ? step : -step
                origin.y = min(max(origin.y + delta, 0), most)
                guard origin.y != clip.bounds.origin.y else { return }
                clip.scroll(to: origin)
                scrollView.reflectScrolledClipView(clip)
                // Where the drop goes changes with the list under the pointer.
                drag?.tick += 1
            }
        }
    }

    /// The search over the projects: by name, and for a repository inside another by its path from there. Up and
    /// Down select the projects found in turn, Return picks one and ends the search, Escape ends it.
    private var searchField: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.ui(size: 11, weight: .medium))
                .foregroundStyle(Color.difText3)
            SearchField(text: Binding(get: { store.projectSearch ?? "" }, set: { store.projectSearch = $0 }),
                        placeholder: L("Search projects", "搜索项目"),
                        font: .systemFont(ofSize: 12 * UI.scale), focusToken: store.projectSearchFocusToken,
                        takeKey: {
                            // The key typed in the list that opened the search (#132), for the field to type.
                            defer { store.projectSearchKey = nil }
                            return store.projectSearchKey
                        },
                        onMove: { step($0) }, onSubmit: { pick() }, onCancel: { endSearch(refocus: true) })
                .frame(height: UI.s(18))
            if store.projectSearch?.isEmpty == false {
                Button { store.projectSearch = "" } label: {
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

    /// The projects the search finds, in the order the list shows them; not those folded away during it (#132).
    private var foundProjects: [Project] {
        let query = store.projectSearchQuery
        guard !query.isEmpty else { return [] }
        let matches = store.projectMatches(query)
        return store.projectLines(matching: matches).compactMap { line -> Project? in
            guard case .project(let row) = line, matches.contains(row.index) else { return nil }
            return store.projects[row.index]
        }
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
        // On to the project's changes, wherever the search was opened from.
        store.projectSearchFromList = false
        endSearch(refocus: true)
    }

    /// Closes the search field, and brings the selected project into sight in the whole list. `refocus`: the
    /// keyboard was in the field, and goes back to the projects if typing there opened the search (#132), else to the
    /// list of changes.
    private func endSearch(refocus: Bool) {
        let fromList = store.projectSearchFromList
        store.projectSearch = nil
        store.projectSearchFromList = false
        revealToken += 1
        guard refocus else { return }
        if fromList { store.focusProjects() } else if store.listVisible { store.focusList() }
    }

    /// With the projects as tabs (#64): the tab's projects take the room they need, up to about a third of the column,
    /// and scroll past that; the tree keeps at least its bar. Without the tree they may take it all.
    static func tabProjectsHeight(count: Int, room: CGFloat, tree: Bool) -> CGFloat {
        let step = rowHeight + rowSpacing
        let all = CGFloat(max(count, 1)) * step - rowSpacing + bottomPadding
        let limit = tree ? max(step * 1.5, min(step * 6.5, room * 0.34)) : room - 7
        let height = all <= limit ? all : ((limit / step - 0.5).rounded(.down) + 0.5) * step
        return max(0, min(height, room - 7 - (tree ? treeMinimum : 0)))
    }

    static var rowHeight: CGFloat { UI.s(40) }
    /// The divider above the less used projects (#64).
    static var dividerHeight: CGFloat { UI.s(26) }
    static let rowSpacing: CGFloat = 2
    private static let listSpace = "projectList"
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
    static func projectsHeight(count: Int, extra: CGFloat = 0, available: CGFloat, chosen: Double? = nil,
                               room: CGFloat = .infinity) -> CGFloat {
        let step = rowHeight + rowSpacing
        let all = CGFloat(max(1, count)) * step - rowSpacing + bottomPadding + extra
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
        let action = store.tip(L("Branches and commit graph", "分支与提交树"), "git.graph")
        return [tracking, action].compactMap { $0 }.joined(separator: "\n")
    }

    private func remember(_ value: CGRect) {
        frame = value
        store.branchLabelFrames[project.id] = value
    }
}

/// A line of the projects' list, known by its project (or its group) whatever its place.
private struct ProjectLineItem: Identifiable {
    let line: ProjectTree.Line
    let id: String
    /// What the line is to a drop.
    let spot: ProjectDrop.Spot
    /// What a drag of it moves; nil for one under a project, which goes where that one is.
    let dragged: AppStore.DraggedProject?

    @MainActor init(line: ProjectTree.Line, store: AppStore, groups: ProjectTree.Groups) {
        self.line = line
        switch line {
        case .group(let index, let members):
            id = "group:" + groups.keys[index]
            let roots = members.map { store.projects[$0].id }
            spot = roots.first.map { .group(index, first: $0) } ?? .under
            dragged = AppStore.DraggedProject(roots: roots, key: groups.keys[index], isGroup: true)
        case .project(let row):
            let project = store.projects[row.index]
            id = project.id.uuidString
            guard row.parent == nil else {
                (spot, dragged) = (.under, nil)
                return
            }
            spot = .project(project.id, group: groups.of(project.key))
            dragged = AppStore.DraggedProject(roots: [project.id], key: project.key, isGroup: false)
        }
    }
}

/// An entry of the projects' list: a line (below the divider or not), or the divider (#64).
private enum ListEntry: Identifiable {
    case line(ProjectLineItem, aside: Bool)
    case divider

    var id: String {
        switch self {
        case .line(let item, _): return item.id
        case .divider: return "set-aside-divider"
        }
    }
}

/// A project or a group dragged in the list (#64).
private struct ListDrag {
    /// The entry dragged, dimmed meanwhile.
    var entryID: String
    var dragged: AppStore.DraggedProject
    /// The pointer, in the list's visible part.
    var pointer: CGPoint
    /// Bumped as the list scrolls along under a still pointer.
    var tick = 0
}

/// What a drag in the projects' list reads as it goes, without making the list draw again.
@MainActor
private final class ListScroll {
    /// A view in the list's content, to find the scroll view it is in when needed.
    weak var probe: NSView?
    var timer: Timer?

    var scrollView: NSScrollView? { probe?.enclosingScrollView }

    /// How far the list is scrolled. SwiftUI's geometry does not follow a scroll on this macOS; the clip view does.
    var offset: CGFloat { max(0, scrollView?.contentView.bounds.origin.y ?? 0) }
}

/// A view put in the list's content, handed over so that the scroll view around it can be found.
private struct ScrollProbeView: NSViewRepresentable {
    let made: (NSView) -> Void

    func makeNSView(context: Context) -> ProbeView {
        let view = ProbeView()
        made(view)
        return view
    }

    func updateNSView(_ view: ProbeView, context: Context) {}

    final class ProbeView: NSView {
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
}

/// The divider above the less used projects (#64): a click folds them away or shows them; projects are dragged across
/// it to move them in or out.
private struct SetAsideDivider: View {
    /// The blocks below it.
    let count: Int
    let folded: Bool
    /// A drop now would go below it.
    let dropHere: Bool
    let canFold: Bool
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    var body: some View {
        let changes = folded ? store.setAsideChanges : 0
        HStack(spacing: 0) {
            Image(systemName: "chevron.right")
                .font(.ui(size: 9, weight: .semibold))
                .rotationEffect(.degrees(folded ? 0 : 90))
                .foregroundStyle(hovering ? Color.difText : Color.difText3)
                .frame(width: UI.s(12))
                .opacity(count > 0 ? 1 : 0)
            Text(count > 0 ? L("Less Used · \(count)", "不常用 · \(count)") : L("Drop here to set it aside as less used", "拖到这里，放进不常用"))
                .font(.ui(size: 11, weight: .medium))
                .foregroundStyle(dropHere ? Color.difAccent : Color.difText2)
                .lineLimit(1)
                .padding(.leading, UI.s(4))
                .layoutPriority(1)
            Rectangle()
                .fill(Color.difHairline)
                .frame(height: 1)
                .padding(.leading, 8)
            if changes > 0 {
                Text("\(changes)")
                    .font(.ui(size: 10.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(Color.difText2)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1.5)
                    .background(Capsule().fill(Color.difChip))
                    .padding(.leading, 6)
                    .help(L("Changes in the less used projects", "不常用项目里的改动"))
            }
        }
        .padding(.leading, 5)
        .padding(.trailing, 8)
        .frame(maxHeight: .infinity)
        .background(RoundedRectangle(cornerRadius: 6, style: .continuous)
            .fill(dropHere ? Color.difAccent.opacity(0.16) : (hovering && count > 0 ? Color.difHover : Color.clear)))
        .contentShape(Rectangle())
        .onTapGesture { if canFold && count > 0 { store.toggleSetAsideFolded() } }
        .onHover { hovering = $0 }
        .help(count == 0 ? "" : folded
              ? L("Show the less used projects · drag projects across the line to move them", "展开不常用的项目 · 把项目拖过这条线即可移进移出")
              : L("Fold the less used projects away · drag projects across the line to move them", "收起不常用的项目 · 把项目拖过这条线即可移进移出"))
        .contextMenu {
            if count > 0 {
                Button(folded ? L("Expand", "展开") : L("Collapse", "收起")) { store.toggleSetAsideFolded() }
                Button(L("Move All Out of Less Used", "全部移出不常用")) { store.bringAllBack() }
            }
        }
    }
}

/// A plain folder the user added, with its repositories under it (#32), or a group of the user's own (#180): it folds them
/// away, and counts their changes.
private struct GroupRow: View {
    let folder: String
    let members: [Int]
    /// What the projects are searched for (#132), to mark in the name; empty when nothing is.
    var query = ""
    /// A click gives the projects' list the keyboard (#132): not in a tab's list, which has none.
    var focusesList = false
    /// Every row of the list (their keys), and those picked together (#121).
    var shown: [String] = []
    var picked: Set<String> = []
    var offers = AppStore.GroupOffers()
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    var body: some View {
        let collapsed = store.isProjectCollapsed(folder)
        let inside = store.projects(inGroup: members)
        let changes = inside.reduce(0) { $0 + $1.listedFiles.count }
        let repositories = inside.filter { $0.worktreeOf == nil }.count
        let isSelected = store.groupInView == folder
        HStack(spacing: 9) {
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
            .frame(width: UI.s(12))
            .padding(.leading, -3)
            .padding(.trailing, -5)
            RoundedRectangle(cornerRadius: UI.s(24) * 0.28, style: .continuous)
                .fill(Color.difChip)
                .frame(width: UI.s(24), height: UI.s(24))
                .overlay(Image(systemName: collapsed ? "folder.fill" : "folder").font(.ui(size: 11, weight: .medium)).foregroundStyle(Color.difText2))
            VStack(alignment: .leading, spacing: 1) {
                Text(ProjectSearchHighlight.text(store.groupName(folder), query: query))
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
            .fill((picked.isEmpty ? isSelected : picked.contains(folder)) ? Color.difSelection : (hovering ? Color.difHover : Color.clear)))
        .contentShape(Rectangle())
        // A click shows the changes of all its repositories; the arrow folds them away in the list.
        .onTapGesture {
            store.clickProjectRow(folder, shown: shown)
            if focusesList { store.focusProjects() }
        }
        .onHover { hovering = $0 }
        .help(store.groupTip(folder))
        .contextMenu {
            if picked.contains(folder), !store.removableProjects(picked).isEmpty {
                PickedMenuItems(picked: picked, offers: offers)
            } else {
                menu(collapsed: collapsed)
            }
        }
    }

    /// A group's right-click.
    @ViewBuilder private func menu(collapsed: Bool) -> some View {
        Button(L("Show Changes of All Repositories", "查看所有仓库的改动")) { store.selectGroup(folder) }
        Button(collapsed ? L("Expand", "展开") : L("Collapse", "折叠")) { store.toggleCollapsed(group: folder) }
        // One of the user's own (#180) has no folder to show or to open a terminal in.
        let own = ProjectTree.isOwnGroup(folder)
        if !own { GroupFolderItems(folder: folder) }
        Button(L("Refresh", "刷新")) { store.refreshAndDiscover(group: folder) }
        Button(L("Rename…", "重命名…")) { store.askGroupName(folder) }
        if AppEnvironment.hasTerminal, !own {
            Divider()
            Button(L("Open Terminal Here", "在这里打开终端")) { store.openTerminal(inGroup: folder) }
        }
        Divider()
        setAsideButton(store: store, key: folder)
        Button(L("Ungroup", "取消分组")) { store.ungroup(folder) }
        Button(L("Remove from \(appName)…", "从 \(appName) 中移除…"), role: .destructive) { store.removeGroup(folder, members: members) }
    }
}

/// Where the folder of a group is, in its right-click menus.
struct GroupFolderItems: View {
    let folder: String

    var body: some View {
        Button(L("Reveal in Finder", "在 Finder 中显示")) { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder)]) }
        Button(L("Copy Path", "复制路径")) {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(folder, forType: .string)
        }
    }
}

/// Into a group, a new one, or out of theirs (#180), in the right-click menus of projects.
struct GroupMenuItems: View {
    let menu: AppStore.GroupMenu
    @Environment(AppStore.self) private var store

    var body: some View {
        if menu.choices.isEmpty {
            Button(L("Move to New Group…", "移到新分组…")) { store.askNewGroup(menu.projects) }
        } else {
            Menu(L("Move to Group", "移到分组")) {
                ForEach(menu.choices) { choice in
                    Toggle(choice.name, isOn: Binding(get: { menu.current == choice.id }, set: { _ in store.moveToGroup(menu.projects, choice.id) }))
                }
                Divider()
                Button(L("New Group…", "新分组…")) { store.askNewGroup(menu.projects) }
                if menu.canLeave { Button(L("Take Out of Group", "移出分组")) { store.takeOutOfGroups(menu.projects) } }
            }
        }
    }
}

/// All a right-click inside several picked rows offers (#121).
private struct PickedMenuItems: View {
    let picked: Set<String>
    let offers: AppStore.GroupOffers
    @Environment(AppStore.self) private var store

    var body: some View {
        let projects = store.removableProjects(picked), count = projects.count
        if let menu = offers.menu(for: projects.map(\.id)) {
            GroupMenuItems(menu: menu)
            Divider()
        }
        Button(count == 1 ? L("Remove 1 Project from \(appName)…", "从 \(appName) 中移除 1 个项目…")
               : L("Remove \(count) Projects from \(appName)…", "从 \(appName) 中移除 \(count) 个项目…"), role: .destructive) {
            store.removePickedProjects(picked)
        }
    }
}

/// Pull, Push and Fetch in a project's right-click menu (#130), for that project's current branch: it need not be
/// the one shown. Pull and Push want a branch (they say themselves when there is no remote); neither runs in a
/// repository waiting for access. Both dialogs can go to another branch than the one it follows (#143).
struct ProjectRemoteItems: View {
    let project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        let status = project.status
        let blocked = project.needsAccess
        Button(L("Update Project (Pull)…", "更新项目 (拉取)…")) { store.askToPull(in: project) }
            .disabled(blocked || status.branch == nil || status.operation != nil)
        Button(L("Push…", "推送…")) { store.push(in: project) }
            .disabled(blocked || status.branch == nil)
        Button(L("Fetch", "获取远程更新")) { store.fetch(in: project) }
            .disabled(blocked)
    }
}

/// A project's menu item out of the folder it is narrowed to.
struct WholeRepositoryItem: View {
    @Environment(AppStore.self) private var store
    let project: Project

    var body: some View {
        if project.onlyFolder != nil {
            Button(L("Show Whole Repository", "显示整个仓库")) { store.showWholeRepository(project) }
        }
    }
}

/// A project's menu items for its icon in DiffCode (#183).
struct ProjectIconItems: View {
    @Environment(AppStore.self) private var store
    let project: Project

    var body: some View {
        Button(L("Change Icon…", "更换图标…")) { store.askProjectIcon(project) }
        if project.hasOwnIcon {
            Button(L("Restore Default Icon", "恢复默认图标")) { store.restoreIcon(of: project) }
        }
    }
}

/// A project's name with what the search found in it marked (#132), as the file tree marks its matches.
@MainActor
enum ProjectSearchHighlight {
    static func text(_ name: String, query: String, size: CGFloat = 13) -> AttributedString {
        var result = AttributedString(name)
        guard !query.isEmpty else { return result }
        for range in ProjectTree.matchRanges(in: name, query: query) {
            guard let lower = AttributedString.Index(range.lowerBound, within: result),
                  let upper = AttributedString.Index(range.upperBound, within: result) else { continue }
            result[lower..<upper][Attr.Foreground.self] = Color.difAccent
            result[lower..<upper][Attr.Font.self] = .ui(size: size, weight: .bold)
        }
        return result
    }
}

/// Run Script ▸ in a project's right-click menu (#121): its own scripts, those of every project (#136), and the window
/// that edits them.
struct RunScriptMenu: View {
    let project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        if store.canRunScripts(in: project) {
            Menu(L("Run Script", "运行脚本")) {
                ForEach([ScriptScope.thisProject, .everyProject], id: \.self) { scope in
                    let scripts = store.scripts(scope, of: project)
                    ForEach(Array(scripts.enumerated()), id: \.offset) { _, script in
                        Button(script.name) { store.runScript(script, in: project) }
                    }
                    if !scripts.isEmpty { Divider() }
                }
                Button(L("Edit Scripts…", "编辑脚本…")) { store.editScripts(of: project) }
            }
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
    /// What the projects are searched for (#132), to mark in the name; empty when nothing is.
    var query = ""
    /// A click gives the projects' list the keyboard (#132): not in a tab's list, which has none.
    var focusesList = false
    var parent: Project?
    /// The group's key, for a project at the top of a group.
    var groupFolder: String?
    let canMoveUp: Bool
    let canMoveDown: Bool
    /// Every row of the list (their keys), and those picked together (#121).
    var shown: [String] = []
    var picked: Set<String> = []
    var offers = AppStore.GroupOffers()
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    /// Under its parent a repository goes by its path from there ("services/core"), and so it does in a group; a
    /// work tree by its folder's name, wherever that folder is. A name given in DiffCode (#127) wins over both.
    private var title: String {
        guard project.displayName == nil, project.worktreeOf == nil, let above = parent?.key ?? groupFolder,
              project.key.hasPrefix(above + "/") else { return project.name }
        return String(project.key.dropFirst(above.count + 1))
    }

    var body: some View {
        let collapsed = store.isProjectCollapsed(project.key)
        let hidden = store.hiddenChanges(under: project)
        let changes = project.listedFiles.count + hidden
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
            ProjectMark(project: project)
            VStack(alignment: .leading, spacing: 1) {
                if let folder = project.onlyFolder {
                    // The folder that is all it shows, where there is room for some of it.
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            name.fixedSize()
                            Text(folder)
                                .font(.ui(size: 11))
                                .foregroundStyle(Color.difText3)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .frame(minWidth: UI.s(28), idealWidth: UI.s(28), maxWidth: .infinity, alignment: .leading)
                        }
                        name
                    }
                } else {
                    name
                }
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
                .fill((picked.isEmpty ? isSelected : picked.contains(project.key)) ? Color.difSelection : (hovering ? Color.difHover : Color.clear))
        )
        .contentShape(Rectangle())
        .onTapGesture {
            store.clickProjectRow(project.key, shown: shown)
            if focusesList { store.focusProjects() }
        }
        .onHover { hovering = $0 }
        .help(tip(hidden: hidden))
        .contextMenu {
            if picked.contains(project.key), !store.removableProjects(picked).isEmpty {
                PickedMenuItems(picked: picked, offers: offers)
            } else {
                menu(collapsed: collapsed)
            }
        }
    }

    private var name: some View {
        Text(ProjectSearchHighlight.text(title, query: query))
            .font(.ui(size: 13, weight: .medium))
            .foregroundStyle(Color.difText)
            .lineLimit(1)
    }

    /// Where it is, the folder that is all it shows, and the changes folded away under it.
    private func tip(hidden: Int) -> String {
        var lines = [project.worktreeOf != nil ? L("Worktree", "Worktree") + " · " + project.url.displayPath : project.url.displayPath]
        if let folder = project.onlyFolder { lines.append(L("Only \(folder)", "只看 \(folder)")) }
        if hidden > 0 { lines.append(L("\(hidden) changes folded away under it", "折叠起来的项目里有 \(hidden) 处改动")) }
        return lines.joined(separator: "\n")
    }

    /// A project's right-click.
    @ViewBuilder private func menu(collapsed: Bool) -> some View {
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
        WholeRepositoryItem(project: project)
        // Its name in DiffCode only (#127): the folder keeps its own.
        Button(L("Rename…", "重命名…")) { store.askProjectName(project) }
        ProjectIconItems(project: project)
        Divider()
        ProjectRemoteItems(project: project)
        if AppEnvironment.hasTerminal && !project.needsAccess {
            Divider()
            Button(L("Open Terminal Here", "在这里打开终端")) { store.openTerminal(in: project) }
            RunScriptMenu(project: project)
        }
        // Worktrees of a repository on this Mac (#104).
        if !project.isRemote && !project.needsAccess {
            Divider()
            Button(L("New Worktree…", "新建 worktree…")) { store.newWorktree(from: project) }
            if project.worktreeOf != nil {
                Button(L("Remove Worktree", "删除 worktree"), role: .destructive) { store.removeWorktree(project) }
            }
        }
        Divider()
        if hasChildren {
            Button(collapsed ? L("Expand", "展开") : L("Collapse", "折叠")) { store.toggleCollapsed(project) }
        }
        // A work tree git lists follows git: nothing to order or to remove here.
        if !project.isDerived {
            Button(L("Move Up", "上移")) { store.move(project, by: -1) }.disabled(!canMoveUp)
            Button(L("Move Down", "下移")) { store.move(project, by: 1) }.disabled(!canMoveDown)
            if let menu = offers.menu(for: [project.id]) { GroupMenuItems(menu: menu) }
            // A top-level project, not one in a group: the group is set aside as a whole.
            if depth == 0 { setAsideButton(store: store, key: project.key) }
            Divider()
        }
        if !project.isDerived {
            Button(L("Remove from \(appName)", "从 \(appName) 中移除"), role: .destructive) { store.remove(project) }
        }
    }
}

/// A top-level row's menu item that moves it below the divider among the less used (#64), or back above it.
@MainActor private func setAsideButton(store: AppStore, key: String) -> some View {
    let aside = store.isSetAside(key)
    return Button(aside ? L("Move Out of Less Used", "移出不常用") : L("Move to Less Used", "移到不常用")) { store.setAside(key, !aside) }
}

/// What stands for a project in a list: its icon or monogram, or for a work tree of a repository in the list, which is no
/// repository of its own, a quiet mark.
struct ProjectMark: View {
    var project: Project
    var size: CGFloat = 24

    var body: some View {
        Group {
            if project.showsWorktreeMark {
                RoundedRectangle(cornerRadius: UI.s(size) * 0.28, style: .continuous)
                    .fill(Color.difChip)
                    .frame(width: UI.s(size), height: UI.s(size))
                    .overlay(Image(systemName: "square.on.square").font(.ui(size: size * 0.46, weight: .medium)).foregroundStyle(Color.difText2))
            } else {
                ProjectAvatar(name: project.name, icon: project.icon, size: size)
            }
        }
        .onAppear { project.lookForIcon() }
    }
}

/// The project's own icon, or a coloured monogram, so projects are recognisable at a glance.
struct ProjectAvatar: View {
    var name: String
    var icon: NSImage?
    var size: CGFloat = 24
    /// How many letters stand for a project without a picture: one beside its name, two where the name is not shown.
    var letters = 1

    private static let gradients: [(UInt32, UInt32)] = [
        (0x5B8DEF, 0x3A5FD9), (0x34C8A0, 0x1E9E84), (0xF2994A, 0xE5683B), (0xB57BEE, 0x8B55D6),
        (0xEF6F8E, 0xD9456E), (0x4FC3E8, 0x2D95D1), (0xE6B93D, 0xD9952A), (0x7ED06F, 0x4DAE4E),
    ]

    var body: some View {
        if let icon {
            Image(nsImage: icon)
                .resizable()
                .interpolation(.high)
                .aspectRatio(contentMode: .fit)
                .frame(width: UI.s(size), height: UI.s(size))
                // An app icon stored as a full square (iOS) gets the corners the system would give it.
                .clipShape(RoundedRectangle(cornerRadius: UI.s(size) * 0.22, style: .continuous))
        } else {
            monogram
        }
    }

    /// The two colours of a name's tile, the same at every launch.
    static func colors(for name: String) -> (UInt32, UInt32) {
        // A stable hash: `hashValue` is reseeded on every launch, which would reshuffle the colours.
        let seed = name.utf8.reduce(5381) { ($0 &* 33) &+ Int($1) }
        return gradients[abs(seed) % gradients.count]
    }

    /// The letters for a name: its first, or the first of its first two words ("web-shop", "webShop" → WS), or of one
    /// word its first two (BI for "billing").
    static func initials(of name: String, _ count: Int) -> String {
        guard let first = name.first else { return "?" }
        guard count > 1 else { return String(first).uppercased() }
        var words: [String] = []
        var last: Character = " "
        for c in name {
            let starts = !(last.isLetter || last.isNumber) || (last.isLowercase && c.isUppercase)
            if c.isLetter || c.isNumber {
                if starts { words.append(String(c)) } else { words[words.count - 1].append(c) }
            }
            last = c
        }
        guard let word = words.first else { return String(first) }
        let letters = words.count > 1 ? String(word.prefix(1) + words[1].prefix(1)) : String(word.prefix(2))
        return letters.uppercased()
    }

    private var monogram: some View {
        let pair = Self.colors(for: name)
        return RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
            .fill(LinearGradient(colors: [Color(NSColor(hex: pair.0)), Color(NSColor(hex: pair.1))],
                                 startPoint: .topLeading, endPoint: .bottomTrailing))
            .frame(width: UI.s(size), height: UI.s(size))
            .overlay(
                Text(Self.initials(of: name, letters))
                    .font(.ui(size: size * (letters == 1 ? 0.5 : 0.4), weight: .bold, design: .rounded))
                    .foregroundStyle(.white)
            )
    }
}

/// A repository being cloned (#196): its name, how far it is, and a button to stop it.
private struct CloneRow: View {
    let job: CloneJob

    var body: some View {
        HStack(spacing: 6) {
            VStack(alignment: .leading, spacing: 3) {
                Text(L("Cloning \(job.name)", "正在克隆 \(job.name)"))
                    .font(.ui(size: 11.5, weight: .medium))
                    .foregroundStyle(Color.difText)
                    .truncationMode(.middle)
                Text(job.detail)
                    .font(.ui(size: 10.5).monospacedDigit())
                    .foregroundStyle(Color.difText2)
                CloneBar(fraction: job.fraction)
            }
            .lineLimit(1)
            .frame(maxWidth: .infinity, alignment: .leading)
            IconButton(symbol: "xmark", help: L("Stop, and delete what has arrived", "停止，并删掉已下载的部分"), size: 10, isEnabled: !job.isStopping) { job.stop() }
        }
        .padding(.leading, 14)
        .padding(.trailing, 8)
        .padding(.top, 7)
        .padding(.bottom, 3)
        .help(job.address + "\n" + (job.folder.path as NSString).abbreviatingWithTildeInPath)
    }
}

/// How far a clone is; empty until git says.
struct CloneBar: View {
    let fraction: Double

    var body: some View {
        Capsule().fill(Color.difChip)
            .overlay(alignment: .leading) {
                GeometryReader { bar in Capsule().fill(Color.difAccent).frame(width: bar.size.width * fraction) }
            }
            .clipShape(Capsule())
            .frame(height: UI.s(3))
    }
}

/// What a right-click on a + offers: every way a project gets into the list.
struct AddProjectMenu: View {
    @Environment(AppStore.self) private var store
    static var help: String {
        AppEnvironment.isAppStore ? L("Add Project (⌘N)", "添加项目 (⌘N)")
            : L("Add Project (⌘N) · right-click to add by path, clone, or use SSH", "添加项目 (⌘N) · 右键可按路径添加、克隆仓库、通过 SSH 添加")
    }

    var body: some View {
        Button(L("Add Project…", "添加项目…")) { store.presentAddProject() }
        if !AppEnvironment.isAppStore {
            Button(L("Add by Path…", "按路径添加…")) { store.presentAddPaths() }
            Button(L("Clone Repository…", "克隆仓库…")) { store.presentClone() }
            Button(L("Add Repository over SSH…", "通过 SSH 添加仓库…")) { store.presentAddSSHProject() }
        }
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
            IconButton(symbol: "keyboard", help: store.tip(L("Keymap", "快捷键"), "help.keymap"), size: 12) { store.present(.keymap) }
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
            // The app's own icon; its tile fills about 80% of the image (Apple's grid), so it shows at about 54 pt. Read from the
            // app: macOS's icon service, which `NSApp.applicationIconImage` asks, can take minutes to answer after a restart,
            // and the window waited with it (#207).
            if let icon = Bundle.main.url(forResource: "AppIcon", withExtension: "icns").flatMap(NSImage.init(contentsOf:)) {
                Image(nsImage: icon)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: UI.s(68), height: UI.s(68))
            }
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
                // One not here yet (#196), or on another computer (#13).
                HStack(spacing: 20) {
                    Button(L("Clone Repository…", "克隆仓库…")) { store.presentClone() }
                    Button(L("Add Repository over SSH…", "通过 SSH 添加仓库…")) { store.presentAddSSHProject() }
                }
                .buttonStyle(.link)
                .font(.ui(size: 12))
            }
            // Neither needs a repository (#174).
            HStack(spacing: 20) {
                Button(L("Compare Files…", "比较文件…")) { store.presentFileComparison() }
                Button(L("Compare Folders…", "比较文件夹…")) { store.presentFolderComparison() }
            }
            .buttonStyle(.link)
            .font(.ui(size: 12))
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
