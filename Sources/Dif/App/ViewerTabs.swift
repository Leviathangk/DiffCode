import AppKit

/// A file kept open above the viewer (#120), as an editor's tab: each project has its own. One of them, the preview tab,
/// shows what is picked in a list and is replaced by the next pick; a double-click, or typing in it, keeps it open.
struct ViewerTab: Identifiable, Equatable {
    let id: UUID
    var content: Content
    /// What it showed last, for its name while it is not on screen.
    var request: DiffRequest
    /// Kept open: a pick in a list goes to the preview tab rather than this one.
    var pinned: Bool
    /// Where it was scrolled to when it was left.
    var origin: CGPoint?

    init(id: UUID = UUID(), request: DiffRequest, pinned: Bool) {
        self.id = id
        self.content = Content(request)
        self.request = request
        self.pinned = pinned
    }

    /// What a tab follows.
    enum Content: Equatable {
        /// The working tree's file: a diff while it has local changes, the file itself once it has none, as a file
        /// opened from the tree is followed. A file in conflict too, its left side as the conflict bar picks.
        case live(String)
        /// A staged change (#35), HEAD against what the index has now.
        case staged(String)
        /// Exactly this: a commit's change to the file, a comparison's, the file as a commit has it (#119).
        case fixed(DiffRequest)

        init(_ request: DiffRequest) {
            switch request.source {
            case .file: self = .live(request.path)
            case .worktree: self = request.isAgainstHead || request.kind == .conflicted ? .live(request.path) : .fixed(request)
            case .staged: self = .staged(request.path)
            case .commit, .revision, .folders: self = .fixed(request)
            }
        }

        /// The same thing as `request` shows, whitespace and the index's state aside.
        func matches(_ request: DiffRequest) -> Bool {
            switch (self, Content(request)) {
            case (.fixed(let a), .fixed(let b)):
                return a.root == b.root && a.path == b.path && a.oldPath == b.oldPath && a.source == b.source
            case (let a, let b):
                return a == b
            }
        }

        var path: String {
            switch self {
            case .live(let path), .staged(let path): return path
            case .fixed(let request): return request.path
            }
        }
    }

    /// The commit whose version it shows, for the "@ 2e76078" after its name.
    var commit: String? { request.commitShown }

    /// What the tabs are called: their file's name, and where two of them share a name, the folder each is in
    /// ("Cart.kt · cart"), as an editor tells them apart.
    static func names(_ tabs: [ViewerTab]) -> [UUID: (name: String, folder: String?)] {
        var result: [UUID: (String, String?)] = [:]
        let names = tabs.map { ($0.request.path as NSString).lastPathComponent }
        for (index, tab) in tabs.enumerated() {
            let path = tab.request.path
            let clashing = tabs.indices.filter { $0 != index && names[$0] == names[index] && tabs[$0].request.path != path }
            guard !clashing.isEmpty else {
                result[tab.id] = (names[index], nil)
                continue
            }
            // The nearest folder that tells it from the others; the whole of its folder when none does.
            let folders = (path as NSString).deletingLastPathComponent.split(separator: "/").map(String.init)
            let others = clashing.map { (tabs[$0].request.path as NSString).deletingLastPathComponent.split(separator: "/").map(String.init) }
            var folder = folders.joined(separator: "/")
            for depth in 1...max(1, folders.count) where depth <= folders.count {
                let mine = folders.suffix(depth).joined(separator: "/")
                if others.allSatisfy({ $0.suffix(depth).joined(separator: "/") != mine }) {
                    folder = mine
                    break
                }
            }
            result[tab.id] = (names[index], folder.isEmpty ? "/" : folder)
        }
        return result
    }
}

extension Project {
    var activeTabIndex: Int? { activeTabID.flatMap { id in viewerTabs.firstIndex { $0.id == id } } }
    var activeTab: ViewerTab? { activeTabIndex.map { viewerTabs[$0] } }
    /// The tab a pick in a list replaces, when there is one.
    var previewTab: ViewerTab? { viewerTabs.first { !$0.pinned } }
    var previewIsActive: Bool { activeTab.map { !$0.pinned } ?? false }

