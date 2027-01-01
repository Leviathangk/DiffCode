import XCTest
@testable import DifKit

@MainActor
final class QuickOpenProjectTests: XCTestCase {
    private var folder: URL!
    private var store: AppStore!
    private var model: QuickOpenModel { store.quickOpen }

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
    }

    override func tearDown() async throws {
        store = nil
        try? FileManager.default.removeItem(at: folder)
    }

    /// A repository at `path` with these files in it.
    private func repository(_ path: String, _ files: [String] = []) throws -> Project {
        let root = folder.appendingPathComponent(path)
        for file in files {
            let url = root.appendingPathComponent(file)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data("one\n".utf8).write(to: url)
        }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["init", "-q", root.path]
        try process.run()
        process.waitToEnd()
        return Project(url: root)
    }

    private func type(_ text: String) {
        model.query = text
        model.update()
    }

    /// The rows: `[shop]` is a project, by its folder in the test's own; `shop.kt` a file; `>` an action.
    private func rows() -> [String] {
        model.items.map { item in
            switch item {
            case .project(let id, _): return "[" + (store.project(id)!.url.path as NSString).lastPathComponent + "]"
            case .file(_, let path, _, _): return path
            case .action: return ">"
            default: return "?"
            }
        }
    }

    private func settle(_ what: String, until done: () -> Bool) async throws {
        for _ in 0..<500 where !done() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(done(), "\(what): \(rows())")
    }

    func testProjectsKeepTheirIdentityAndQueryAcrossTabs() async throws {
        let first = Project(url: folder.appendingPathComponent("one/shop"))
        let second = Project(url: folder.appendingPathComponent("two/shop"))
        let other = Project(url: folder.appendingPathComponent("blog"))
        store.projects = [first, second, other]
        model.query = "SHOP"
        model.prepare(scope: .all)
        func projectIDs() -> [UUID] {
            model.items.compactMap { item in
                if case .project(let id, _) = item { return id }
                return nil
            }
        }
        XCTAssertEqual(Set(projectIDs()), [first.id, second.id])
        model.cycleScope(1)
        XCTAssertEqual(model.scope, .projects)
        XCTAssertEqual(model.query, "SHOP")
        XCTAssertEqual(model.items.count, 2)
        XCTAssertEqual(Set(projectIDs()), [first.id, second.id])
        model.query = ""
        model.update()
        XCTAssertEqual(projectIDs(), store.projectsAsListed.map(\.id))
        model.cycleScope(1)
        XCTAssertEqual(model.scope, .files)
    }

    /// Among files and actions projects come first only where a name begins with what was typed, three at the most, and
    /// without the one on screen.
    func testProjectsGiveWayToFilesInAll() async throws {
        let here = try repository("shop", ["shop.kt", "app/Shop.kt", "blog.md", "market.md"])
        let others = ["shop-admin", "shop-web", "my-shop", "shop-tools", "blog", "supermarket"].map { Project(url: folder.appendingPathComponent($0)) }
        store.projects = [here] + others
        store.select(here)
        model.prepare(scope: .all)
        type("shop")
        try await settle("files") { rows().contains("shop.kt") }
        XCTAssertEqual(Set(rows().prefix(3)), ["[shop-admin]", "[shop-web]", "[shop-tools]"], "those that begin with it, the one on screen left out")
        XCTAssertEqual(rows().dropFirst(3).first, "shop.kt")
        type("market")
        try await settle("files") { rows().first == "market.md" }
        XCTAssertEqual(rows().filter { $0 != ">" }, ["market.md", "[supermarket]"], "a name that only holds it comes after the files")
        if let action = rows().firstIndex(of: ">") { XCTAssertGreaterThan(action, 1) }

        // Found by what is not its name: on the tab of projects only.
        others[4].displayName = "Journal"
        type("blog")
        try await settle("files") { rows().contains("blog.md") }
        XCTAssertEqual(rows().first, "[blog]", "by its folder's name")
        type("journ")
        try await settle("files") { rows().first == "[blog]" }
        type(folder.lastPathComponent)
        try await settle("files") { !model.isIndexing && !rows().contains("[blog]") }
        XCTAssertFalse(rows().contains { $0.hasPrefix("[") })
        model.setScope(.projects)
        type("shop")
        XCTAssertEqual(rows().count, 5, "all of them on their own tab, the one on screen too")
    }

    /// The rows stay until the next ones are found: none that are missing for a moment, and no action in the first place.
    func testTypingNeverEmptiesTheRows() async throws {
        let here = try repository("shop", ["settings.kt", "app/Settings.kt"])
        let other = Project(url: folder.appendingPathComponent("setup"))
        store.projects = [here, other]
        store.select(here)
        model.prepare(scope: .all)
        type("se")
        XCTAssertEqual(rows(), ["[setup]"], "the files are still to be read: the projects do not wait")
        model.move(0)
        try await settle("files") { rows().contains("settings.kt") }
        let before = rows()
        type("set")
        XCTAssertEqual(rows(), before)
        try await settle("files") { rows() != before || model.items.count > 1 }
        type("sett")
        XCTAssertFalse(rows().isEmpty)
        XCTAssertNotEqual(rows().first, ">")
        try await settle("files") { !rows().contains("[setup]") }
        XCTAssertEqual(rows().first, "settings.kt")
    }

    /// A project picked before the files were found stays picked.
    func testTheProjectPickedStaysPicked() async throws {
        let here = try repository("blog", ["shop.kt"])
        let others = ["shop-admin", "shop-web"].map { Project(url: folder.appendingPathComponent($0)) }
        store.projects = [here] + others
        store.select(here)
        model.prepare(scope: .all)
        type("shop")
        XCTAssertEqual(rows(), ["[shop-web]", "[shop-admin]"])
        model.move(1)
        try await settle("files") { rows().contains("shop.kt") }
        XCTAssertEqual(model.selected, 1)
        model.activate()
        XCTAssertEqual(store.selectedProjectID, others[0].id)
    }
}
