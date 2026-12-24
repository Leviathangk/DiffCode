import XCTest
@testable import DifKit

/// The staging-area mode (#35), against real repositories: the two lists, staging and unstaging files and lines,
/// taking that back, and committing the index.
class StagingTests: XCTestCase {
    var root: URL!
    let fm = FileManager.default
    /// What the operations are given: the folder itself here, the same folder on "another computer" in
    /// `RemoteStagingTests`.
    var repo: URL { root }

    override func setUp() async throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-staging-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
        try git("config", "core.autocrlf", "false")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
    }

    private func write(_ path: String, _ text: String) throws {
        try Data(text.utf8).write(to: root.appendingPathComponent(path))
    }

    private func read(_ path: String) throws -> String {
        try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8)
    }

    private func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    private func output(_ arguments: [String]) async throws -> String {
        try await Git.runString(arguments, in: repo)
    }

    private func status() async throws -> RepoStatus {
        try await Git.status(in: repo, staging: true)
    }

    private func entry(_ path: String, _ stage: FileChange.Stage, in status: RepoStatus) throws -> FileChange {
        try XCTUnwrap((stage == .staged ? status.staged : status.unstaged).first { $0.path == path }, "\(path) \(stage)")
    }

    private func commitAll(_ message: String) throws {
        try git("add", "-A")
        try git("commit", "-q", "-m", message)
    }

    /// A project narrowed to one folder commits what the index has of it, and leaves the rest staged.
    func testOnlySomeOfTheIndexCanBeCommitted() async throws {
        for folder in ["pay", "other"] { try fm.createDirectory(at: root.appendingPathComponent(folder), withIntermediateDirectories: true) }
        for (path, text) in [("pay/a.txt", "one\n"), ("pay/gone.txt", "gone\n"), ("pay/old.txt", "moved\nas it\nis\n"), ("other/b.txt", "bee\n"),
                             ("spot", "a file\n")] { try write(path, text) }
        try commitAll("Initial import")
        try write("pay/a.txt", "staged\n")
        try write("pay/new.txt", "new\n")
        try write("other/b.txt", "BEE\n")
        try fm.removeItem(at: root.appendingPathComponent("pay/gone.txt"))
        try fm.moveItem(at: root.appendingPathComponent("pay/old.txt"), to: root.appendingPathComponent("pay/newer name.txt"))
        try git("add", "-A")
        try write("pay/a.txt", "newer\n")

        var only = try await status().staged.filter { $0.path.hasPrefix("pay/") }
        XCTAssertEqual(only.map(\.path).sorted(), ["pay/a.txt", "pay/gone.txt", "pay/new.txt", "pay/newer name.txt"])
        let diff = try await WorkingTree.stagedDiff(only: only, amend: false, in: repo)
        XCTAssertTrue(diff.contains("+staged") && diff.contains("+new") && diff.contains("rename from pay/old.txt"), diff)
        XCTAssertFalse(diff.contains("newer\n") || diff.contains("BEE"), diff)

        let made = try await WorkingTree.commitIndex(message: "Pay", only: only, amend: false, in: repo)
        XCTAssertEqual(made.fileCount, 4)
        var text = try await output(["show", "--format=", "--name-status", "HEAD"])
        XCTAssertEqual(text, "M\tpay/a.txt\nD\tpay/gone.txt\nA\tpay/new.txt\nR100\tpay/old.txt\tpay/newer name.txt\n")
        text = try await output(["show", "HEAD:pay/a.txt"])
        XCTAssertEqual(text, "staged\n")
        // The rest is as it was: staged elsewhere, and newer on disk here.
        text = try await output(["diff", "--cached", "--name-status"])
        XCTAssertEqual(text, "M\tother/b.txt\n")
        text = try await output(["diff", "--name-status"])
        XCTAssertEqual(text, "M\tpay/a.txt\n")
        XCTAssertEqual(try read("pay/a.txt"), "newer\n")

        // Nothing staged there: a commit has nothing to take, an amended one only its message.
        do {
            _ = try await WorkingTree.commitIndex(message: "Nothing", only: [], amend: false, in: repo)
            XCTFail("a commit of nothing")
        } catch {}
        _ = try await WorkingTree.commitIndex(message: "Payments", only: [], amend: true, in: repo)
        text = try await output(["log", "--format=%s", "-n", "1"])
        XCTAssertEqual(text, "Payments\n")
        text = try await output(["diff", "--cached", "--name-status"])
        XCTAssertEqual(text, "M\tother/b.txt\n")

        // A folder where a file was.
        try fm.removeItem(at: root.appendingPathComponent("spot"))
        try fm.createDirectory(at: root.appendingPathComponent("spot"), withIntermediateDirectories: true)
        try write("spot/in.txt", "in\n")
        try git("add", "-A")
        only = try await status().staged.filter { $0.path.hasPrefix("spot") }
        _ = try await WorkingTree.commitIndex(message: "Spot", only: only, amend: false, in: repo)
        text = try await output(["ls-tree", "-r", "--name-only", "HEAD", "spot"])
        XCTAssertEqual(text, "spot/in.txt\n")
    }

    func testAFileWithStagedAndUnstagedChangesIsInBothLists() async throws {
        try write("a.txt", "one\ntwo\n")
        try write("gone.txt", "bye\n")
        try write("old.txt", "moved\n")
        try commitAll("Initial import")
        try write("a.txt", "ONE\ntwo\n")
        try git("add", "a.txt")
        try write("a.txt", "ONE\nTWO\n")
        try write("new.txt", "fresh\n")
        try git("add", "new.txt")
        try fm.removeItem(at: root.appendingPathComponent("gone.txt"))
        try git("mv", "old.txt", "renamed.txt")
        try write("loose.txt", "untracked\n")

        let s = try await status()
        XCTAssertEqual(s.staged.map(\.path).sorted(), ["a.txt", "new.txt", "renamed.txt"])
        XCTAssertEqual(s.unstaged.map(\.path).sorted(), ["a.txt", "gone.txt", "loose.txt"])
        XCTAssertEqual(try entry("new.txt", .staged, in: s).kind, .added)
        let renamed = try entry("renamed.txt", .staged, in: s)
        XCTAssertEqual(renamed.kind, .renamed)
        XCTAssertEqual(renamed.oldPath, "old.txt")
        XCTAssertEqual(try entry("gone.txt", .unstaged, in: s).kind, .deleted)
        XCTAssertEqual(try entry("loose.txt", .unstaged, in: s).kind, .untracked)
        // Each half counts its own lines.
        let staged = try entry("a.txt", .staged, in: s), unstaged = try entry("a.txt", .unstaged, in: s)
        XCTAssertEqual(staged.additions, 1)
        XCTAssertEqual(staged.deletions, 1)
        XCTAssertEqual(unstaged.additions, 1)
        XCTAssertEqual(unstaged.deletions, 1)
        XCTAssertNotNil(staged.indexHash)
        // The usual list is what it always was.
        XCTAssertEqual(s.changes.first { $0.path == "a.txt" }?.stage, nil)
    }

    func testStagingAndUnstagingWholeFilesCanBeTakenBack() async throws {
        try write("a.txt", "one\n")
        try commitAll("Initial import")
        try write("a.txt", "staged\n")
        try git("add", "a.txt")
        try write("a.txt", "newer\n")
        try write("new.txt", "fresh\n")

        // Unstaging a.txt loses the staged version from the index, until it is put back.
        var s = try await status()
        let unstaged = try await WorkingTree.unstage([try entry("a.txt", .staged, in: s)], in: repo)
        s = try await status()
        XCTAssertTrue(s.staged.isEmpty)
        var record = WorkingTree.Record(root: repo)
        record.index = unstaged
        _ = await WorkingTree.undo(record)
        let shown = try await output(["show", ":a.txt"])
        XCTAssertEqual(shown, "staged\n")

        s = try await status()
        let staged = try await WorkingTree.stage([try entry("new.txt", .unstaged, in: s), try entry("a.txt", .unstaged, in: s)], in: repo)
        s = try await status()
        XCTAssertEqual(s.staged.map(\.path).sorted(), ["a.txt", "new.txt"])
        XCTAssertTrue(s.unstaged.isEmpty)
        record.index = staged
        _ = await WorkingTree.undo(record)
        s = try await status()
        XCTAssertEqual(s.staged.map(\.path), ["a.txt"])
        let out1 = try await output(["show", ":a.txt"])
        XCTAssertEqual(out1, "staged\n")
        XCTAssertEqual(try entry("new.txt", .unstaged, in: s).kind, .untracked)
    }

    func testOneChangeOfAFileStagesAndUnstagesAlone() async throws {
        let lines = (1...30).map { "line \($0)" }
        try write("a.txt", lines.joined(separator: "\n") + "\n")
        try commitAll("Initial import")
        var edited = lines
        edited[2] = "LINE 3"
        edited[25] = "LINE 26"
        try write("a.txt", edited.joined(separator: "\n") + "\n")

        // Stage only the first change: the lines of line 3, on both sides.
        var s = try await status()
        let first: Set<ChangeLine> = [ChangeLine(removed: true, line: 2, text: "line 3"), ChangeLine(removed: false, line: 2, text: "LINE 3")]
        _ = try await WorkingTree.moveLines(first, of: try entry("a.txt", .unstaged, in: s), in: repo)
        var index = try await output(["show", ":a.txt"])
        XCTAssertTrue(index.contains("LINE 3\n"))
        XCTAssertTrue(index.contains("line 26\n"))
        XCTAssertEqual(try read("a.txt"), edited.joined(separator: "\n") + "\n", "the working tree is not touched")

        // Stage the other, then unstage the first again.
        s = try await status()
        let second: Set<ChangeLine> = [ChangeLine(removed: true, line: 25, text: "line 26"), ChangeLine(removed: false, line: 25, text: "LINE 26")]
        _ = try await WorkingTree.moveLines(second, of: try entry("a.txt", .unstaged, in: s), in: repo)
        s = try await status()
        XCTAssertTrue(s.unstaged.isEmpty, "all of it is staged")
        _ = try await WorkingTree.moveLines(first, of: try entry("a.txt", .staged, in: s), in: repo)
        index = try await output(["show", ":a.txt"])
        XCTAssertTrue(index.contains("line 3\n"))
        XCTAssertTrue(index.contains("LINE 26\n"))

        // Lines that are no longer there are refused.
        s = try await status()
        do {
            _ = try await WorkingTree.moveLines([ChangeLine(removed: false, line: 2, text: "nothing like it")],
                                                of: try entry("a.txt", .unstaged, in: s), in: repo)
            XCTFail("should refuse")
        } catch is WorkingTree.Failure {}
    }

    func testPartOfANewFileStages() async throws {
        try write("keep.txt", "k\n")
        try commitAll("Initial import")
        try write("new.txt", "a\nb\nc\n")
        let s = try await status()
        _ = try await WorkingTree.moveLines([ChangeLine(removed: false, line: 0, text: "a"), ChangeLine(removed: false, line: 2, text: "c")],
                                            of: try entry("new.txt", .unstaged, in: s), in: repo)
        let out2 = try await output(["show", ":new.txt"])
        XCTAssertEqual(out2, "a\nc\n")
    }

    func testCommitTakesTheIndexAndItsDiffIsWhatGoesIn() async throws {
        try write("a.txt", "a\n")
        // Before the first commit, the index is compared with nothing.
        try git("add", "a.txt")
        try write("b.txt", "b\n")
        let first = try await WorkingTree.stagedDiff(amend: false, in: repo)
        XCTAssertTrue(first.contains("+a"))
        XCTAssertFalse(first.contains("+b"))
        let root1 = try await WorkingTree.commitIndex(message: "Add a", amend: false, in: repo)
        XCTAssertTrue(root1.isRoot)
        XCTAssertEqual(root1.fileCount, 1)
        let out3 = try await output(["ls-files"])
        XCTAssertEqual(out3, "a.txt\n", "b.txt was not staged")

        do {
            _ = try await WorkingTree.commitIndex(message: "Nothing", amend: false, in: repo)
            XCTFail("nothing staged")
        } catch is WorkingTree.Failure {}

        try git("add", "b.txt")
        let amendDiff = try await WorkingTree.stagedDiff(amend: true, in: repo)
        XCTAssertTrue(amendDiff.contains("+a") && amendDiff.contains("+b"), "the whole amended commit")
        let amended = try await WorkingTree.commitIndex(message: "Add a and b", amend: true, in: repo)
        XCTAssertEqual(amended.amended, root1.hash)
        let out4 = try await output(["log", "--format=%s"])
        XCTAssertEqual(out4, "Add a and b\n")
    }

    func testRollingBackAnUnstagedChangeKeepsWhatIsStaged() async throws {
        try write("a.txt", "one\n")
        try commitAll("Initial import")
        try write("a.txt", "staged\n")
        try git("add", "a.txt")
        try write("a.txt", "newer\n")
        let s = try await status()
        let (record, failure) = try await WorkingTree.rollbackToIndex([try entry("a.txt", .unstaged, in: s)], in: repo)
        XCTAssertNil(failure)
        XCTAssertEqual(try read("a.txt"), "staged\n")
        _ = await WorkingTree.undo(record)
        XCTAssertEqual(try read("a.txt"), "newer\n")
    }

    func testRollbackSendsStagedChangesToHeadAndUnstagedOnesToTheIndex() async throws {
        try write("a.txt", "one\n")
        try write("b.txt", "bee\n")
        try commitAll("Initial import")
        try write("a.txt", "staged\n")
        try git("add", "a.txt")
        try write("a.txt", "newer\n")
        try write("b.txt", "BEE staged\n")
        try git("add", "b.txt")
        try write("b.txt", "BEE newer\n")

        // a.txt's unstaged half goes back to what is staged; b.txt's staged half takes all of it back to HEAD.
        var s = try await status()
        let (record, failure) = try await WorkingTree.rollbackStaging([try entry("a.txt", .unstaged, in: s), try entry("b.txt", .staged, in: s),
                                                                      try entry("b.txt", .unstaged, in: s)], in: repo)
        XCTAssertNil(failure)
        XCTAssertEqual(try read("a.txt"), "staged\n")
        XCTAssertEqual(try read("b.txt"), "bee\n")
        s = try await status()
        XCTAssertEqual(s.staged.map(\.path), ["a.txt"])
        XCTAssertTrue(s.unstaged.isEmpty)

        // ⌘Z: both files and b.txt's staged version come back.
        _ = await WorkingTree.undo(record)
        XCTAssertEqual(try read("a.txt"), "newer\n")
        XCTAssertEqual(try read("b.txt"), "BEE newer\n")
        let staged = try await output(["show", ":b.txt"])
        XCTAssertEqual(staged, "BEE staged\n")
        record.discard()
    }

    func testUnstagingLinesOfAStagedDeletionKeepsTheRest() async throws {
        try write("a.txt", "one\ntwo\nthree\n")
        try commitAll("Initial import")
        try git("rm", "-q", "a.txt")
        let s = try await status()
        _ = try await WorkingTree.moveLines([ChangeLine(removed: true, line: 1, text: "two")], of: try entry("a.txt", .staged, in: s), in: repo)
        let index = try await output(["show", ":a.txt"])
        XCTAssertEqual(index, "two\n")
        let mode = try await output(["ls-files", "-s", "a.txt"])
        XCTAssertTrue(mode.hasPrefix("100644 "))
    }

    func testAStagedDeletionStaysInTheFileListButAMovedFileDoesNot() async throws {
        try write("gone.txt", "old\n")
        try write("a.txt", "a\n")
        try commitAll("Initial import")
        try git("rm", "-q", "gone.txt")
        try git("mv", "a.txt", "b.txt")
        let files = await Git.listFiles(in: repo)
        XCTAssertEqual(files.sorted(), ["b.txt", "gone.txt"])
    }

    func testTheListShowsStagedThenUnstagedWithRowsOfTheirOwn() async throws {
        try write("a.txt", "one\n")
        try commitAll("Initial import")
        try write("a.txt", "staged\n")
        try git("add", "a.txt")
        try write("a.txt", "newer\n")
        try write("new.txt", "fresh\n")
        let s = try await status()
        let changes = s.staged + s.unstaged
        let rows = ChangeTree.rows(changes: changes, flat: true, collapsed: [], filter: "", splitUnversioned: true)
        XCTAssertEqual(rows.map(\.id), ["g:staged", ChangeRow.fileID(try entry("a.txt", .staged, in: s)), "g:changes", "f:a.txt",
                                         "g:unversioned", "f:new.txt"])
        XCTAssertNotEqual(ChangeRow.fileID(try entry("a.txt", .staged, in: s)), "f:a.txt")
        XCTAssertEqual(ChangeRow.path(ofFileID: rows[1].id), "a.txt")
        // A group's row stands for its own files only.
        XCTAssertEqual(ChangeTree.files(for: ["g:staged"], in: changes).map(\.stage), [.staged])
        XCTAssertEqual(ChangeTree.files(for: ["f:a.txt"], in: changes).map(\.stage), [.unstaged])
        // The usual list keeps its two groups.
        let usual = ChangeTree.rows(changes: s.changes, flat: true, collapsed: [], filter: "", splitUnversioned: true)
        XCTAssertEqual(usual.map(\.id), ["g:changes", "f:a.txt", "g:unversioned", "f:new.txt"])
    }

    func testTheViewerComparesTheIndexOnEitherSide() async throws {
        try write("a.txt", "one\ntwo\n")
        try commitAll("Initial import")
        try write("a.txt", "ONE\ntwo\n")
        try git("add", "a.txt")
        try write("a.txt", "ONE\nTWO\n")

        let staged = await DiffLoader.load(DiffRequest(root: repo, path: "a.txt", kind: .modified, source: .staged(base: "HEAD")))
        XCTAssertEqual(staged.left.lines, ["one", "two"])
        XCTAssertEqual(staged.right.lines, ["ONE", "two"])
        XCTAssertNil(staged.editing, "the index is not edited here")
        let unstaged = await DiffLoader.load(DiffRequest(root: repo, path: "a.txt", kind: .modified, source: .worktree(base: Git.indexRev)))
        XCTAssertEqual(unstaged.left.lines, ["ONE", "two"])
        XCTAssertEqual(unstaged.right.lines, ["ONE", "TWO"])
        XCTAssertEqual(unstaged.hunks.count, 1)
    }
}

/// The same, on a repository on another computer (#13), with a local shell standing in for ssh as in `SSHTests`.
final class RemoteStagingTests: StagingTests {
    private static var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))?

    override var repo: URL { .ssh(SSHTarget(user: "test", host: "stand-in"), path: root.path) }

    override func setUp() async throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        try await super.setUp()
    }

    override func tearDown() async throws {
        try await super.tearDown()
        if let saved = Self.savedLauncher { SSH.launcher = saved }
    }
}
