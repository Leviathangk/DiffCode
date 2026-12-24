import SwiftUI

/// The tab row in a hosting view of its own. In the title bar AppKit moves the window from any view that lets it, and
/// the window's own hosting view does: a tab pulled along the row would take the window with it. The row's free
/// stretches move the window as the headers' do, through `WindowDragArea`.
struct ProjectTabRow: NSViewRepresentable {
    @Environment(AppStore.self) private var store

    func makeNSView(context: Context) -> Host {
        let host = Host(rootView: AnyView(ProjectTabBar().environment(store)))
        host.sizingOptions = []
        // In the title bar: the window's safe area would push the row down under it.
        host.safeAreaRegions = []
        return host
    }

    func updateNSView(_ view: Host, context: Context) {}

    final class Host: NSHostingView<AnyView> {
        override var mouseDownCanMoveWindow: Bool { false }
    }
}

/// The projects as tabs along the top of the window (#64): the title bar's row, the traffic lights at its start. A tab
/// shows its project's (or group's) changes over how far its branch is ahead or behind, small, at its end; its ×, on
/// the tab on screen and the one under the pointer, takes it out of the app.
/// The less used are behind a button after the tabs, and every project, searched, behind the arrow at the end.
struct ProjectTabBar: View {
    @Environment(AppStore.self) private var store
    @State private var drag: TabBarDrag?
    @State private var frames = TabFrames()

    static let space = "projectTabs"

