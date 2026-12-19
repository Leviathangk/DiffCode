import XCTest
@testable import DifKit

/// Open Terminal Here in the menu of a project's row, or of a folder group's (#121).
final class ProjectTerminalTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("project-terminal-\(UUID().uuidString)")
        for name in ["shop", "tools/cli", "tools/linter"] {
            try FileManager.default.createDirectory(at: root.appendingPathComponent(name), withIntermediateDirectories: true)
        }
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    @MainActor func testATerminalOpensInTheProjectsFolderOrTheGroupsAndComesOnScreen() {
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false))
        store.projects = ["shop", "tools/cli", "tools/linter"].map { Project(url: root.appendingPathComponent($0)) }
        let tools = root.appendingPathComponent("tools").projectKey
        store.projectGroups = [tools]
        defer { store.terminals.terminateAll() }
        let (shop, cli, linter) = (store.projects[0], store.projects[1], store.projects[2])
        store.select(shop)

        // Another project's row: the project comes on screen, with its terminal.
        store.openTerminal(in: linter)
        XCTAssertEqual(store.currentProject?.id, linter.id)
        XCTAssertEqual(store.terminals.sessions.map(\.directory.projectKey), [linter.key])
        XCTAssertEqual(store.terminals.shown(in: store.currentProject)?.id, store.terminals.sessions[0].id)

        // The group's row: in its folder, as a tab of the repository on screen.
        store.openTerminal(inGroup: tools)
        XCTAssertEqual(store.currentProject?.id, linter.id)
        XCTAssertEqual(store.terminals.sessions[1].directory.projectKey, tools)
        XCTAssertEqual(store.terminals.sessions[1].projectID, linter.id)
        XCTAssertEqual(store.terminals.shown(in: store.currentProject)?.id, store.terminals.sessions[1].id)

        // From a project elsewhere, the group comes on screen first.
        store.select(shop)
        store.openTerminal(inGroup: tools)
        XCTAssertEqual(store.groupInView, tools)
        XCTAssertEqual(store.terminals.sessions[2].projectID, store.currentProject?.id)
        XCTAssertTrue([cli.id, linter.id].contains(store.currentProject?.id))
        XCTAssertEqual(store.terminals.sessions[2].directory.projectKey, tools)
    }
}
