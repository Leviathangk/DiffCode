import SwiftUI

/// The column of pictures in a hosting view of its own, as the tabs' row is: a picture pulled along it must not take the
/// window with it.
struct ProjectRailColumn: NSViewRepresentable {
    @Environment(AppStore.self) private var store

    func makeNSView(context: Context) -> ProjectTabRow.Host {
        let host = ProjectTabRow.Host(rootView: AnyView(ProjectRail().environment(store)))
        host.sizingOptions = []
        host.safeAreaRegions = []
        return host
    }

    func updateNSView(_ view: ProjectTabRow.Host, context: Context) {}
}

/// The projects as pictures in a narrow column at the window's left edge (#148): the tabs of `ProjectTabBar`, upright and
/// without their names, which the tooltips have. Under them a dashed + adds a project; at the bottom are the less used,
/// and every project, searched.
struct ProjectRail: View {
    @Environment(AppStore.self) private var store
    @State private var drag: RailDrag?
    @State private var frames = RailFrames()

    static let space = "projectRail"

    var body: some View {
        let tabs = store.projectTabs
        let active = store.activeTab
        let shown = tabs.filter { !$0.aside || $0.key == active }
        let aside = tabs.filter(\.aside)
        let target = drag.map { dropTarget(for: $0, shown: shown) }
        VStack(spacing: 0) {
            // The traffic lights' row.
            WindowDragArea().frame(height: store.isFullScreen ? 8 : store.titlebarHeight)
            ScrollViewReader { proxy in
                ScrollView(.vertical, showsIndicators: false) {
                    VStack(spacing: UI.s(6)) {
                        ForEach(shown) { tab in
                            ProjectRailItem(tab: tab, isActive: tab.key == active, isDragged: drag?.key == tab.key)
                                .id(tab.key)
                                .background(GeometryReader { proxy in
                                    Color.clear
                                        .onAppear { frames.tabs[tab.key] = proxy.frame(in: .named(Self.space)) }
                                        .onChange(of: proxy.frame(in: .named(Self.space))) { _, frame in frames.tabs[tab.key] = frame }
                                })
                                // Pulled along the column, it moves there, or among the less used.
                                .simultaneousGesture(DragGesture(minimumDistance: 5, coordinateSpace: .named(Self.space))
                                    .onChanged { value in
                                        if drag == nil { drag = RailDrag(key: tab.key, roots: tab.roots, aside: tab.aside, point: value.location) }
                                        drag?.point = value.location
                                    }
                                    .onEnded { _ in endDrag(shown: shown) })
                        }
                        if !shown.isEmpty {
                            Rectangle().fill(Color.difHairline).frame(width: UI.s(24), height: 1).padding(.vertical, UI.s(2))
                        }
                        AddProjectTile()
                    }
                    .padding(.vertical, 4)
                    .frame(maxWidth: .infinity)
                }
                .onChange(of: active) { _, key in
                    guard let key else { return }
                    withAnimation(.easeOut(duration: 0.15)) { proxy.scrollTo(key) }
                }
            }
            VStack(spacing: UI.s(4)) {
                if !aside.isEmpty || drag != nil { lessUsed(aside, targeted: target?.aside == true) }
                IconButton(symbol: "magnifyingglass", help: L("All Projects", "所有项目"), isActive: store.allProjectsShown, size: 12) { store.allProjectsShown.toggle() }
                    .popover(isPresented: Bindable(store).allProjectsShown, arrowEdge: .trailing) {
                        AllProjectsList { store.allProjectsShown = false }.environment(store)
                    }
            }
            .padding(.vertical, 6)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.difSidebar)
        // Not through the traffic lights, which reach past this column.
        .overlay(alignment: .trailing) {
            Rectangle().fill(Color.difBorder).frame(width: 1).padding(.top, store.isFullScreen ? 0 : store.titlebarHeight)
        }
        .overlay(alignment: .topLeading) {
            // Where a dragged picture would go.
            if let y = target?.y, store.ordersProjectsByHand {
                RoundedRectangle(cornerRadius: 1)
                    .fill(Color.difAccent)
                    .frame(width: UI.s(32), height: 2)
                    .offset(x: (store.railWidth - UI.s(32)) / 2, y: y - 1)
                    .allowsHitTesting(false)
            }
        }
        .coordinateSpace(name: Self.space)
    }

    /// The less used, to open one, and to take them all back; a picture dropped on it is set aside.
    private func lessUsed(_ aside: [TopTab], targeted: Bool) -> some View {
        let changes = aside.flatMap(\.projects).reduce(0) { $0 + $1.changedFiles.count }
        var help = aside.isEmpty ? L("Less used projects", "不常用的项目") : L("Less used projects · \(aside.count)", "不常用的项目 · \(aside.count) 个")
        help += "\n" + L("Drag an icon here to set it aside", "把图标拖到这里即可放进不常用")
        if changes > 0 { help += "\n" + L("\(changes) changes in them", "其中共有 \(changes) 处改动") }
        return Menu {
            ForEach(aside) { tab in
                let count = tab.projects.reduce(0) { $0 + $1.changedFiles.count }
                Button(count > 0 ? "\(store.tabTitle(tab))    \(count)" : store.tabTitle(tab)) { store.pickTab(tab.key) }
            }
            Divider()
            Button(L("Move All Out of Less Used", "全部移出不常用")) { store.bringAllBack() }
        } label: {
            Image(systemName: "archivebox").font(.ui(size: 12, weight: .medium)).foregroundStyle(targeted ? Color.difAccent : Color.difText2)
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .frame(width: UI.s(32), height: UI.s(26))
        .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(targeted ? Color.difAccent.opacity(0.18) : Color.clear))
        .background(GeometryReader { proxy in
            Color.clear
                .onAppear { frames.aside = proxy.frame(in: .named(Self.space)) }
                .onChange(of: proxy.frame(in: .named(Self.space))) { _, frame in frames.aside = frame }
        })
        .help(help)
    }

