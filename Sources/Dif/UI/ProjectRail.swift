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
/// which unfold there in a box over their button (#177), and every project, searched.
struct ProjectRail: View {
    @Environment(AppStore.self) private var store
    @State private var drag: RailDrag?
    @State private var frames = RailFrames()

    static let space = "projectRail"

    var body: some View {
        let tabs = store.projectTabs
        let active = store.activeTab
        let kept = tabs.filter { !$0.aside }
        let aside = tabs.filter(\.aside)
        let unfolded = store.railLessUsed && !aside.isEmpty
        // Of the less used all while unfolded, else the one on screen.
        let below = aside.filter { unfolded || $0.key == active }
        let target = drag.map { dropTarget(for: $0, kept: kept, below: below, unfolded: unfolded) }
        // The same for every picture's menu (#180).
        let offers = store.groupOffers
        VStack(spacing: 0) {
            // The traffic lights' row.
            WindowDragArea().frame(height: store.isFullScreen ? 8 : store.titlebarHeight)
            GeometryReader { proxy in
                let hasButton = !aside.isEmpty || drag != nil
                let button = hasButton ? UI.s(Self.buttonHeight) + UI.s(2) + (below.isEmpty ? 0 : UI.s(1 + 6)) : 0
                let heights = Self.heights(room: proxy.size.height - button, kept: Self.height(of: kept.count, adds: true),
                                           aside: Self.height(of: below.count, adds: false))
                VStack(spacing: 0) {
                    pictures(kept, active: active, unfolded: unfolded, offers: offers) {
                        if !kept.isEmpty {
                            Rectangle().fill(Color.difHairline).frame(width: UI.s(24), height: 1).padding(.vertical, UI.s(2))
                        }
                        AddProjectTile()
                    }
                    .frame(height: heights.kept)
                    if hasButton {
                        VStack(spacing: 0) {
                            if !below.isEmpty {
                                pictures(below, active: active, unfolded: unfolded, offers: offers) { EmptyView() }
                                    .frame(height: heights.aside)
                                    .padding(.top, UI.s(1))
                            }
                            lessUsed(aside, unfolded: unfolded, targeted: target?.aside == true && below.isEmpty)
                                .frame(height: UI.s(Self.buttonHeight))
                        }
                        .padding(.bottom, UI.s(2))
                        .frame(width: UI.s(46))
                        .background {
                            if !below.isEmpty {
                                RoundedRectangle(cornerRadius: UI.s(12), style: .continuous)
                                    .fill(target?.aside == true ? Color.difAccent.opacity(0.18) : Color.difText.opacity(0.05))
                            }
                        }
                        .background(GeometryReader { proxy in
                            Color.clear
                                .onAppear { frames.aside = proxy.frame(in: .named(Self.space)) }
                                .onChange(of: proxy.frame(in: .named(Self.space))) { _, frame in frames.aside = frame }
                                .onDisappear { frames.aside = nil }
                        })
                        .padding(.top, below.isEmpty ? 0 : UI.s(6))
                    }
                }
                .frame(maxWidth: .infinity)
            }
            IconButton(symbol: "magnifyingglass", help: L("All Projects", "所有项目"), isActive: store.allProjectsShown, size: 12) { store.allProjectsShown.toggle() }
                .popover(isPresented: Bindable(store).allProjectsShown, arrowEdge: .trailing) {
                    AllProjectsList { store.allProjectsShown = false }.environment(store)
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

    private static let buttonHeight: CGFloat = 26

    /// How tall so many pictures are, with a margin above and below; in the upper part the line and the add button follow.
    private static func height(of count: Int, adds: Bool) -> CGFloat {
        let pictures = CGFloat(count) * UI.s(38) + CGFloat(max(0, count - 1)) * UI.s(6)
        let after = adds ? (count > 0 ? UI.s(6) + 1 + UI.s(4) + UI.s(6) : 0) + UI.s(28) : 0
        return (count > 0 || adds ? 8 : 0) + pictures + after
    }

    /// The heights of the two parts of the column, the pictures in use and the less used, given the room for both and
    /// what each would fill: when it is too little, both scroll, the less used in less than half of it.
    nonisolated static func heights(room: CGFloat, kept: CGFloat, aside: CGFloat) -> (kept: CGFloat, aside: CGFloat) {
        let aside = max(0, min(aside, max(room * 0.45, room - kept)))
        return (max(0, room - aside), aside)
    }

    /// The pictures of one part, scrolled when they do not fit.
    private func pictures(_ tabs: [TopTab], active: String?, unfolded: Bool, offers: AppStore.GroupOffers,
                          @ViewBuilder after: () -> some View) -> some View {
        let after = after()
        return ScrollViewReader { proxy in
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: UI.s(6)) {
                    ForEach(tabs) { tab in
                        ProjectRailItem(tab: tab, isActive: tab.key == active, isDragged: drag?.key == tab.key, offers: offers)
                            .id(tab.key)
                            .background(GeometryReader { proxy in
                                Color.clear
                                    .onAppear { frames.tabs[tab.key] = proxy.frame(in: .named(Self.space)) }
                                    .onChange(of: proxy.frame(in: .named(Self.space))) { _, frame in frames.tabs[tab.key] = frame }
                            })
                            // Pulled along the column, it moves there, or among the less used and out of them.
                            .simultaneousGesture(DragGesture(minimumDistance: 5, coordinateSpace: .named(Self.space))
                                .onChanged { value in
                                    if drag == nil { drag = RailDrag(key: tab.key, roots: tab.roots, aside: tab.aside, point: value.location) }
                                    drag?.point = value.location
                                }
                                .onEnded { _ in endDrag() })
                    }
                    after
                }
                .padding(.vertical, 4)
                .frame(maxWidth: .infinity)
            }
            .onAppear { if let active { proxy.scrollTo(active) } }
            .onChange(of: active) { _, key in
                guard let key else { return }
                withAnimation(.easeOut(duration: 0.15)) { proxy.scrollTo(key) }
            }
            // Unfolded, the others come in around the one on screen.
            .onChange(of: unfolded) { _, _ in if let active { proxy.scrollTo(active) } }
        }
    }

    /// The button of the less used: a click unfolds them over it or folds them away; a picture dropped on it is set
    /// aside.
    private func lessUsed(_ aside: [TopTab], unfolded: Bool, targeted: Bool) -> some View {
        let changes = aside.flatMap(\.projects).reduce(0) { $0 + $1.changedFiles.count }
        var help = aside.isEmpty ? L("Less used projects", "不常用的项目")
            : unfolded ? L("Fold the less used projects away · \(aside.count)", "收起不常用的项目 · \(aside.count) 个")
            : L("Show the less used projects · \(aside.count)", "展开不常用的项目 · \(aside.count) 个")
        help += "\n" + L("Drag icons here to set them aside, and back up to take them out", "把图标拖到这里就移到不常用，拖回上面就移出")
        if changes > 0 { help += "\n" + L("\(changes) changes in them", "其中共有 \(changes) 处改动") }
        return IconButton(symbol: "archivebox", help: help, isActive: targeted, size: 12) { if !aside.isEmpty { store.toggleRailLessUsed() } }
            .contextMenu {
                if !aside.isEmpty {
                    Button(unfolded ? L("Collapse", "收起") : L("Expand", "展开")) { store.toggleRailLessUsed() }
                    Button(L("Move All Out of Less Used", "全部移出不常用")) { store.bringAllBack() }
                }
            }
    }

    /// Where a dragged picture would go: past the top of the less used (their box, or only their button) among them, else
    /// above; there before the one whose middle is past the pointer. Folded, the less used have no order to put it in.
    private func dropTarget(for drag: RailDrag, kept: [TopTab], below: [TopTab], unfolded: Bool) -> (before: UUID?, y: CGFloat?, aside: Bool, ordered: Bool) {
        let box = frames.aside
        let aside = box.map { drag.point.y >= $0.minY - 4 } ?? false
        if aside, !unfolded { return (nil, nil, true, false) }
        let part = aside ? below : kept
        let next = part.first { tab in (frames.tabs[tab.key]?.midY ?? .infinity) > drag.point.y }
        let gap = UI.s(3)
        var y = next.flatMap { frames.tabs[$0.key].map { $0.minY - gap } } ?? part.last.flatMap { frames.tabs[$0.key].map { $0.maxY + gap } }
        // Scrolled, the picture may begin outside its part.
        if let at = y, let box { y = aside ? max(at, box.minY + 1) : min(at, box.minY - 2) }
        return (next?.roots.first, y, aside, true)
    }

    private func endDrag() {
        guard let drag else { return }
        let tabs = store.projectTabs, active = store.activeTab
        let unfolded = store.railLessUsed && tabs.contains(where: \.aside)
        let target = dropTarget(for: drag, kept: tabs.filter { !$0.aside }, below: tabs.filter { $0.aside && (unfolded || $0.key == active) }, unfolded: unfolded)
        self.drag = nil
        if drag.aside != target.aside { store.setAside(drag.key, target.aside) }
        if target.ordered, store.ordersProjectsByHand { store.moveProjects(drag.roots, before: target.before) }
    }
}

/// A picture being dragged along the column.
private struct RailDrag {
    let key: String
    let roots: [UUID]
    let aside: Bool
    var point: CGPoint
}

/// Where the pictures and the less used are in the column: read during a drag, kept out of SwiftUI's sight.
private final class RailFrames {
    var tabs: [String: CGRect] = [:]
    /// Their box, or only their button; nil while there is neither.
    var aside: CGRect?
}

/// One project or group: its picture, with a line around the one on screen, its number of changes in the corner.
private struct ProjectRailItem: View {
    let tab: TopTab
    let isActive: Bool
    let isDragged: Bool
    let offers: AppStore.GroupOffers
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
        .contextMenu { ProjectTabMenu(tab: tab, offers: offers) }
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
                .overlay {
                    if ProjectTree.isOwnGroup(tab.key) {
                        // Groups of the user's own (#180) are told apart by their names' letters.
                        Text(ProjectAvatar.initials(of: store.tabTitle(tab), 2)).font(.ui(size: 11, weight: .semibold, design: .rounded))
                    } else {
                        Image(systemName: "folder").font(.ui(size: 13, weight: .medium))
                    }
                }
                .foregroundStyle(Color.difText2)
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
            // Set off from the picture by what is around it: the box of the less used is a shade darker.
            .background(Capsule().stroke(Color.difText.opacity(tab.aside ? 0.05 : 0), lineWidth: 2.5))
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