    /// What the lists picked is on screen: the preview tab has it, made after the tab on screen when there was none.
    func notePreview(_ request: DiffRequest) {
        if let index = viewerTabs.firstIndex(where: { !$0.pinned }) {
            if viewerTabs[index].request != request {
                viewerTabs[index].content = ViewerTab.Content(request)
                viewerTabs[index].request = request
                viewerTabs[index].origin = nil
            }
            if activeTabID != viewerTabs[index].id { activeTabID = viewerTabs[index].id }
        } else {
            let tab = ViewerTab(request: request, pinned: false)
            viewerTabs.insert(tab, at: activeTabIndex.map { $0 + 1 } ?? viewerTabs.count)
            activeTabID = tab.id
        }
    }

    /// The lists picked nothing to show: the preview tab goes.
    func dropPreview() {
        guard let index = viewerTabs.firstIndex(where: { !$0.pinned }) else { return }
        if activeTabID == viewerTabs[index].id { activeTabID = nil }
        viewerTabs.remove(at: index)
    }

    /// A tab kept open that shows what `request` does.
    func keptTab(showing request: DiffRequest) -> ViewerTab? {
        guard request.root == url else { return nil }
        return viewerTabs.first { $0.pinned && $0.content.matches(request) }
    }

    /// Keeps `id` open: picks go to a preview tab of their own from now on.
    func pinTab(_ id: UUID) {
        guard let index = viewerTabs.firstIndex(where: { $0.id == id }), !viewerTabs[index].pinned else { return }
        viewerTabs[index].pinned = true
        // What it shows stays, the lists' next pick aside.
        if activeTabID == id { followsList = false }
    }

    /// Makes `id` the preview tab again: the preview tab it had goes.
    func unpinTab(_ id: UUID) {
        guard let index = viewerTabs.firstIndex(where: { $0.id == id }), viewerTabs[index].pinned else { return }
        if let other = viewerTabs.firstIndex(where: { !$0.pinned }) {
            if activeTabID == viewerTabs[other].id { activeTabID = id; followsList = false }
            viewerTabs.remove(at: other)
        }
        if let index = viewerTabs.firstIndex(where: { $0.id == id }) { viewerTabs[index].pinned = false }
    }

    /// Takes the tab away from the row. When it was on screen, the one after it (or else before it) is, as an editor
    /// does; nil when it was the last one.
    @discardableResult
    func removeTab(_ id: UUID) -> UUID? {
        guard let index = viewerTabs.firstIndex(where: { $0.id == id }) else { return activeTabID }
        viewerTabs.remove(at: index)
        guard activeTabID == id else { return activeTabID }
        activeTabID = viewerTabs.isEmpty ? nil : viewerTabs[min(index, viewerTabs.count - 1)].id
        if activeTabID != nil { followsList = false }
        return activeTabID
    }

    /// A file of the working tree moved or was renamed (#81): its tabs follow it.
    func moveTabs(_ moved: (String) -> String?) {
        for index in viewerTabs.indices {
            switch viewerTabs[index].content {
            case .live(let path):
                if let now = moved(path) {
                    viewerTabs[index].content = .live(now)
                    viewerTabs[index].request.path = now
                    viewerTabs[index].request.oldPath = nil
                }
            case .staged(let path):
                if let now = moved(path) {
                    viewerTabs[index].content = .live(now)
                    viewerTabs[index].request.path = now
                }
            case .fixed:
                break
            }
        }
    }
}

