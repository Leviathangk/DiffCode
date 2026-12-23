import XCTest
@testable import DifKit

/// What a diff shows of a submodule (#170): the commit it is at. The same cases as in `submodule.rs`.
class SubmoduleTests: XCTestCase {
    private var base: URL!
    fileprivate var app: URL!
    /// The app as DiffCode has it: here its folder.
    var repo: URL { app }
    private var library: URL { app.appendingPathComponent("libs/core") }
    /// The library's three commits, the oldest first.
    private var steps: [String] = []

    override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("dif-submodule-\(UUID().uuidString)").resolvingSymlinksInPath()
        let source = base.appendingPathComponent("core")
        try FileManager.default.createDirectory(at: source, withIntermediateDirectories: true)
        try git(source, "init", "-q", "-b", "main")
        for step in 1...3 {
            try "step \(step)\n".write(to: source.appendingPathComponent("core.txt"), atomically: true, encoding: .utf8)
            try git(source, "add", "-A")
            try git(source, "commit", "-q", "-m", "Step \(step)")
            steps.append(try git(source, "rev-parse", "HEAD"))
        }
        // The app: without the library, with its first step, with its second. What the user set does not matter.
        app = base.appendingPathComponent("app")
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        try git(app, "init", "-q", "-b", "main")
        try git(app, "config", "diff.submodule", "log")
        try git(app, "config", "diff.ignoreSubmodules", "all")
        try git(app, "commit", "-q", "--allow-empty", "-m", "Start")
        try git(app, "submodule", "add", "-q", "../core", "libs/core")
        for step in 0...1 {
            try git(library, "checkout", "-q", "--detach", steps[step])
            try git(app, "add", "-f", "libs/core")
            try git(app, "commit", "-q", "-m", "The library's step \(step + 1)")
        }
    }

    override func tearDown() { try? FileManager.default.removeItem(at: base) }

    @discardableResult private func git(_ at: URL, _ arguments: String...) throws -> String {
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false",
                             "-c", "protocol.file.allow=always"] + arguments
        process.currentDirectoryURL = at
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let output = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        // A merge that stops at a conflict says so with its status.
        if arguments.first != "merge" { XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))") }
        return String(decoding: output, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Checks both sides of a diff: a step of the library as `1`, with what is behind its commit, or nil for nothing.
    private func check(_ source: DiffRequest.Source, _ kind: FileChange.Kind?, _ old: String?, _ new: String?, path: String = "libs/core",
                       from oldPath: String? = nil, line: UInt = #line) async {
        let doc = await DiffLoader.load(DiffRequest(root: repo, path: path, oldPath: oldPath, kind: kind, source: source))
        func named(_ buffer: TextBuffer) -> String? {
            guard let line = buffer.lines.first, !line.isEmpty else { return nil }
            var text = line.replacingOccurrences(of: "Subproject commit ", with: "")
            for (index, step) in steps.enumerated() { text = text.replacingOccurrences(of: step, with: "\(index + 1)") }
            return text
        }
        XCTAssertEqual(named(doc.left), old, line: line)
        XCTAssertEqual(named(doc.right), new, line: line)
        XCTAssertTrue(doc.isSubmodule, line: line)
        let inWorktree = if case .worktree = source { true } else { source == .file }
        XCTAssertEqual(doc.editing?.readOnlyReason != nil, inWorktree && new != nil, "why it cannot be typed in", line: line)
        XCTAssertEqual(doc.hunks.count, old == new || doc.isPlainFile ? 0 : 1, line: line)
    }

    func testBothSidesAreTheCommitsItIsAt() async throws {
        // Another commit checked out inside; then changes there that are not committed, which git calls dirty.
        try git(library, "checkout", "-q", "--detach", steps[2])
        await check(.worktree(base: "HEAD"), .modified, "2", "3")
        await check(.worktree(base: Git.indexRev), .modified, "2", "3")
        try "mine\n".write(to: library.appendingPathComponent("core.txt"), atomically: true, encoding: .utf8)
        await check(.worktree(base: "HEAD"), .modified, "2", "3-dirty")
        try git(library, "checkout", "-q", "--force", "--detach", steps[1])
        try "new\n".write(to: library.appendingPathComponent("new.txt"), atomically: true, encoding: .utf8)
        await check(.worktree(base: "HEAD"), .modified, "2", "2-dirty")
        try FileManager.default.removeItem(at: library.appendingPathComponent("new.txt"))

        // Staged, and put back in the work tree since.
        try git(library, "checkout", "-q", "--detach", steps[2])
        try git(app, "add", "-f", "libs/core")
        await check(.staged(base: "HEAD"), .modified, "2", "3")
        try git(library, "checkout", "-q", "--detach", steps[1])
        await check(.worktree(base: Git.indexRev), .modified, "3", "2")
        await check(.worktree(base: "HEAD"), .modified, "2", "2")
        try git(app, "reset", "-q")

        // In commits: changed there, and added.
        let head = try git(app, "rev-parse", "HEAD"), before = try git(app, "rev-parse", "HEAD~1")
        await check(.commit(hash: head, parent: before), .modified, "1", "2")
        await check(.commit(hash: before, parent: try git(app, "rev-parse", "HEAD~2")), .added, nil, "1")
        await check(.commit(hash: before, parent: nil), .added, nil, "1")

        // On its own, from the file tree, and as a commit has it.
        await check(.file, nil, nil, "2")
        await check(.revision(hash: before), nil, nil, "1")

        // Moved, then removed.
        try git(app, "mv", "libs/core", "core")
        await check(.worktree(base: "HEAD"), .renamed, "2", "2", path: "core", from: "libs/core")
        try git(app, "rm", "-q", "-f", "core")
        await check(.worktree(base: "HEAD"), .deleted, "2", nil)
        await check(.staged(base: "HEAD"), .deleted, "2", nil)
    }

    func testAConflictShowsTheThreeCommits() async throws {
        try git(app, "switch", "-q", "-c", "other", "HEAD~1")
        // A commit of their own, so that neither side is ahead of the other.
        try git(library, "checkout", "-q", "--detach", steps[0])
        try git(library, "commit", "-q", "--allow-empty", "-m", "Our own step")
        steps.append(try git(library, "rev-parse", "HEAD"))
        try git(app, "add", "-f", "libs/core")
        try git(app, "commit", "-q", "-m", "Our own step")
        try git(app, "merge", "-q", "main")
        let status = try await Git.status(in: repo)
        XCTAssertEqual(status.changes.map(\.kind), [.conflicted])
        await check(.worktree(base: ConflictBase.head.rev), .conflicted, "4", "4")
        await check(.worktree(base: ConflictBase.base.rev), .conflicted, "1", "4")
        await check(.worktree(base: ConflictBase.incoming.rev), .conflicted, "2", "4")
    }

    /// Only what git gives a submodule's mode counts, and what is nowhere still says so.
    func testAFileIsNoSubmodule() async throws {
        let line = "Subproject commit \(steps[0])"
        func read(_ header: String) -> [String?]? {
            let diff = "diff --git a/x b/x\n\(header)--- a/x\n+++ b/x\n@@ -1 +1 @@\n-\(line)\n+\(line)-dirty\n"
            return Submodule.read(diff).map { [$0.old, $0.new].map { $0.map { String(decoding: $0, as: UTF8.self) } } }
        }
        let sides = [line + "\n", line + "-dirty\n"]
        XCTAssertEqual(read("index 1c2d3e4..5f6a7b8 160000\n"), sides)
        XCTAssertEqual(read(""), sides, "only something inside is changed: git names neither commit nor mode")
        XCTAssertNil(read("index 1c2d3e4..5f6a7b8 100644\n"))
        XCTAssertNil(read("old mode 100644\nnew mode 100755\nindex 1c2d3e4..5f6a7b8\n"))
        XCTAssertNil(read("new file mode 120000\nindex 0000000..5f6a7b8\n"))
        XCTAssertNil(Submodule.read(""))
        func message(_ path: String, _ kind: FileChange.Kind) async -> String? {
            let doc = await DiffLoader.load(DiffRequest(root: repo, path: path, oldPath: nil, kind: kind, source: .worktree(base: "HEAD")))
            XCTAssertFalse(doc.isSubmodule)
            guard case .message(let title, _) = doc.content else { return nil }
            return title
        }
        let gone = await message("gone.txt", .modified)
        XCTAssertEqual(gone, L("Nothing to show", "没有可显示的内容"))

        // A repository inside that was never added as a submodule: git lists its folder, and nothing in it.
        let tools = app.appendingPathComponent("tools")
        try FileManager.default.createDirectory(at: tools, withIntermediateDirectories: true)
        try git(tools, "init", "-q", "-b", "main")
        try "tool\n".write(to: tools.appendingPathComponent("tool.txt"), atomically: true, encoding: .utf8)
        let listed = try await Git.status(in: repo).changes
        XCTAssertEqual(listed.map(\.path), ["tools/"])
        let nested = await message("tools/", .untracked)
        XCTAssertEqual(nested, L("A repository of its own", "独立的仓库"))
    }

    /// The list stays as it is when another commit is checked out in a submodule that is changed already; its diff follows.
    @MainActor func testTheOneOnScreenFollows() async throws {
        try git(library, "checkout", "-q", "--detach", steps[2])
        // Set to "all" it would not be in the list at all, as in `git status`.
        try git(app, "config", "--unset", "diff.ignoreSubmodules")
        let store = AppStore(single: SingleRepository(folder: app, roots: [], inRepository: true))
        let project = Project(url: repo)
        store.addInstalled(project)
        defer { project.stopWatching(); store.closeDown() }
        func waitUntil(line: UInt = #line, _ condition: () -> Bool) async throws {
            for _ in 0..<500 {
                if condition() { return }
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTFail("timed out with \(store.viewer.document?.right.lines ?? [])", line: line)
        }
        func shows(_ step: Int) -> Bool {
            !store.viewer.isLoading && store.viewer.document?.right.lines.first == "Subproject commit \(steps[step - 1])"
        }
        store.select(project)
        try await waitUntil { project.hasLoaded && !project.isRefreshing }
        store.syncViewer()
        try await waitUntil { shows(3) }
        XCTAssertFalse(store.viewer.canRevertHunks)
        XCTAssertFalse(store.viewer.canAnnotate)
        XCTAssertNil(store.viewer.editor)

        // The same answer leaves what is on screen, with what is selected in it.
        let shown = store.viewer.document
        project.refresh()
        try await waitUntil { !project.isRefreshing }
        store.syncViewer()
        try await Task.sleep(nanoseconds: 400_000_000)
        XCTAssertTrue(store.viewer.document === shown)

        // A commit made inside changes no file, and nothing in the list.
        let list = project.changes
        try git(library, "commit", "-q", "--allow-empty", "-m", "Step 4")
        steps.append(try git(library, "rev-parse", "HEAD"))
        project.refresh()
        try await waitUntil { shows(4) }
        XCTAssertEqual(project.changes, list)
    }
}

/// The same, in a repository on another computer (#13), with a local shell standing in for ssh as in `SSHTests`.
final class RemoteSubmoduleTests: SubmoduleTests {
    private static var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))?

    override var repo: URL { .ssh(SSHTarget(user: "test", host: "stand-in"), path: app.path) }

    override func setUp() async throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        try await super.setUp()
    }

    override func tearDown() {
        super.tearDown()
        if let saved = Self.savedLauncher { SSH.launcher = saved }
    }
}