    /// Where a dragged picture would go: before the one whose middle is past the pointer, or onto the less used.
    private func dropTarget(for drag: RailDrag, shown: [TopTab]) -> (before: UUID?, y: CGFloat?, aside: Bool) {
        if frames.aside.insetBy(dx: -10, dy: -4).contains(drag.point) { return (nil, nil, true) }
        let kept = shown.filter { !$0.aside }
        let next = kept.first { tab in (frames.tabs[tab.key]?.midY ?? .infinity) > drag.point.y }
        let gap = UI.s(3)
        let y = next.flatMap { frames.tabs[$0.key].map { $0.minY - gap } } ?? kept.last.flatMap { frames.tabs[$0.key].map { $0.maxY + gap } }
        return (next?.roots.first, y, false)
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

/// A picture being dragged along the column.
private struct RailDrag {
    let key: String
    let roots: [UUID]
    let aside: Bool
    var point: CGPoint
}

/// Where the pictures and the less used button are in the column: read during a drag, kept out of SwiftUI's sight.
private final class RailFrames {
    var tabs: [String: CGRect] = [:]
    var aside: CGRect = .zero
}

/// One project or group: its picture, with a line around the one on screen, its number of changes in the corner.
private struct ProjectRailItem: View {
    let tab: TopTab
    let isActive: Bool
    let isDragged: Bool
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    var body: some View {
        let changes = tab.projects.reduce(0) { $0 + $1.changedFiles.count }
        let waiting = tab.projects.contains { store.terminals.needsAttention($0) }
        Button { store.pickTab(tab.key) } label: {
            picture
                .frame(width: UI.s(38), height: UI.s(38))
                .background(RoundedRectangle(cornerRadius: UI.s(10), style: .continuous).fill(!isActive && hovering ? Color.difHover : Color.clear))
                .overlay {
                    if isActive {
                        RoundedRectangle(cornerRadius: UI.s(10), style: .continuous).strokeBorder(Color.difAccent, lineWidth: 2)
                    }
                }
                .overlay(alignment: .bottomTrailing) { if changes > 0 { badge(changes) } }
                .overlay(alignment: .topTrailing) {
                    if waiting {
                        // A terminal in it rings for attention (an agent waiting on you).
                        Circle().fill(Color.orange).frame(width: UI.s(8), height: UI.s(8))
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .opacity(isDragged ? 0.45 : 1)
        .onHover { hovering = $0 }
        .help(store.tabTip(tab, named: true))
        .accessibilityLabel(store.tabTitle(tab))
        .contextMenu { ProjectTabMenu(tab: tab) }
    }

    @ViewBuilder private var picture: some View {
        if case .project(let id) = tab.kind, let project = store.projects.first(where: { $0.id == id }) {
            if project.errorMessage != nil {
                ProjectAvatar(name: project.name, icon: project.icon, size: 28, letters: 2)
                    .opacity(0.4)
                    .overlay(Image(systemName: "exclamationmark.triangle.fill").font(.ui(size: 13)).foregroundStyle(.orange))
            } else {
                ProjectAvatar(name: project.name, icon: project.icon, size: 28, letters: 2)
                    .onAppear { project.lookForIcon() }
            }
        } else {
            RoundedRectangle(cornerRadius: UI.s(28) * 0.28, style: .continuous)
                .fill(Color.difChip)
                .frame(width: UI.s(28), height: UI.s(28))
                .overlay(Image(systemName: "folder").font(.ui(size: 13, weight: .medium)).foregroundStyle(Color.difText2))
        }
    }

    private func badge(_ changes: Int) -> some View {
        Text(changes > 99 ? "99+" : "\(changes)")
            .font(.ui(size: 8.5, weight: .bold, design: .rounded))
            .foregroundStyle(isActive ? Color.difOnAccent : Color.difText)
            .padding(.horizontal, UI.s(3.5))
            .frame(minWidth: UI.s(14), minHeight: UI.s(13))
            .background(Capsule().fill(isActive ? Color.difAccent : Color.difChip))
            .background(Capsule().fill(Color.difSidebar))
            .background(Capsule().stroke(Color.difSidebar, lineWidth: 2.5))
            .fixedSize()
            .offset(x: UI.s(3), y: UI.s(2))
    }
}

/// The dashed + under the pictures.
private struct AddProjectTile: View {
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    var body: some View {
        Button { store.presentAddProject() } label: {
            RoundedRectangle(cornerRadius: UI.s(28) * 0.28, style: .continuous)
                .strokeBorder(Color.difText3, style: StrokeStyle(lineWidth: 1, dash: [3, 2.5]))
                .background(RoundedRectangle(cornerRadius: UI.s(28) * 0.28, style: .continuous).fill(hovering ? Color.difHover : Color.clear))
                .frame(width: UI.s(28), height: UI.s(28))
                .overlay(Image(systemName: "plus").font(.ui(size: 12, weight: .medium)).foregroundStyle(hovering ? Color.difText : Color.difText2))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(L("Add Project (⌘N) · right-click for SSH", "添加项目 (⌘N) · 右键可通过 SSH 添加"))
        .contextMenu {
            Button(L("Add Project…", "添加项目…")) { store.presentAddProject() }
            Button(L("Add Repository over SSH…", "通过 SSH 添加仓库…")) { store.presentAddSSHProject() }
        }
    }
}