extension AppStore {
    /// How the file a tab follows shows now; nil when it is gone from the working tree.
    private func request(for tab: ViewerTab, in project: Project) -> DiffRequest? {
        switch tab.content {
        case .live(let path):
            // The half in the working tree, in the staging-area mode (#35).
            if !(project.tab == .changes && project.comparison != nil),
               let change = project.changes.first(where: { $0.path == path && $0.stage != .staged }) {
                return project.request(for: change, ignoreWhitespace: settings.ignoreWhitespace)
            }
            let request = worktreeRequest(for: path, in: project)
            if request.source == .file, !project.isRemote,
               !FileManager.default.fileExists(atPath: project.url.appendingPathComponent(path).path) {
                return nil
            }
            return request
        case .staged(let path):
            if let change = project.changes.first(where: { $0.path == path && $0.stage == .staged }) {
                return project.request(for: change, ignoreWhitespace: settings.ignoreWhitespace)
            }
            // Committed, or taken out of the index: what the working tree has.
            return request(for: ViewerTab(request: DiffRequest(root: project.url, path: path, oldPath: nil, kind: nil, source: .file),
                                          pinned: true), in: project)
        case .fixed(var request):
            switch request.source {
            case .worktree, .staged, .commit: request.ignoreWhitespace = settings.ignoreWhitespace
            case .file, .revision, .folders: break
            }
            return request
        }
    }

    /// Shows the tab chosen on its own (not the lists' pick): kept open, or the preview tab clicked.
    func showActiveTab(_ project: Project, line: Int? = nil) {
        guard let index = project.activeTabIndex else {
            viewer.clear()
            return
        }
        let tab = project.viewerTabs[index]
        guard let request = request(for: tab, in: project) else {
            // Deleted and committed, or gone with a checkout: nothing left to show.
            closeTab(tab.id, in: project)
            return
        }
        let base: String?
        if case .worktree(let b) = request.source, !request.isAgainstHead, request.kind != .conflicted { base = b } else { base = project.status.headOID }
        viewer.setBaseStamp(base)
        if request == viewer.request {
            if let line { viewer.open(request, line: line) }
            viewer.reloadIfStale(base: base)
        } else {
            // Back where it was left; the same file again (its changes went, or came) where it is now.
            let sameFile = viewer.request?.root == request.root && viewer.request?.path == request.path
            viewer.open(request, line: line, preserveScroll: sameFile && tab.origin == nil && line == nil,
                        origin: line == nil ? tab.origin : nil)
        }
        if project.viewerTabs.indices.contains(index), project.viewerTabs[index].id == tab.id {
            project.viewerTabs[index].request = request
            project.viewerTabs[index].origin = nil
        }
        // The lists' highlight follows the file on screen, quietly: not the Log's, which would load another commit.
        switch request.source {
        case .worktree, .staged, .file: markInChanges(request.path, in: project)
        case .commit, .revision, .folders: break
        }
        follow(request.path, in: project)
    }

    /// In the lists' part of the viewer's sync: a tab kept open that shows the same takes it, rather than the preview
    /// tab showing it twice. True when one did.
    func keptTabTakes(_ request: DiffRequest, in project: Project, line: Int? = nil) -> Bool {
        guard project.followsList, let tab = project.keptTab(showing: request) else { return false }
        project.followsList = false
        project.activeTabID = tab.id
        showActiveTab(project, line: line)
        return true
    }

    /// What the lists picked went on screen: into the preview tab.
    func notePreview(in project: Project) {
        guard project.followsList, !viewer.isStandalone, let request = viewer.request, request.root == project.url else { return }
        project.notePreview(request)
    }

    /// The lists picked nothing to show.
    func clearFollowed(_ project: Project) {
        viewer.clear()
        if project.followsList { project.dropPreview() }
    }

    // MARK: Using the tabs

    /// A tab clicked: it goes on screen as it is, whatever the lists have picked.
    func activateTab(_ id: UUID, in project: Project) {
        guard project.viewerTabs.contains(where: { $0.id == id }) else { return }
        if project.activeTabID == id, !project.followsList { return }
        if project.activeTabID == id, project.followsList, project.previewIsActive { return }
        guard viewer.saveEdits() else { return }
        project.followsList = false
        project.activeTabID = id
        project.viewerClosed = false
        if project.id == selectedProjectID { syncViewer() }
    }

    /// Keeps a tab open (a double-click on it, or on the row of its file): picks go to a preview tab of their own.
    func pinTab(_ id: UUID, in project: Project) {
        project.pinTab(id)
    }

    func unpinTab(_ id: UUID, in project: Project) {
        project.unpinTab(id)
        if project.id == selectedProjectID, !project.followsList { syncViewer() }
    }

