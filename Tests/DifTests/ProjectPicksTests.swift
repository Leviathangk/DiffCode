import XCTest
@testable import DifKit

/// Several rows of the projects' list picked with ⌘ and ⇧ (#121), and taken out of it together.
final class ProjectPicksTests: XCTestCase {
    func testCommandClickAddsRowsToTheOneOnScreenAndTakesThemOutAgain() {
        let shown = ["a", "b", "c", "d"]
        var picks = ProjectPicks()
        XCTAssertNil(picks.toggle("c", current: "a", shown: shown))
        XCTAssertEqual(picks.picked(in: shown), ["a", "c"])
        _ = picks.toggle("d", current: "a", shown: shown)
        // The row on screen can be taken out; with one row left, that one is to come on screen.
        XCTAssertNil(picks.toggle("a", current: "a", shown: shown))
        XCTAssertEqual(picks.picked(in: shown), ["c", "d"])
        XCTAssertEqual(picks.toggle("d", current: "a", shown: shown), "c")
        XCTAssertEqual(picks.picked(in: shown), [])
        // On the only row, it stays.
        XCTAssertNil(picks.toggle("a", current: "a", shown: shown))
        XCTAssertEqual(picks.picked(in: shown), [])
    }

    func testShiftClickTakesEveryRowBetween() {
        let shown = ["a", "b", "c", "d", "e"]
        var picks = ProjectPicks()
        // From the row on screen, either way; a second one starts from the same row.
        _ = picks.extend(to: "d", current: "b", shown: shown)
        XCTAssertEqual(picks.picked(in: shown), ["b", "c", "d"])
        _ = picks.extend(to: "a", current: "b", shown: shown)
        XCTAssertEqual(picks.picked(in: shown), ["a", "b"])
        // From the row ⌘-clicked last.
        picks.clear()
        _ = picks.toggle("d", current: "a", shown: shown)
        _ = picks.extend(to: "e", current: "a", shown: shown)
        XCTAssertEqual(picks.picked(in: shown), ["d", "e"])
        // The row it starts from alone, and one the list does not show.
        XCTAssertEqual(picks.extend(to: "d", current: "a", shown: shown), "d")
        XCTAssertNil(picks.extend(to: "gone", current: "a", shown: shown))
    }

    /// Taken out of the list, a repository is not brought back by the refresh of the group or the project it is in,
    /// which lists what it finds there; adding the folder again does.
    @MainActor
    func testARepositoryTakenOutStaysOutUntilItIsAddedAgain() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-removed-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        func make(_ name: String) async throws {
            let folder = root.appendingPathComponent(name)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            _ = try await Git.run(["init", "-q"], in: folder)
        }
        for name in ["shop", "shop/plugin", "billing"] { try await make(name) }
        // A window of one folder: the list the user has is not touched.
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false))
        let listed = { store.projects.map { $0.url.path.components(separatedBy: "\(root.lastPathComponent)/").last! }.sorted() }
        func settles(_ names: [String]) async throws {
            for _ in 0..<300 where listed() != names { try await Task.sleep(for: .milliseconds(20)) }
            XCTAssertEqual(listed(), names)
        }
        store.addProjects([root])
        try await settles(["billing", "shop", "shop/plugin"])
        let folder = try XCTUnwrap(store.projects.first { $0.name == "billing" }).url.deletingLastPathComponent().path

        for name in ["billing", "plugin"] { store.remove(try XCTUnwrap(store.projects.first { $0.name == name })) }
        try await make("docs")
        store.refreshAndDiscover(group: folder)
        try await settles(["docs", "shop"])
        try await make("shop/tools")
        store.refreshAndDiscover(try XCTUnwrap(store.projects.first { $0.name == "shop" }))
        try await settles(["docs", "shop", "shop/tools"])
        XCTAssertEqual(store.removedProjects.count, 2)

        store.addProjects([root])
        try await settles(["billing", "docs", "shop", "shop/plugin", "shop/tools"])
        XCTAssertTrue(store.removedProjects.isEmpty)
    }

    func testRowsOutOfSightAreNotPicked() {
        var picks = ProjectPicks()
        _ = picks.extend(to: "c", current: "a", shown: ["a", "b", "c"])
        XCTAssertEqual(picks.picked(in: ["a", "c"]), ["a", "c"], "b was folded away")
        XCTAssertEqual(picks.picked(in: ["a"]), [])
    }

    @MainActor func testTheRowsPickedLeaveTheListTogetherOnceConfirmed() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("picks-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let names = ["shop", "billing", "tools/cli", "tools/linter", "docs", "docs-feat"]
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false))
        store.projects = try names.map { name in
            let url = root.appendingPathComponent(name)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            return Project(url: url)
        }
        let key = { (name: String) in root.appendingPathComponent(name).projectKey }
        store.projectGroups = [key("tools")]
        // A worktree git lists: not removed by itself, it goes with its repository.
        store.projects[5].worktreeOf = store.projects[4].id
        store.projects[5].isDerived = true
        store.select(store.projects[0])
        let shown = store.visibleProjectLines.map(store.lineKey)
        XCTAssertEqual(shown.count, 7, "the group has a row of its own")

        store.clickProjectRow(key("tools"), shown: shown, flags: .command)
        store.clickProjectRow(key("docs-feat"), shown: shown, flags: .command)
        XCTAssertEqual(store.currentProject?.name, "shop", "picking rows leaves what is on screen")
        XCTAssertEqual(store.removableProjects(store.projectPicks.picked(in: shown)).map(\.name), ["shop", "cli", "linter"])
        // A plain click goes back to one.
        store.clickProjectRow(key("billing"), shown: shown, flags: [])
        XCTAssertEqual(store.projectPicks.picked(in: shown), [])
        XCTAssertEqual(store.currentProject?.name, "billing")

        store.clickProjectRow(key("tools"), shown: shown, flags: .shift)
        store.clickProjectRow(key("docs"), shown: shown, flags: .command)
        let picked = store.projectPicks.picked(in: shown)
        XCTAssertEqual(store.removableProjects(picked).map(\.name), ["billing", "cli", "linter", "docs"])
        store.removePickedProjects(picked)
        XCTAssertEqual(store.projects.count, 6, "nothing goes before the question is answered")
        store.dialog?.onConfirm()
        XCTAssertEqual(store.projects.map(\.name), ["shop"])
        XCTAssertEqual(store.currentProject?.name, "shop")
        XCTAssertEqual(store.projectGroups, [])
        XCTAssertTrue(FileManager.default.fileExists(atPath: key("docs")), "the folders stay")
    }
}
