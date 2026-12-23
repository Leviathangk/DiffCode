import XCTest
@testable import DifKit

/// The Git graph docked over the list and the viewer (#165), and the file tree as a tab of the list (#167). Both are off
/// until chosen.
final class DockedGraphTests: XCTestCase {
    private var folder: URL!
    private var store: AppStore!

    @MainActor override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("diffcode-docked-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        reset()
    }

    @MainActor override func tearDown() async throws {
        reset()
        store.projects.forEach { $0.stopWatching() }
        store.closeDown()
        store = nil
        try? FileManager.default.removeItem(at: folder)
    }

    @MainActor private func reset() {
        store.settings.treeInList = false
        store.settings.graphFolded = false
        store.settings.gitGraphBranches = true
        store.settings.layout = .standard
        store.settings.graphHeight = WindowLayout.SizeKey.graphHeight.defaultValue
        store.graphVisible = false
        store.sidebarVisible = true
        store.listVisible = true
        store.viewerVisible = true
        store.settings.save()
    }

    /// A repository with `commits` commits on main and a file not committed yet, its project on the store's list.
    @MainActor private func project(_ name: String, commits: Int = 3) async throws -> Project {
        let root = folder.appendingPathComponent(name)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        for line in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                     ["config", "commit.gpgsign", "false"]] {
            _ = try await Git.run(line, in: root)
        }
        for number in 1...commits { _ = try await Git.run(["commit", "-q", "--allow-empty", "-m", "\(name) \(number)"], in: root) }
        try "draft\n".write(to: root.appendingPathComponent("notes.md"), atomically: true, encoding: .utf8)
        let project = Project(url: root)
        store.addInstalled(project)
        return project
    }

    @MainActor private func waitUntil(_ what: String, _ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("timed out: \(what)", file: file, line: line)
    }

    @MainActor private var subjects: [String] { store.gitGraph.rows.map(\.commit.subject) }

    // MARK: The graph

    @MainActor func testTheGraphIsPinnedFoldedAndFollowsTheProject() async throws {
        let shop = try await project("shop"), blog = try await project("blog", commits: 2)
        store.select(shop)
        try await waitUntil("the first look") { shop.hasLoaded && blog.hasLoaded }
        XCTAssertFalse(store.shownRegions.contains(.graph), "until it is asked for")
        XCTAssertEqual(store.drawnRegions, WindowLayout.Region.usual)

        store.toggleGraph()
        XCTAssertTrue(store.graphDocked && store.graphIsOpen && store.settings.graphVisible)
        try await waitUntil("shop's commits") { subjects == ["shop 3", "shop 2", "shop 1"] }

        store.select(blog)
        XCTAssertEqual(store.gitGraph.projectID, blog.id)
        XCTAssertEqual(subjects, [], "never the other project's")
        try await waitUntil("blog's commits") { subjects == ["blog 2", "blog 1"] }

        // Folded it keeps its row and nothing else, and unfolds as tall as it was.
        store.dragGraph(to: 410, from: 300)
        store.setGraphFolded(true)
        XCTAssertTrue(store.graphDocked && !store.graphIsOpen)
        XCTAssertEqual(subjects, [])
        XCTAssertEqual(store.layoutShape.rect(.graph)?.height, CGFloat(WindowLayout.viewerHeader))
        store.select(shop)
        XCTAssertEqual(subjects, [], "nothing is read for a folded graph")
        store.toggleGitGraph()
        XCTAssertTrue(store.graphIsOpen, "its shortcut opens it, in its place")
        XCTAssertNil(store.popup)
        XCTAssertEqual(store.layoutShape.rect(.graph)?.height, 410)
        try await waitUntil("shop's commits again") { subjects == ["shop 3", "shop 2", "shop 1"] }

        // Dragged to little more than its row it folds too, and keeps the height it had before.
        for height in [300.0, 180, 60] { store.dragGraph(to: height, from: 410) }
        XCTAssertTrue(store.graphFolded)
        XCTAssertEqual(store.settings.graphHeight, 410)
        store.dragGraph(to: 60, from: WindowLayout.viewerHeader)
        XCTAssertEqual(store.settings.graphHeight, 410)
        store.dragGraph(to: 200, from: WindowLayout.viewerHeader)
        XCTAssertFalse(store.graphFolded)
        XCTAssertEqual(store.settings.graphHeight, 200)

        store.toggleGraph()
        XCTAssertFalse(store.graphDocked || store.settings.graphVisible)
        XCTAssertEqual(subjects, [])
        store.toggleGitGraph()
        XCTAssertEqual(store.popup, .gitGraph, "it drops down again")

        // From there the pin docks it, with what it shows.
        try await waitUntil("the dropdown's commits") { subjects.count == 3 }
        store.toggleGraph()
        XCTAssertNil(store.popup)
        XCTAssertTrue(store.graphIsOpen)
        XCTAssertEqual(subjects.count, 3)
    }

    /// Alone or with nothing below it, there is nothing to fold it for.
    @MainActor func testAGraphWithNothingUnderItDoesNotFold() async throws {
        let shop = try await project("shop")
        store.select(shop)
        store.toggleGraph()
        store.setGraphFolded(true)
        XCTAssertTrue(store.graphFolded)
        store.showAlone(.graph)
        XCTAssertEqual(store.shownRegions, [.graph])
        XCTAssertFalse(store.graphFolded || store.canFoldGraph)
        store.showAlone(.graph)
        XCTAssertEqual(store.shownRegions, [.sidebar, .list, .viewer, .graph], "back to what showed before")
        XCTAssertTrue(store.graphFolded)
        // The diff alone leaves out the graph, and brings it back.
        store.toggleMaximizeViewer()
        XCTAssertEqual(store.shownRegions, [.viewer])
        store.toggleMaximizeViewer()
        XCTAssertTrue(store.graphDocked)
    }

    /// A commit made elsewhere, in a terminal say, comes on top; what is picked stays picked.
    @MainActor func testADockedGraphShowsNewCommitsAndKeepsWhatIsPicked() async throws {
        let shop = try await project("shop")
        store.select(shop)
        try await waitUntil("the first look") { shop.hasLoaded }
        store.toggleGraph()
        let graph = store.gitGraph
        try await waitUntil("shop's commits") { subjects.count == 3 && !graph.refs.isEmpty }
        let second = graph.rows[1].id
        graph.selectedCommitID = second

        _ = try await Git.run(["commit", "-q", "--allow-empty", "-m", "shop 4"], in: shop.url)
        try await waitUntil("the new commit") { subjects.first == "shop 4" }
        XCTAssertEqual(subjects.count, 4)
        XCTAssertEqual(graph.selectedCommitID, second)

        // A commit checked out moves no branch.
        _ = try await Git.run(["checkout", "-q", "--detach", second], in: shop.url)
        try await waitUntil("HEAD on the commit") { graph.rows.first { $0.id == second }?.commit.refs.contains("HEAD") == true }

        // The one picked is gone: the one HEAD is at takes its place.
        _ = try await Git.run(["checkout", "-q", "main"], in: shop.url)
        try await waitUntil("main again") { graph.rows.first?.commit.refs.contains { $0.hasPrefix("HEAD -> ") } == true }
        graph.selectedCommitID = graph.rows[0].id
        _ = try await Git.run(["commit", "-q", "--amend", "--allow-empty", "-m", "shop 4, said better"], in: shop.url)
        try await waitUntil("the amended commit") { subjects.first == "shop 4, said better" }
        XCTAssertEqual(subjects.count, 4)
        XCTAssertEqual(graph.selectedCommitID, graph.rows[0].id)
    }

    /// A change that comes while the commits are being read is not lost: they are read once more.
    @MainActor func testAChangeWhileTheGraphIsReadIsNotMissed() async throws {
        let shop = try await project("shop")
        store.select(shop)
        store.toggleGraph()
        let graph = store.gitGraph
        try await waitUntil("shop's commits") { subjects.count == 3 }
        try await waitUntil("a quiet graph") { !graph.isLoading }
        shop.stopWatching()
        graph.reload()
        XCTAssertTrue(graph.isLoading)
        graph.refreshIfMoved()
        _ = try await Git.run(["commit", "-q", "--allow-empty", "-m", "shop 4"], in: shop.url)
        try await waitUntil("the new commit") { subjects.first == "shop 4" }
    }

    @MainActor func testTheBranchesHideOrGiveWayInANarrowGraph() {
        XCTAssertNil(GitGraphPanel.branchesWidth(shown: false, chosen: 300, panel: 1200))
        XCTAssertNotNil(GitGraphPanel.branchesWidth(chosen: nil, panel: UI.s(420)))
        XCTAssertNil(GitGraphPanel.branchesWidth(chosen: nil, panel: UI.s(380)))
        XCTAssertEqual(GraphColumns.fitting(UI.s(700)), GraphColumns())
        XCTAssertEqual(GraphColumns.fitting(UI.s(500)), GraphColumns(hash: false))
        XCTAssertEqual(GraphColumns.fitting(UI.s(300)), GraphColumns(author: false, date: false, hash: false))
    }

    // MARK: The file tree as a tab

    @MainActor func testTheFileTreeMovesBetweenTheSidebarAndTheList() async throws {
        let shop = try await project("shop")
        store.select(shop)
        try await waitUntil("the first look") { shop.hasLoaded }
        XCTAssertTrue(store.treeShows)
        XCTAssertFalse(store.showsFilesTab(shop))

        store.setTreeInList(true)
        XCTAssertTrue(store.showsFilesTab(shop) && store.treeShows, "it shows where it went")
        store.setTab(.changes)
        XCTAssertFalse(store.showsFilesTab(shop) || store.treeShows)
        XCTAssertEqual(shop.tab, .changes)
        // ⌘1 brings it up, also with the list hidden.
        store.listVisible = false
        XCTAssertFalse(store.treeShows)
        store.toggleFileTree()
        XCTAssertTrue(store.listVisible && store.showsFilesTab(shop))
        // Whatever brings the Log or Changes up puts it away, the tab under it too.
        shop.tab = .changes
        XCTAssertFalse(store.showsFilesTab(shop))
        store.focusTree()
        store.showHistory(HistoryFilter(path: "notes.md", lines: nil), in: shop)
        XCTAssertEqual(shop.tab, .log)
        XCTAssertFalse(store.showsFilesTab(shop))
        // Locating a file goes to the tree, wherever that is.
        store.locateInTree()
        XCTAssertTrue(store.showsFilesTab(shop))
        // With the sidebar hidden, too: the tab is no part of it.
        store.sidebarVisible = false
        XCTAssertTrue(store.treeShows)

        store.setTreeInList(false)
        XCTAssertTrue(store.sidebarVisible && store.treeShows)
        XCTAssertFalse(store.showsFilesTab(shop))
    }

    /// The viewer goes from a file picked in the tree to what the tab picked shows, though the tab under it was that one.
    @MainActor func testLeavingTheFilesTabShowsTheListsOwnFileAgain() async throws {
        let shop = try await project("shop")
        try "one\n".write(to: shop.url.appendingPathComponent("a.txt"), atomically: true, encoding: .utf8)
        _ = try await Git.run(["add", "a.txt"], in: shop.url)
        _ = try await Git.run(["commit", "-q", "-m", "Add a", "--", "a.txt"], in: shop.url)
        store.select(shop)
        try await waitUntil("the changes") { shop.changes.map(\.path) == ["notes.md"] }
        store.setTreeInList(true)
        store.browse("a.txt", in: shop, line: nil)
        XCTAssertEqual(store.viewer.request?.path, "a.txt")
        store.setTab(.changes)
        XCTAssertNil(shop.browsedPath)
        try await waitUntil("the changed file") { store.viewer.request?.path == "notes.md" }
    }
}
