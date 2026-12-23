import XCTest
@testable import DifKit

/// Going from project to project and back (#162): the branches the Git graph has read of each are there at once the next
/// time, while they are read anew.
final class GraphBranchesTests: XCTestCase {
    private var folder: URL!
    private var store: AppStore!

    @MainActor override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("diffcode-graph-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
    }

    @MainActor override func tearDown() async throws {
        store.closeDown()
        store = nil
        try? FileManager.default.removeItem(at: folder)
    }

    /// Repository `name` with a remote, a commit that is not pushed, and `checkedOut` beside main.
    private func repository(_ name: String, checkedOut: String) async throws -> URL {
        let root = folder.appendingPathComponent(name)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        _ = try await Git.run(["init", "-q", "--bare", "-b", "main", "\(name).git"], in: folder)
        for line in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                     ["config", "commit.gpgsign", "false"], ["commit", "-q", "--allow-empty", "-m", "Start"],
                     ["remote", "add", "origin", "../\(name).git"], ["push", "-q", "origin", "main"],
                     ["checkout", "-q", "-b", checkedOut], ["commit", "-q", "--allow-empty", "-m", "Not pushed"]] {
            _ = try await Git.run(line, in: root)
        }
        return root
    }

    @MainActor private func twoProjects() async throws -> (shop: Project, blog: Project) {
        let shop = Project(url: try await repository("shop", checkedOut: "feature/cart"))
        let blog = Project(url: try await repository("blog", checkedOut: "drafts"))
        store.projects = [shop, blog]
        return (shop, blog)
    }

    @MainActor private var localBranches: [String] {
        store.gitGraph.refs.filter { $0.kind == .local }.map(\.shortName).sorted()
    }

    @MainActor private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("timed out", file: file, line: line)
    }

    @MainActor func testEachProjectsBranchesAreKeptForTheNextTime() async throws {
        let (shop, blog) = try await twoProjects()
        let graph = store.gitGraph
        graph.prepare(for: shop)
        XCTAssertEqual(localBranches, [], "never read before")
        try await waitUntil { localBranches == ["feature/cart", "main"] && graph.unpushed.count == 1 }
        graph.release()
        graph.prepare(for: blog)
        XCTAssertEqual(localBranches, [])
        XCTAssertTrue(graph.unpushed.isEmpty && graph.remoteURLs.isEmpty && graph.checkedOut.isEmpty)
        try await waitUntil { localBranches == ["drafts", "main"] }
        graph.release()

        _ = try await Git.run(["branch", "search"], in: shop.url)
        graph.prepare(for: shop)
        XCTAssertEqual(localBranches, ["feature/cart", "main"])
        XCTAssertEqual(graph.unpushed.count, 1)
        XCTAssertNotNil(graph.remoteURLs["origin"])
        XCTAssertTrue(graph.checkedOut.contains("refs/heads/feature/cart"))
        XCTAssertTrue(graph.expandedPaths.contains("local:feature"), "open where the current branch is, as when it has just been read")
        try await waitUntil { localBranches == ["feature/cart", "main", "search"] }
        graph.release()
        graph.prepare(for: blog)
        XCTAssertEqual(localBranches, ["drafts", "main"])
    }

    /// Closed before its branches were read: they are read on and there the next time. Another project's graph opened
    /// meanwhile never shows them.
    @MainActor func testBranchesStillBeingReadAreForTheirOwnProjectAlone() async throws {
        let (shop, blog) = try await twoProjects()
        let graph = store.gitGraph
        graph.prepare(for: shop)
        graph.release()
        graph.prepare(for: blog)
        for _ in 0..<500 {
            XCTAssertFalse(localBranches.contains("feature/cart"), "shop's branches in blog's graph")
            if localBranches == ["drafts", "main"], !graph.unpushed.isEmpty { break }
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        XCTAssertEqual(localBranches, ["drafts", "main"])
        graph.release()
        graph.prepare(for: shop)
        graph.release()
        try await waitUntil { localBranches == ["feature/cart", "main"] }
    }

    @MainActor func testTheBranchesOfTheProjectsLookedAtLastAreKept() {
        let projects = (1...13).map { Project(url: folder.appendingPathComponent("p\($0)")) }
        store.projects = projects
        let graph = store.gitGraph
        func number(_ id: UUID) -> Int { (projects.firstIndex { $0.id == id } ?? -1) + 1 }
        for (index, project) in projects.enumerated() {
            graph.prepare(for: project)
            XCTAssertEqual(graph.refs, [])
            graph.refs = [GitRef(name: "refs/heads/b\(index + 1)", shortName: "b\(index + 1)", kind: .local, target: "abc", date: Date())]
        }
        XCTAssertEqual(graph.keptProjects.map(number), Array(3...12))
        graph.prepare(for: projects[4])
        XCTAssertEqual(localBranches, ["b5"])
        XCTAssertEqual(graph.keptProjects.map(number), [3, 4, 6, 7, 8, 9, 10, 11, 12, 13])
        // A project that has left the list.
        store.projects.removeAll { $0.id == projects[3].id }
        graph.prepare(for: projects[2])
        XCTAssertEqual(localBranches, ["b3"])
        XCTAssertEqual(graph.keptProjects.map(number), [6, 7, 8, 9, 10, 11, 12, 13, 5])
    }
}