    var body: some View {
        let tabs = store.projectTabs
        let active = store.activeTab
        // The tabs in the row: those not set aside, and the one on screen if it is.
        let shown = tabs.filter { !$0.aside || $0.key == active }
        let aside = tabs.filter(\.aside)
        let target = drag.map { dropTarget(for: $0, shown: shown) }
        // The same for every tab's menu (#180).
        let offers = store.groupOffers
        HStack(spacing: 6) {
            // Clear of the traffic lights, and like the rest of the row, it moves the window.
            WindowDragArea().frame(width: store.isFullScreen ? 2 : 72)
            ScrollViewReader { proxy in
                // When they fit, the rest of the row is free to move the window by; else they scroll sideways.
                ViewThatFits(in: .horizontal) {
                    row(shown, active: active, offers: offers).fixedSize()
                    ScrollView(.horizontal, showsIndicators: false) { row(shown, active: active, offers: offers) }
                }
                .onChange(of: active) { _, key in
                    guard let key else { return }
                    withAnimation(.easeOut(duration: 0.15)) { proxy.scrollTo(key) }
                }
            }
            .layoutPriority(1)
            WindowDragArea().frame(minWidth: 0, maxWidth: .infinity)
            if !aside.isEmpty || drag != nil {
                lessUsed(aside, targeted: target?.aside == true)
            }
            IconButton(symbol: "chevron.down", help: L("All Projects", "所有项目"), isActive: store.allProjectsShown, size: 11) { store.allProjectsShown.toggle() }
                .popover(isPresented: Bindable(store).allProjectsShown, arrowEdge: .bottom) {
                    AllProjectsList { store.allProjectsShown = false }.environment(store)
                }
        }
        .padding(.trailing, 8)
        .frame(maxWidth: .infinity)
        .frame(height: store.titlebarHeight)
        .background(Color.difSidebar)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.difBorder).frame(height: 1) }
        .overlay(alignment: .topLeading) {
            // Where a dragged tab would go.
            if let x = target?.x, store.ordersProjectsByHand {
                RoundedRectangle(cornerRadius: 1)
                    .fill(Color.difAccent)
                    .frame(width: 2, height: UI.s(20))
                    .offset(x: x - 1, y: (store.titlebarHeight - UI.s(20)) / 2)
                    .allowsHitTesting(false)
            }
        }
        .coordinateSpace(name: Self.space)
    }

    private func row(_ shown: [TopTab], active: String?, offers: AppStore.GroupOffers) -> some View {
        HStack(spacing: 4) {
            ForEach(shown) { tab in
                ProjectTabItem(tab: tab, isActive: tab.key == active, isDragged: drag?.key == tab.key, offers: offers)
                    .id(tab.key)
                    .background(GeometryReader { proxy in
                        Color.clear
                            .onAppear { frames.tabs[tab.key] = proxy.frame(in: .named(Self.space)) }
                            .onChange(of: proxy.frame(in: .named(Self.space))) { _, frame in frames.tabs[tab.key] = frame }
                    })
                    // Pulled along the row, a tab moves there, or among the less used.
                    .simultaneousGesture(DragGesture(minimumDistance: 5, coordinateSpace: .named(Self.space))
                        .onChanged { value in
                            if drag == nil { drag = TabBarDrag(key: tab.key, roots: tab.roots, aside: tab.aside, point: value.location) }
                            drag?.point = value.location
                        }
                        .onEnded { _ in endDrag(shown: shown) })
            }
            IconButton(symbol: "plus", help: L("Add Project (⌘N) · right-click for SSH", "添加项目 (⌘N) · 右键可通过 SSH 添加"), size: 12) {
                store.presentAddProject()
            }
            .contextMenu {
                Button(L("Add Project…", "添加项目…")) { store.presentAddProject() }
                Button(L("Add Repository over SSH…", "通过 SSH 添加仓库…")) { store.presentAddSSHProject() }
            }
        }
        .padding(.vertical, 2)
    }

    /// The less used, to open one, and to take them all back; a tab dropped on it is set aside.
    private func lessUsed(_ aside: [TopTab], targeted: Bool) -> some View {
        let changes = aside.flatMap(\.projects).reduce(0) { $0 + $1.listedFiles.count }
        var help = L("Less used projects · drag a tab here to set it aside", "不常用的项目 · 把标签拖到这里即可放进不常用")
        if changes > 0 { help += "\n" + L("\(changes) changes in them", "其中共有 \(changes) 处改动") }
        return Menu {
            ForEach(aside) { tab in
                let count = tab.projects.reduce(0) { $0 + $1.listedFiles.count }
                Button(count > 0 ? "\(store.tabTitle(tab))    \(count)" : store.tabTitle(tab)) { store.pickTab(tab.key) }
            }
            Divider()
            Button(L("Move All Out of Less Used", "全部移出不常用")) { store.bringAllBack() }
        } label: {
            Text(aside.isEmpty ? L("Less Used", "不常用") : L("Less Used · \(aside.count)", "不常用 · \(aside.count)"))
                .font(.ui(size: 11.5, weight: .medium))
                .foregroundStyle(targeted ? Color.difAccent : Color.difText2)
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .padding(.horizontal, 10)
        .frame(height: UI.s(24))
        .background(RoundedRectangle(cornerRadius: 6, style: .continuous)
            .fill(targeted ? Color.difAccent.opacity(0.18) : Color.difText.opacity(0.05)))
        .background(GeometryReader { proxy in
            Color.clear
                .onAppear { frames.aside = proxy.frame(in: .named(Self.space)) }
                .onChange(of: proxy.frame(in: .named(Self.space))) { _, frame in frames.aside = frame }
        })
        .help(help)
    }

    /// Where a dragged tab would go: before the tab whose middle is past the pointer, or onto the less used.
    private func dropTarget(for drag: TabBarDrag, shown: [TopTab]) -> (before: UUID?, x: CGFloat?, aside: Bool) {
        if frames.aside.insetBy(dx: -4, dy: -6).contains(drag.point) { return (nil, nil, true) }
        let kept = shown.filter { !$0.aside }
        let next = kept.first { tab in (frames.tabs[tab.key]?.midX ?? .infinity) > drag.point.x }
        let x = next.flatMap { frames.tabs[$0.key].map { $0.minX - 2 } } ?? kept.last.flatMap { frames.tabs[$0.key].map { $0.maxX + 2 } }
        return (next?.roots.first, x, false)
    }

    private func endDrag(shown: [TopTab]) {
        guard let drag else { return }
        let target = dropTarget(for: drag, shown: shown)
        self.drag = nil
        if target.aside {
            if !drag.aside { store.setAside(drag.key, true) }
        } else {
            if drag.aside { store.setAside(drag.key, false) }
            if store.ordersProjectsByHand { store.moveProjects(drag.roots, before: target.before) }
        }
    }
}

/// A tab being dragged along the row.
private struct TabBarDrag {
    let key: String
    let roots: [UUID]
    let aside: Bool
    var point: CGPoint
}

