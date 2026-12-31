import XCTest
@testable import DifKit

@MainActor
final class QuickOpenProjectTests: XCTestCase {
    func testProjectsKeepTheirIdentityAndQueryAcrossTabs() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let first = Project(url: folder.appendingPathComponent("one/shop"))
        let second = Project(url: folder.appendingPathComponent("two/shop"))
        let other = Project(url: folder.appendingPathComponent("blog"))
        store.projects = [first, second, other]
        let model = store.quickOpen
        model.query = "SHOP"
        model.prepare(scope: .all)
        func projectIDs() -> [UUID] {
            model.items.compactMap { item in
                if case .project(let id, _, _, _) = item { return id }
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
        XCTAssertTrue(projectIDs().isEmpty)
    }
}
