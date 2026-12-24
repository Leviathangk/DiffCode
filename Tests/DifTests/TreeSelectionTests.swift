import XCTest
@testable import DifKit

/// Several rows picked in the file tree (#124): what a menu, a drag or a key acts on, the paths copied, and deleting and
/// moving them as one step to undo. Against a real repository.
final class TreeSelectionTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default

    override func setUpWithError() throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-tree-selection-\(UUID().uuidString)")
        for folder in ["cart", "order/old"] { try fm.createDirectory(at: root.appendingPathComponent(folder), withIntermediateDirectories: true) }
        for args in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                     ["config", "commit.gpgsign", "false"]] { try git(args) }
        for path in ["a.txt", "b.txt", "cart/Cart.kt", "order/Cart.kt", "order/old/First.kt", "order/old/Second.kt"] { try write(path) }
        try git(["add", "-A"])
        try git(["commit", "-q", "-m", "first"])
        try write("new.txt")
    }

    override func tearDownWithError() throws { try? fm.removeItem(at: root) }

    private func write(_ path: String) throws { try Data((path + "\n").utf8).write(to: root.appendingPathComponent(path)) }

    private func has(_ path: String) -> Bool { fm.fileExists(atPath: root.appendingPathComponent(path).path) }

    @discardableResult private func git(_ arguments: [String]) throws -> String {
        let process = Process(), output = Pipe()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        try process.run()
        let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0)
        return text
    }

    @MainActor private func waitUntil(_ condition: () -> Bool, line: UInt = #line) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTFail("timed out", line: line)
    }

    @MainActor private func open() async throws -> (AppStore, Project) {
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.addInstalled(project)
        store.select(project)
        project.loadTree()
        try await waitUntil { project.hasLoaded && !project.isRefreshing && project.treeIndex != nil }
        return (store, project)
    }

    private func row(_ path: String, folder: Bool = false, _ kind: FileChange.Kind? = nil) -> TreeRow {
        TreeRow(id: folder ? TreeRow.directoryID(path) : TreeRow.fileID(path), path: path, name: (path as NSString).lastPathComponent, depth: 0,
                isDirectory: folder, change: kind.map { FileChange(path: path, oldPath: nil, kind: $0) })
    }

    func testAMenuActsOnEveryPickedRowOrOnTheOneClicked() {
        let rows = [row("cart", folder: true), row("cart/Cart.kt"), row("a.txt"), row("b.txt")]
        let picked: Set = ["f:b.txt", "f:cart/Cart.kt", "f:hidden.txt"]
        XCTAssertEqual(FileTree.targets(rows[1], picked: picked, in: rows).map(\.path), ["cart/Cart.kt", "b.txt"], "as shown, not as picked")
        XCTAssertEqual(FileTree.targets(rows[2], picked: picked, in: rows).map(\.path), ["a.txt"], "a row that is not picked")
        XCTAssertEqual(FileTree.targets(rows[2], picked: ["f:a.txt"], in: rows).map(\.path), ["a.txt"])
        XCTAssertEqual(FileTree.outermost([rows[0], rows[1], rows[3], row("cart2/x.kt")]).map(\.path), ["cart", "b.txt", "cart2/x.kt"])
    }

    @MainActor func testPickingAnotherFileFromElsewhereLeavesOneRowPicked() {
        let project = Project(url: root)
        project.treeSelectedIDs = ["f:a.txt", "f:b.txt"]
        project.treeSelectedID = "f:b.txt"
        XCTAssertEqual(project.treeSelectedIDs, ["f:a.txt", "f:b.txt"], "a ⌘-click")
        project.treeSelectedID = "f:cart/Cart.kt"
        XCTAssertEqual(project.treeSelectedIDs, ["f:cart/Cart.kt"])
        project.treeSelectedID = nil
        XCTAssertEqual(project.treeSelectedIDs, [])
    }

    @MainActor func testPathsAreCopiedWholeOrFromTheRepositoryOneOnEachLine() {
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let board = NSPasteboard(name: .init("dif-tests-\(UUID().uuidString)"))
        defer { board.releaseGlobally() }
        func copied(_ paths: [String], in root: URL? = nil) -> String? {
            store.copyPaths(paths, in: root, to: board)
            return board.string(forType: .string)
        }
        XCTAssertEqual(copied(["a.txt", "cart/Cart.kt"]), "a.txt\ncart/Cart.kt")
        XCTAssertEqual(copied(["a.txt", "cart"], in: root), "\(root.path)/a.txt\n\(root.path)/cart")
        let there = URL.ssh(SSHTarget(user: "me", host: "server"), path: "/srv/app")
        XCTAssertEqual(copied(["src/a b.txt"], in: there), "me@server:/srv/app/src/a b.txt")
        XCTAssertEqual(store.commands.filter { $0.id.hasPrefix("file.copy") && $0.id.hasSuffix("Path") }.map(\.id), ["file.copyWholePath", "file.copyPath"])
        XCTAssertEqual(store.commands.first { $0.id == "file.copyPath" }?.key, "c", "⇧⌘C copies what it always did")
    }

    @MainActor func testSeveralAreDeletedTogetherAndOneUndoBringsThemBack() async throws {
        let (store, project) = try await open()
        // A folder with a file of its own also picked, a tracked file and a new one, and one that is gone already.
        store.deleteFromTree([row("order/old", folder: true), row("order/old/First.kt"), row("a.txt"), row("new.txt", .untracked), row("gone.txt", .deleted)], in: project)
        let dialog = try XCTUnwrap(store.dialog)
        XCTAssertTrue(dialog.title.contains("3"), dialog.title)
        XCTAssertTrue(dialog.message.contains("2"), "the files in the folder: \(dialog.message)")
        XCTAssertEqual(dialog.items.map(\.title), ["old/", "a.txt", "new.txt"])
        store.dialog = nil
        store.deleteFromTreeNow(["order/old", "a.txt", "new.txt"], in: project)
        try await waitUntil { store.canUndoEdit }
        XCTAssertEqual(["order/old", "a.txt", "new.txt", "b.txt"].map(has), [false, false, false, true])
        store.undoEdit()
        try await waitUntil { !store.isApplyingEdit && has("new.txt") && has("a.txt") && has("order/old/Second.kt") }
        XCTAssertEqual(try git(["status", "--porcelain"]), "?? new.txt\n")
    }

    @MainActor func testSeveralAreMovedTogetherAndOneUndoPutsThemBack() async throws {
        let (store, project) = try await open()
        func into(_ folder: String, _ paths: [String]) -> [TreeMove] {
            paths.map { TreeMove(path: $0, destination: folder + "/" + ($0 as NSString).lastPathComponent, isDirectory: $0 == "order/old") }
        }
        // Two files of the same name cannot both go there: neither does.
        store.move(into("order/old", ["cart/Cart.kt", "order/Cart.kt"]), in: project)
        XCTAssertFalse(store.isApplyingEdit)
        XCTAssertTrue(has("cart/Cart.kt") && has("order/Cart.kt"))

        // The file on screen is also the one picked in the Changes list, and it is the last to go.
        store.browse("new.txt", in: project, line: nil)
        store.syncViewer()
        XCTAssertEqual(store.viewer.request?.path, "new.txt")
        store.move(into("cart", ["a.txt", "order/old", "new.txt"]), in: project)
        try await waitUntil { store.canUndoEdit && !project.isRefreshing }
        XCTAssertEqual(store.viewer.request?.path, "cart/new.txt", "the viewer follows it")
        XCTAssertTrue(has("cart/a.txt") && has("cart/old/First.kt") && has("cart/new.txt") && !has("a.txt") && !has("order/old"))
        XCTAssertEqual(project.treeSelectedIDs, ["f:cart/a.txt", "d:cart/old", "f:cart/new.txt"], "still picked where they are now")
        store.undoEdit()
        // The files are back before git's index is.
        try await waitUntil { !store.isApplyingEdit && has("a.txt") && has("new.txt") && has("order/old/First.kt") }
        XCTAssertEqual(try git(["status", "--porcelain"]), "?? new.txt\n")
    }
}
