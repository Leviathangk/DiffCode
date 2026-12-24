import XCTest
@testable import DifKit

/// Next and Previous File, and the peek at where they would go that the pull past an end of the diff names.
@MainActor
final class StepFileTests: XCTestCase {
    private let files = ["a.txt", "b.txt", "src/c.txt"]

    /// A window of one folder, so nothing is saved to the user's list.
    private func makeStore(_ projects: [Project]) -> AppStore {
        let store = AppStore(single: SingleRepository(folder: URL(fileURLWithPath: "/nonexistent-dif"), roots: [], inRepository: false))
        store.projects = projects
        store.selectedProjectID = projects.first?.id
        return store
    }

    private func makeProject(_ path: String = "/nonexistent-dif/repo") -> Project {
        let project = Project(url: URL(fileURLWithPath: path))
        project.status = RepoStatus(changes: files.map { FileChange(path: $0, kind: .modified) })
        return project
    }

    /// Walks the whole list one way, checking each peek against where the step lands; returns the paths visited.
    private func walk(_ store: AppStore, _ delta: Int, selected: () -> String?) -> [String] {
        var visited: [String] = []
        while let next = store.peekFile(delta) {
            XCTAssertTrue(store.stepFile(delta))
            XCTAssertEqual(selected(), next)
            visited.append(next)
            if visited.count > 10 { break }
        }
        XCTAssertFalse(store.stepFile(delta), "the end of the list")
        return visited
    }

    func testChangesListPeeksWhereItSteps() {
        let project = makeProject()
        let store = makeStore([project])
        let order = ChangeTree.orderedFiles(changes: project.changes, flat: store.settings.flatList, filter: "", splitUnversioned: true)
            .map(\.path)
        // Nothing selected: the first file one way, the last the other.
        XCTAssertEqual(store.peekFile(1), order.first)
        XCTAssertEqual(store.peekFile(-1), order.last)
        project.collapsed = ["d:changes:src"]
        let selected = { project.selectedChangeID.map(ChangeRow.path(ofFileID:)) }
        XCTAssertEqual(walk(store, 1, selected: selected), order)
        XCTAssertNil(store.peekFile(1))
        XCTAssertFalse(project.collapsed.contains("d:changes:src"), "the folder of the file stepped to opens")
        XCTAssertEqual(walk(store, -1, selected: selected), order.reversed().dropFirst().map { $0 })
        XCTAssertNil(store.peekFile(-1))
        XCTAssertFalse(store.stepFile(-1))
        XCTAssertEqual(selected(), order.first)
    }

    func testComparisonPeeksWhereItSteps() {
        let project = makeProject()
        project.comparison = Comparison(target: "main", title: "main", forkPoint: false, base: "0000000")
        project.compareChanges = [FileChange(path: "x.txt", kind: .added), FileChange(path: "y.txt", kind: .deleted)]
        let store = makeStore([project])
        let selected = { project.compareSelectedID.map(ChangeRow.path(ofFileID:)) }
        XCTAssertEqual(walk(store, 1, selected: selected), ["x.txt", "y.txt"])
        XCTAssertEqual(walk(store, -1, selected: selected), ["x.txt"])
        XCTAssertNil(project.selectedChangeID, "the local changes' selection is left alone")
    }

    func testLogPeeksWhereItSteps() {
        let project = makeProject()
        project.tab = .log
        project.commitFiles = [FileChange(path: "m.txt", kind: .modified), FileChange(path: "n.txt", kind: .modified)]
        project.selectedCommitFileID = ChangeRow.fileID("m.txt")
        let store = makeStore([project])
        XCTAssertNil(store.peekFile(-1))
        XCTAssertFalse(store.stepFile(-1))
        let selected = { project.selectedCommitFileID.map(ChangeRow.path(ofFileID:)) }
        XCTAssertEqual(walk(store, 1, selected: selected), ["n.txt"])
    }

    func testGroupPeeksAcrossRepositories() {
        let first = makeProject("/nonexistent-dif/group/one")
        let second = makeProject("/nonexistent-dif/group/two")
        second.status = RepoStatus(changes: [FileChange(path: "z.txt", kind: .modified)])
        let store = makeStore([first, second])
        store.projectGroups = ["/nonexistent-dif/group"]
        store.selectedGroup = "/nonexistent-dif/group"
        XCTAssertNotNil(store.groupInView)
        let headers = [GroupChangeTree.headerID(first.id), GroupChangeTree.headerID(second.id)]
        store.groupFolded = Set(headers)
        first.collapsed = ["d:changes:src"]
        let visited = walk(store, 1) { store.currentProject?.selectedChangeID.map(ChangeRow.path(ofFileID:)) }
        XCTAssertEqual(visited.count, 4)
        XCTAssertEqual(visited.last, "z.txt")
        XCTAssertEqual(store.currentProject?.id, second.id, "stepping moved on to the second repository")
        XCTAssertTrue(store.groupFolded.isDisjoint(with: headers), "the folded repositories stepped into open")
        XCTAssertFalse(first.collapsed.contains("d:changes:src"), "the folder of the file stepped to opens")
        XCTAssertNotNil(store.peekFile(-1))
    }

    /// Browsing a file the changes list does not hold steps through the files the tree shows.
    func testBrowsedFilePeeksWhereItStepsThroughTheTree() async throws {
        let repo = FileManager.default.temporaryDirectory.appendingPathComponent("step-file-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: repo) }
        for path in ["a.txt", "docs/guide.md", "src/c.txt", "z.txt"] {
            let url = repo.appendingPathComponent(path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data("\(path)\n".utf8).write(to: url)
        }
        try git(in: repo, "init", "-q", "-b", "main")
        try git(in: repo, "add", "-A")
        try git(in: repo, "commit", "-q", "-m", "Start")

        let project = Project(url: repo)
        // Nothing changed: whatever is browsed, the changes list does not hold it.
        project.status = RepoStatus(changes: [])
        project.hasLoaded = true
        project.treeExpanded = ["docs", "src"]
        project.loadTree()
        let deadline = Date().addingTimeInterval(10)
        while project.treeRows().isEmpty, Date() < deadline { try await Task.sleep(nanoseconds: 20_000_000) }
        let order = project.treeRows().filter { !$0.isDirectory }.map(\.path)
        XCTAssertEqual(Set(order), ["a.txt", "docs/guide.md", "src/c.txt", "z.txt"])

        let store = makeStore([project])
        project.browsedPath = order.first
        let selected = { project.browsedPath }
        XCTAssertEqual(walk(store, 1, selected: selected), Array(order.dropFirst()))
        XCTAssertEqual(project.treeSelectedID, order.last.map(TreeRow.fileID))
        XCTAssertNil(store.peekFile(1))
        XCTAssertEqual(walk(store, -1, selected: selected), order.reversed().dropFirst().map { $0 })
        XCTAssertNil(store.peekFile(-1))
    }

    private func git(in repo: URL, _ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = repo
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    func testNoProjectPeeksNothing() {
        let store = makeStore([])
        XCTAssertNil(store.peekFile(1))
        XCTAssertNil(store.peekFile(-1))
        XCTAssertFalse(store.stepFile(1))
    }
}