/// Where the tabs and the less used button are in the row: read while a tab is dragged, kept out of SwiftUI's sight.
private final class TabFrames {
    var tabs: [String: CGRect] = [:]
    var aside: CGRect = .zero
}

extension AppStore {
    /// What a tab is called: its project's name, or its group's.
    func tabTitle(_ tab: TopTab) -> String {
        switch tab.kind {
        case .group(let folder, _): return groupName(folder)
        case .project(let id): return projects.first { $0.id == id }?.name ?? ""
        }
    }
}

struct ProjectTabItem: View {
    let tab: TopTab
    let isActive: Bool
    let isDragged: Bool
    var offers = AppStore.GroupOffers()
    @Environment(AppStore.self) private var store
    @State private var hovering = false
    @State private var closeHovering = false

    private var project: Project? {
        if case .project(let id) = tab.kind { return store.projects.first { $0.id == id } }
        return nil
    }

    var body: some View {
        let changes = tab.projects.reduce(0) { $0 + $1.listedFiles.count }
        let waiting = tab.projects.contains { store.terminals.needsAttention($0) }
        let project = self.project
        let showsClose = isActive || hovering
        Button { store.pickTab(tab.key) } label: {
            // The tab on screen has room for its × (#138). The others are as wide as they are without one: shown under
            // the pointer, the × takes its room from the name, as in Chrome, and nothing moves (#64).
            sized(content(project, changes: changes, waiting: waiting, closeRoom: isActive)).hidden()
                .overlay { sized(content(project, changes: changes, waiting: waiting, closeRoom: showsClose)) }
                .frame(height: UI.s(28))
                .background(RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .fill(isActive ? Color.difSelection : (hovering ? Color.difHover : Color.clear)))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .overlay(alignment: .trailing) { closeButton(project).padding(.trailing, 5) }
        .opacity(isDragged ? 0.45 : 1)
        .onHover { hovering = $0 }
        .help(store.tabTip(tab))
        .contextMenu { ProjectTabMenu(tab: tab, offers: offers) }
    }

    private func sized(_ content: some View) -> some View {
        content.frame(minWidth: UI.s(88), maxWidth: UI.s(232))
    }

    private func content(_ project: Project?, changes: Int, waiting: Bool, closeRoom: Bool) -> some View {
        HStack(spacing: 7) {
            icon(project)
                .overlay(alignment: .topTrailing) {
                    if waiting {
                        // A terminal in it rings for attention (an agent waiting on you).
                        Circle().fill(Color.orange).frame(width: UI.s(7), height: UI.s(7)).offset(x: UI.s(3), y: -UI.s(3))
                    }
                }
            Text(store.tabTitle(tab))
                .font(.ui(size: 12.5, weight: isActive ? .semibold : .medium))
                .foregroundStyle(Color.difText)
                .lineLimit(1)
                .truncationMode(.tail)
            Spacer(minLength: 0)
            if let message = project?.errorMessage {
                Image(systemName: "exclamationmark.triangle.fill").font(.ui(size: 11)).foregroundStyle(.orange).help(message)
            } else {
                numbers(project, changes: changes)
            }
            // The ×'s room: it lies over the tab, a button of its own.
            if closeRoom { Color.clear.frame(width: UI.s(16), height: UI.s(16)).padding(.leading, -3) }
        }
        .padding(.leading, 10)
        .padding(.trailing, closeRoom ? 5 : 9)
    }

    /// The changes over how far the branch is ahead or behind, one above the other in a narrow column (#64); one alone
    /// is centred.
    @ViewBuilder private func numbers(_ project: Project?, changes: Int) -> some View {
        let extras = project.map { p in
            [p.status.ahead > 0 ? "↑\(p.status.ahead)" : nil, p.status.behind > 0 ? "↓\(p.status.behind)" : nil]
                .compactMap { $0 }.joined(separator: " ")
        } ?? ""
        if changes > 0 || !extras.isEmpty {
            VStack(alignment: .trailing, spacing: UI.s(-1)) {
                if changes > 0 {
                    Text("\(changes)")
                        .font(.ui(size: 10, weight: .semibold, design: .rounded))
                        .foregroundStyle(isActive ? Color.difText : Color.difText2)
                }
                if !extras.isEmpty {
                    Text(extras).font(.ui(size: 9.5, weight: .medium)).foregroundStyle(Color.difText2)
                }
            }
            .fixedSize()
        }
    }

    private func closeButton(_ project: Project?) -> some View {
        Button { store.closeTab(tab.key) } label: {
            Image(systemName: "xmark")
                .font(.ui(size: 8.5, weight: .bold))
                .foregroundStyle(closeHovering ? Color.difText : Color.difText2)
                .frame(width: UI.s(16), height: UI.s(16))
                .background(RoundedRectangle(cornerRadius: 4, style: .continuous).fill(closeHovering ? Color.difText.opacity(0.1) : .clear))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { closeHovering = $0 }
        // Seen on the tab on screen and the one under the pointer.
        .opacity(isActive || hovering ? 1 : 0)
        .allowsHitTesting(isActive || hovering)
        .help(project == nil ? L("Remove the group from \(appName)", "从 \(appName) 中移除这个分组")
                             : L("Remove from \(appName) · the folder stays as it is", "从 \(appName) 中移除 · 文件夹不受影响"))
    }

    @ViewBuilder private func icon(_ project: Project?) -> some View {
        if let project {
            ProjectAvatar(name: project.name, icon: project.icon, size: 16)
                .onAppear { project.lookForIcon() }
        } else {
            RoundedRectangle(cornerRadius: UI.s(16) * 0.28, style: .continuous)
                .fill(Color.difChip)
                .frame(width: UI.s(16), height: UI.s(16))
                .overlay(Image(systemName: "folder").font(.ui(size: 8.5, weight: .medium)).foregroundStyle(Color.difText2))
        }
    }
}

extension AppStore {
    /// A tab's tooltip: where it is (`name` first, where the tab does not show it), its branch, and its changes.
    func tabTip(_ tab: TopTab, named: Bool = false) -> String {
        let changes = tab.projects.reduce(0) { $0 + $1.listedFiles.count }
        var project: Project?
        if case .project(let id) = tab.kind { project = projects.first { $0.id == id } }
        var lines = named ? [tabTitle(tab)] : []
        // A group of the user's own (#180) is no folder.
        if let place = project?.url.displayPath { lines.append(place) } else if !named || !ProjectTree.isOwnGroup(tab.key) { lines.append(groupTip(tab.key)) }
        if let project {
            var line = project.branchLabel
            if changes > 0 { line += L(" · \(changes) changes", " · \(changes) 处改动") }
            lines.append(line)
            if let folder = project.onlyFolder { lines.append(L("Only \(folder)", "只看 \(folder)")) }
        } else {
            let n = tab.projects.filter { $0.worktreeOf == nil }.count
            var line = n == 1 ? L("1 repository", "1 个仓库") : L("\(n) repositories", "\(n) 个仓库")
            if changes > 0 { line += L(" · \(changes) changes", " · 共 \(changes) 处改动") }
            lines.append(line)
        }
        return lines.joined(separator: "\n")
    }
}

/// A tab's right-click: what its row's menu in the list has, ordering aside (tabs are dragged).
struct ProjectTabMenu: View {
    let tab: TopTab
    var offers = AppStore.GroupOffers()
    @Environment(AppStore.self) private var store

    var body: some View {
        if case .project(let id) = tab.kind {
            items(store.projects.first { $0.id == id })
        } else {
            items(nil)
        }
    }

    @ViewBuilder private func items(_ project: Project?) -> some View {
        let aside = store.isSetAside(tab.key)
        let setAside = Button(aside ? L("Move Out of Less Used", "移出不常用") : L("Move to Less Used", "移到不常用")) {
            store.setAside(tab.key, !aside)
        }
        if let project {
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
            Button(L("Rename…", "重命名…")) { store.askProjectName(project) }
            ProjectIconItems(project: project)
            Divider()
            ProjectRemoteItems(project: project)
            if AppEnvironment.hasTerminal && !project.needsAccess {
                Divider()
                Button(L("Open Terminal Here", "在这里打开终端")) { store.openTerminal(in: project) }
                RunScriptMenu(project: project)
            }
            Divider()
            setAside
            if let menu = offers.menu(for: [project.id]) { GroupMenuItems(menu: menu) }
            Divider()
            Button(L("Remove from \(appName)", "从 \(appName) 中移除"), role: .destructive) { store.closeTab(tab.key) }
        } else if case .group(let folder, let members) = tab.kind {
            let own = ProjectTree.isOwnGroup(folder)
            Button(L("Show Changes of All Repositories", "查看所有仓库的改动")) { store.selectGroup(folder) }
            if !own { GroupFolderItems(folder: folder) }
            Button(L("Refresh", "刷新")) { store.refreshAndDiscover(group: folder) }
            Button(L("Rename…", "重命名…")) { store.askGroupName(folder) }
            if AppEnvironment.hasTerminal, !own {
                Divider()
                Button(L("Open Terminal Here", "在这里打开终端")) { store.openTerminal(inGroup: folder) }
            }
            Divider()
            setAside
            Button(L("Ungroup", "取消分组")) { store.ungroup(folder) }
            Button(L("Remove from \(appName)…", "从 \(appName) 中移除…"), role: .destructive) { store.removeGroup(folder, members: members) }
        }
    }
}

/// Every project, dropped down from the arrow at the row's end, searched by name (and for a repository inside another
/// by its path from there). Up and Down move through them, Return opens one, Escape closes.
struct AllProjectsList: View {
    @Environment(AppStore.self) private var store
    let close: () -> Void
    @State private var query = ""
    /// The row the keyboard is on, by its id.
    @State private var picked: String?

    private enum Entry: Identifiable {
        case header
        case group(String, [Int])
        case project(Project, depth: Int, title: String)

        var id: String {
            switch self {
            case .header: return "header"
            case .group(let folder, _): return "group:" + folder
            case .project(let project, _, _): return project.id.uuidString
            }
        }
    }

    private var entries: [Entry] {
        let trimmed = query.trimmingCharacters(in: .whitespaces)
        let lines = trimmed.isEmpty ? store.projectLines : store.projectLines(matching: store.projectMatches(trimmed), collapsed: [])
        let parts = store.projectSections(lines)
        let groups = store.groups
        func entry(_ line: ProjectTree.Line) -> Entry {
            switch line {
            case .group(let index, let members): return .group(store.projectGroups[index], members)
            case .project(let row):
                let project = store.projects[row.index]
                let above = row.parent.map { store.projects[$0].key }
                    ?? (row.depth > 0 ? groups.key(of: project.key) : nil)
                let title = project.displayName == nil && project.worktreeOf == nil && above.map { project.key.hasPrefix($0 + "/") } == true
                    ? String(project.key.dropFirst(above!.count + 1)) : project.name
                return .project(project, depth: row.depth, title: title)
            }
        }
        var all = parts.kept.map(entry)
        if !parts.aside.isEmpty { all.append(.header) }
        all += parts.aside.map(entry)
        return all
    }

    var body: some View {
        let entries = self.entries
        let pickable = entries.filter { if case .header = $0 { return false } else { return true } }
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .font(.ui(size: 11, weight: .medium))
                    .foregroundStyle(Color.difText3)
                SearchField(text: $query, placeholder: L("Search projects", "搜索项目"), font: .systemFont(ofSize: 12.5 * UI.scale),
                            focusToken: 0, onMove: { move($0, in: pickable) },
                            onSubmit: { if let entry = pickable.first(where: { $0.id == picked }) ?? pickable.first { open(entry) } },
                            onCancel: close)
                    .frame(height: UI.s(18))
            }
            .padding(.horizontal, 9)
            .frame(height: UI.s(28))
            .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Color.difChip))
            .padding(8)
            Divider()
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 2) {
                        ForEach(entries) { entry in
                            row(entry).id(entry.id)
                        }
                    }
                    .padding(6)
                }
                .onChange(of: picked) { _, id in if let id { proxy.scrollTo(id) } }
            }
            .overlay {
                if entries.isEmpty {
                    Text(L("No projects match", "没有匹配的项目")).font(.ui(size: 12)).foregroundStyle(Color.difText3)
                }
            }
        }
        .frame(width: UI.s(320), height: min(UI.s(480), UI.s(46) + CGFloat(max(entries.count, 1)) * UI.s(40) + UI.s(14)))
        .background(Color.difElevated)
        .onChange(of: query) { _, _ in picked = nil }
    }

    @ViewBuilder private func row(_ entry: Entry) -> some View {
        switch entry {
        case .header:
            Text(L("Less Used", "不常用"))
                .font(.ui(size: 11, weight: .medium))
                .foregroundStyle(Color.difText3)
                .padding(.horizontal, 8)
                .padding(.top, 6)
                .padding(.bottom, 2)
        case .group(let folder, let members):
            let inside = store.projects(inGroup: members)
            let changes = inside.reduce(0) { $0 + $1.listedFiles.count }
            let n = inside.filter { $0.worktreeOf == nil }.count
            line(entry, selected: store.groupInView == folder, depth: 0) {
                RoundedRectangle(cornerRadius: UI.s(20) * 0.28, style: .continuous)
                    .fill(Color.difChip)
                    .frame(width: UI.s(20), height: UI.s(20))
                    .overlay(Image(systemName: "folder").font(.ui(size: 9.5, weight: .medium)).foregroundStyle(Color.difText2))
            } text: {
                Text(store.groupName(folder)).font(.ui(size: 12.5, weight: .medium)).foregroundStyle(Color.difText).lineLimit(1)
                Text(n == 1 ? L("1 repository", "1 个仓库") : L("\(n) repositories", "\(n) 个仓库"))
                    .font(.ui(size: 10.5)).foregroundStyle(Color.difText2).lineLimit(1)
            } count: { changes }
        case .project(let project, let depth, let title):
            line(entry, selected: store.selectedProjectID == project.id && store.groupInView == nil, depth: depth) {
                if project.showsWorktreeMark {
                    RoundedRectangle(cornerRadius: UI.s(20) * 0.28, style: .continuous)
                        .fill(Color.difChip)
                        .frame(width: UI.s(20), height: UI.s(20))
                        .overlay(Image(systemName: "square.on.square").font(.ui(size: 9.5, weight: .medium)).foregroundStyle(Color.difText2))
                } else {
                    ProjectAvatar(name: project.name, icon: project.icon, size: 20)
                }
            } text: {
                Text(title).font(.ui(size: 12.5, weight: .medium)).foregroundStyle(Color.difText).lineLimit(1)
                HStack(spacing: 3) {
                    Image(systemName: "arrow.triangle.branch").font(.ui(size: 8.5, weight: .semibold))
                    Text(project.branchLabel).lineLimit(1).truncationMode(.middle)
                    if project.status.ahead > 0 { Text("↑\(project.status.ahead)").fixedSize() }
                    if project.status.behind > 0 { Text("↓\(project.status.behind)").fixedSize() }
                }
                .font(.ui(size: 10.5))
                .foregroundStyle(Color.difText2)
            } count: { project.listedFiles.count }
        }
    }

    private func line<Icon: View, Label: View>(_ entry: Entry, selected: Bool, depth: Int, @ViewBuilder icon: () -> Icon,
                                               @ViewBuilder text: () -> Label, count: () -> Int) -> some View {
        let changes = count()
        let isPicked = picked == entry.id
        return HStack(spacing: 8) {
            icon()
            VStack(alignment: .leading, spacing: 1) { text() }
            Spacer(minLength: 4)
            if changes > 0 {
                Text("\(changes)")
                    .font(.ui(size: 10.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(Color.difText2)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1.5)
                    .background(Capsule().fill(Color.difChip))
            }
        }
        .padding(.leading, 8 + CGFloat(depth) * UI.s(14))
        .padding(.trailing, 8)
        .frame(height: UI.s(38))
        .background(RoundedRectangle(cornerRadius: 7, style: .continuous)
            .fill(selected ? Color.difSelection : (isPicked ? Color.difHover : Color.clear)))
        .contentShape(Rectangle())
        .onTapGesture { open(entry) }
        .onHover { if $0 { picked = entry.id } }
    }

    private func move(_ delta: Int, in pickable: [Entry]) {
        guard !pickable.isEmpty else { return }
        let at = pickable.firstIndex { $0.id == picked }
        let next = at.map { min(max($0 + delta, 0), pickable.count - 1) } ?? (delta > 0 ? 0 : pickable.count - 1)
        picked = pickable[next].id
    }

    private func open(_ entry: Entry) {
        switch entry {
        case .header: return
        case .group(let folder, _): store.selectGroup(folder)
        case .project(let project, _, _): store.select(project)
        }
        close()
    }
}
