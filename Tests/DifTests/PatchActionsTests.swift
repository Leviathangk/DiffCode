import XCTest
@testable import DifKit

/// "Create Patch…" and "Copy as Patch" (#141) as the menus run them.
@MainActor
final class PatchActionsTests: XCTestCase {
    private var folder: URL!
    private var root: URL!
    private var clone: URL!
    private var store: AppStore!
    private var project: Project!

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-patchmenu-\(UUID().uuidString)")
        root = folder.appendingPathComponent("shop")
        clone = folder.appendingPathComponent("clone")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try git(root, "init", "-q", "-b", "main")
        try git(root, "config", "core.autocrlf", "false")
        try write("cart.py", "one\n")
        try git(root, "add", "-A")
        try git(root, "commit", "-q", "-m", "Start the shop")
        try git(folder, "clone", "-q", root.path, clone.path)
        try write("cart.py", "one\ntwo\n")
        try git(root, "commit", "-qam", "Add two: the cart")
        try git(root, "switch", "-q", "-c", "side", "HEAD~1")
        try write("side.txt", "side\n")
        try git(root, "add", "-A")
        try git(root, "commit", "-q", "-m", "Beside it")
        try git(root, "switch", "-q", "main")
        try git(root, "merge", "-q", "--no-edit", "side")
        try write("cart.py", "one\ntwo\nthree\n")
        try write("fresh.txt", "new\n")
        store = AppStore()
        project = Project(url: root)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: folder)
    }

    private func write(_ name: String, _ text: String) throws { try Data(text.utf8).write(to: root.appendingPathComponent(name)) }

    @discardableResult
    private func git(_ dir: URL, _ arguments: String...) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = dir
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let output = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
        return String(decoding: output, as: UTF8.self).trimmingCharacters(in: .newlines)
    }

    private func items(_ source: AppStore.PatchSource) -> [NSMenuItem] {
        let menu = NSMenu()
        store.addPatchItems(to: menu, source, in: project)
        return menu.items
    }

    /// Which can be picked: a menu asks each item as it opens, whatever its `isEnabled` was.
    private func enabled(_ source: AppStore.PatchSource) -> [Bool] {
        items(source).map { ($0 as? ClosureMenuItem)?.validateMenuItem($0) == true }
    }

    func testPickedCommitsAreSavedAsOnePatchNamedAndToldAbout() async throws {
        let commits = try await Git.log(in: root, skip: 0, limit: 10, query: "")
        XCTAssertEqual(commits.count, 4)
        let merge = try XCTUnwrap(commits.first { $0.isMerge })
        let cart = try XCTUnwrap(commits.first { $0.subject.hasPrefix("Add two") })
        XCTAssertEqual(enabled(.commits([merge])), [false, false], "a merge has no patch")
        XCTAssertEqual(enabled(.commits([cart])), [true, true])
        let source = AppStore.PatchSource.commits(Array(commits.prefix(3)))
        XCTAssertTrue(items(source)[0].title.contains("2"), "of three picked, two can be in it")
        XCTAssertEqual(store.patchName(.commits([cart]), in: project), "Add-two-the-cart.patch")
        XCTAssertEqual(store.patchName(source, in: project), "shop-2-commits.patch")
        let file = folder.appendingPathComponent("two.patch")
        store.writePatch(source, to: file, in: project)
        await project.activityTask?.value
        try git(clone, "am", "-q", file.path)
        XCTAssertEqual(try git(clone, "rev-parse", "HEAD^{tree}"), try git(root, "rev-parse", "HEAD^{tree}"))
        let toast = try XCTUnwrap(store.toast)
        XCTAssertTrue(toast.contains("two.patch") && toast.contains("1"), "the merge left out is told: \(toast)")
        XCTAssertNotNil(store.toastAction)
    }

    func testLocalChangesAreCopiedAsAPatchThatApplies() async throws {
        try git(clone, "pull", "-q", "--ff-only")
        let changes = try await Git.status(in: root).changes
        XCTAssertEqual(changes.count, 2)
        XCTAssertTrue(items(.changes(changes))[0].title.contains("2"))
        XCTAssertEqual(store.patchName(.changes(changes), in: project), "shop.patch")
        // A clipboard of the test's own: the user's is theirs.
        let board = NSPasteboard(name: NSPasteboard.Name("dif-patch-\(UUID().uuidString)"))
        defer { board.releaseGlobally() }
        store.copyPatch(.changes(changes), in: project, to: board)
        await project.activityTask?.value
        let file = folder.appendingPathComponent("all.patch")
        try Data(try XCTUnwrap(board.string(forType: .string)).utf8).write(to: file)
        try git(clone, "apply", file.path)
        for name in ["cart.py", "fresh.txt"] {
            XCTAssertEqual(try Data(contentsOf: clone.appendingPathComponent(name)), try Data(contentsOf: root.appendingPathComponent(name)), name)
        }
    }

    /// AppKit asks every item again as its menu opens: what cannot be done for a commit has to stay grey then.
    func testWhatACommitCannotDoStaysGreyOnceItsMenuOpens() async throws {
        let commits = try await Git.log(in: root, skip: 0, limit: 10, query: "")
        project.status = try await Git.status(in: root)
        project.commits = commits
        let head = try XCTUnwrap(commits.first)
        XCTAssertTrue(head.isMerge && head.hash == project.status.headOID)
        let first = try XCTUnwrap(commits.first { $0.parents.isEmpty })
        func grey(_ commit: Commit) -> [String] {
            store.logCommitMenu(commit, in: project).items.compactMap { $0 as? ClosureMenuItem }.filter { !$0.validateMenuItem($0) }.map(\.title)
        }
        let main = ["Merge into main", "Rebase main onto Here"]
        XCTAssertEqual(grey(head), ["Cherry-Pick", "Revert Commit"] + main + ["Reset main to Here…", "Drop Commit…", "Create Patch…", "Copy as Patch"])
        XCTAssertEqual(grey(first), ["Cherry-Pick"] + main + ["Drop Commit…"])
    }

    func testWithNothingLeftToPutInNoFileIsMade() async throws {
        let changes = try await Git.status(in: root).changes.filter { $0.path == "cart.py" }
        try git(root, "checkout", "-q", "--", "cart.py")
        let file = folder.appendingPathComponent("none.patch")
        store.writePatch(.changes(changes), to: file, in: project)
        await project.activityTask?.value
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        XCTAssertNotNil(store.toast)
    }
}
