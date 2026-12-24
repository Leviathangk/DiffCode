import XCTest
@testable import DifKit

/// The × in the viewer's header (#87): it closes the file on screen, and the viewer stays empty, even as the lists are
/// read again, until a file is picked again. Against a real repository.
final class CloseViewerFileTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default

    override func setUpWithError() throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-close-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        for args in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                     ["config", "commit.gpgsign", "false"]] { try git(args) }
        try write("app.txt", "x\n")
        try write("notes.md", "# Notes\n")
        try git(["add", "-A"])
        try git(["commit", "-q", "-m", "first"])
        try write("app.txt", "changed\n")
    }

    override func tearDownWithError() throws {
        try? fm.removeItem(at: root)
    }

    private func write(_ path: String, _ text: String) throws {
        try Data(text.utf8).write(to: root.appendingPathComponent(path))
    }

    private func git(_ arguments: [String]) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0)
    }

    @MainActor private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<200 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTFail("timed out", file: file, line: line)
    }

    @MainActor func testTheViewerStaysClosedUntilAFileIsPickedAgain() async throws {
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.addInstalled(project)
        defer { project.stopWatching() }
        store.select(project)
        try await waitUntil { project.hasLoaded && !project.isRefreshing }
        store.syncViewer()
        XCTAssertEqual(store.viewer.request?.path, "app.txt", "the list's first change is on screen")

        store.closeViewerFile()
        XCTAssertNil(store.viewer.request)
        XCTAssertNil(project.selectedChangeID)
        // Reading the lists again does not bring the first change back.
        project.refresh()
        try await waitUntil { !project.isRefreshing }
        store.syncViewer()
        XCTAssertNil(store.viewer.request)

        // A file from the tree opens, and closing it leaves the viewer empty again.
        store.browse("notes.md", in: project, line: nil)
        XCTAssertEqual(store.viewer.request?.path, "notes.md")
        project.treeSelectedID = TreeRow.fileID("notes.md")
        store.closeViewerFile()
        XCTAssertNil(store.viewer.request)
        XCTAssertNil(project.browsedPath)
        XCTAssertNil(project.treeSelectedID, "the tree's highlight goes with it")
        store.syncViewer()
        XCTAssertNil(store.viewer.request)

        // Picking the change again opens it.
        project.selectedChangeID = ChangeRow.fileID(try XCTUnwrap(project.changes.first))
        store.syncViewer()
        XCTAssertEqual(store.viewer.request?.path, "app.txt")
        XCTAssertFalse(project.viewerClosed)
    }
}