    /// The preview tab on screen is kept open: a double-click on a file's row, or typing in it.
    func pinPreview() {
        guard let project = currentProject, !viewer.isStandalone, let tab = project.activeTab, !tab.pinned,
              viewer.request?.root == project.url else { return }
        project.pinTab(tab.id)
    }

    /// Closes a tab. The one on screen gives way to its neighbour; the last one leaves the viewer empty until a file
    /// is picked again (#87).
    func closeTab(_ id: UUID, in project: Project) {
        guard project.viewerTabs.contains(where: { $0.id == id }) else { return }
        let onScreen = project.activeTabID == id && project.id == selectedProjectID
        if onScreen, !viewer.saveEdits() { return }
        if project.viewerTabs.count == 1 {
            project.viewerTabs = []
            project.activeTabID = nil
            if onScreen {
                viewerClosed(project)
                viewer.clear()
            }
            project.followsList = true
            return
        }
        let wasActive = project.activeTabID == id
        project.removeTab(id)
        if wasActive, project.id == selectedProjectID { syncViewer() }
    }

    func closeOtherTabs(_ id: UUID, in project: Project) {
        guard project.viewerTabs.contains(where: { $0.id == id }) else { return }
        let wasActive = project.activeTabID == id
        if !wasActive, project.id == selectedProjectID, !viewer.saveEdits() { return }
        project.viewerTabs.removeAll { $0.id != id }
        if !wasActive {
            project.activeTabID = id
            project.followsList = false
            if project.id == selectedProjectID { syncViewer() }
        }
    }

    func closeTabsToTheRight(_ id: UUID, in project: Project) {
        guard let index = project.viewerTabs.firstIndex(where: { $0.id == id }) else { return }
        let right = project.viewerTabs[(index + 1)...].map(\.id)
        guard !right.isEmpty else { return }
        let activeGoes = project.activeTabID.map { right.contains($0) } ?? false
        if activeGoes, project.id == selectedProjectID, !viewer.saveEdits() { return }
        project.viewerTabs.removeAll { right.contains($0.id) }
        if activeGoes {
            project.activeTabID = id
            project.followsList = false
            if project.id == selectedProjectID { syncViewer() }
        }
    }

    func closeAllTabs(in project: Project) {
        guard !project.viewerTabs.isEmpty else { return }
        if project.id == selectedProjectID {
            guard viewer.saveEdits() else { return }
            project.viewerTabs = []
            project.activeTabID = nil
            project.followsList = true
            if viewer.request != nil {
                viewerClosed(project)
                viewer.clear()
            }
        } else {
            project.viewerTabs = []
            project.activeTabID = nil
            project.followsList = true
        }
    }

    /// ⌃⇥ means something now: a terminal has the keyboard, or there are tabs to step through.
    var canStepTabs: Bool {
        if terminals.focused != nil { return true }
        guard let project = currentProject, !viewer.isStandalone else { return false }
        return project.viewerTabs.count > 1
    }

    /// Next Tab (1) or Previous Tab (-1): round the row, from the last to the first.
    func stepTab(_ delta: Int) {
        guard let project = currentProject, !viewer.isStandalone, project.viewerTabs.count > 1 else { return }
        let count = project.viewerTabs.count
        let index = project.activeTabIndex.map { ($0 + delta + count) % count } ?? (delta > 0 ? 0 : count - 1)
        activateTab(project.viewerTabs[index].id, in: project)
    }

    /// Where the viewer was scrolled in what it is leaving: kept in that file's tab, for when it comes back.
    func noteTabOrigin(_ request: DiffRequest, _ origin: CGPoint) {
        guard let project = projects.first(where: { $0.url == request.root }),
              let index = project.viewerTabs.firstIndex(where: { $0.request == request }) else { return }
        project.viewerTabs[index].origin = origin
    }

    /// The tab's file, picked in the tree with its folders opened.
    func revealTabInTree(_ tab: ViewerTab, in project: Project) {
        if !sidebarVisible { sidebarVisible = true }
        if project.revealInTree(tab.request.path, flash: true) {
            focusTree()
        } else {
            showToast(L("This file is not in the working tree", "这个文件不在当前工作区里"))
        }
    }
}
