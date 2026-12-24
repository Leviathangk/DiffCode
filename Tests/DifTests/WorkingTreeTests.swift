import XCTest
@testable import DifKit

final class HunkPatchTests: XCTestCase {
    private func data(_ text: String) -> Data { Data(text.utf8) }

    private func revert(_ hunk: Hunk, old: String, new: String) -> String? {
        HunkPatch.revert(hunk, old: data(old), new: data(new)).map { String(decoding: $0, as: UTF8.self) }
    }

    func testLinesKeepTheirTerminators() {
        let text = data("a\r\nb\n\nlast")
        XCTAssertEqual(HunkPatch.lineRanges(text).map { String(decoding: text.subdata(in: $0), as: UTF8.self) },
                       ["a\r\n", "b\n", "\n", "last"])
        XCTAssertEqual(HunkPatch.lineRanges(Data()), [])
        // The same count as the text shown on screen, whatever the endings.
        for sample in ["", "x", "x\n", "x\n\n", "a\r\nb\r\n", "\n"] {
            XCTAssertEqual(HunkPatch.lineRanges(data(sample)).count, TextCodec.splitLines(sample).count, sample.debugDescription)
        }
    }

    func testAModifiedHunkIsPutBackAndTheRestIsLeftAlone() {
        let old = "one\ntwo\nthree\nfour\n"
        let new = "one\nTWO\nTWO-B\nthree\nFOUR\n"
        // Hunk 0: old line 1 ("two") became new lines 1...2.
        XCTAssertEqual(revert(Hunk(leftStart: 1, leftCount: 1, rightStart: 1, rightCount: 2), old: old, new: new),
                       "one\ntwo\nthree\nFOUR\n")
        // Hunk 1: old line 3 ("four") became new line 4.
        XCTAssertEqual(revert(Hunk(leftStart: 3, leftCount: 1, rightStart: 4, rightCount: 1), old: old, new: new),
                       "one\nTWO\nTWO-B\nthree\nfour\n")
    }

    func testAddedLinesAreRemovedAndDeletedLinesComeBack() {
        XCTAssertEqual(revert(Hunk(leftStart: 1, leftCount: 0, rightStart: 1, rightCount: 2), old: "a\nd\n", new: "a\nb\nc\nd\n"), "a\nd\n")
        XCTAssertEqual(revert(Hunk(leftStart: 1, leftCount: 2, rightStart: 1, rightCount: 0), old: "a\nb\nc\nd\n", new: "a\nd\n"), "a\nb\nc\nd\n")
        // At the very start and the very end.
        XCTAssertEqual(revert(Hunk(leftStart: 0, leftCount: 1, rightStart: 0, rightCount: 0), old: "a\nb\n", new: "b\n"), "a\nb\n")
        XCTAssertEqual(revert(Hunk(leftStart: 2, leftCount: 0, rightStart: 2, rightCount: 1), old: "a\nb\n", new: "a\nb\nc\n"), "a\nb\n")
    }

    func testAMissingFinalNewlineIsRestoredExactly() {
        // git reports the last line as changed when only its newline differs, so the hunk covers it.
        XCTAssertEqual(revert(Hunk(leftStart: 1, leftCount: 1, rightStart: 1, rightCount: 2), old: "a\nb", new: "a\nb\nc\n"), "a\nb")
        XCTAssertEqual(revert(Hunk(leftStart: 1, leftCount: 2, rightStart: 1, rightCount: 1), old: "a\nb\nc\n", new: "a\nb"), "a\nb\nc\n")
    }

    func testPiecesThatStopBeingLastGetTheirNewline() {
        // Whitespace-insensitive diffs can leave a newline-less last line outside the hunk.
        XCTAssertEqual(revert(Hunk(leftStart: 2, leftCount: 1, rightStart: 2, rightCount: 0), old: "a\nb\nc\n", new: "a\nb"), "a\nb\nc\n")
        XCTAssertEqual(revert(Hunk(leftStart: 1, leftCount: 1, rightStart: 0, rightCount: 0), old: "a\nb", new: "x\n"), "b\nx\n")
        XCTAssertEqual(revert(Hunk(leftStart: 1, leftCount: 1, rightStart: 1, rightCount: 0), old: "a\r\nb\r\n", new: "a"), "a\r\nb\r\n")
    }

    func testOtherLinesKeepTheirBytes() {
        // A GB18030 line and a CRLF line outside the hunk come through untouched.
        var new = Data([0xD6, 0xD0, 0xCE, 0xC4, 0x0D, 0x0A])
        new.append(data("changed\nend\n"))
        var old = Data([0xD6, 0xD0, 0xCE, 0xC4, 0x0D, 0x0A])
        old.append(data("original\nend\n"))
        XCTAssertEqual(HunkPatch.revert(Hunk(leftStart: 1, leftCount: 1, rightStart: 1, rightCount: 1), old: old, new: new), old)
    }

    func testAHunkThatDoesNotFitIsRefused() {
        XCTAssertNil(revert(Hunk(leftStart: 3, leftCount: 2, rightStart: 0, rightCount: 1), old: "a\nb\n", new: "c\n"))
        XCTAssertNil(revert(Hunk(leftStart: 0, leftCount: 1, rightStart: 1, rightCount: 4), old: "a\nb\n", new: "c\n"))
        XCTAssertNil(HunkPatch.revert(Hunk(leftStart: 0, leftCount: 1, rightStart: 0, rightCount: 1),
                                      old: Data([0xFF, 0xFE, 0x61, 0x00]), new: Data([0xFF, 0xFE, 0x62, 0x00])))
    }
}

/// Rollback, delete and undo against a real repository in a temporary directory.
class WorkingTreeTests: XCTestCase {
    var root: URL!
    /// What the operations are given: the folder itself here, the same folder on "another computer" in
    /// `RemoteWorkingTreeTests`.
    var repo: URL { root }
    let fm = FileManager.default
    let cart = (1...20).map { "val line\($0) = \($0)" }.joined(separator: "\n") + "\n"

    override func setUp() async throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-edit-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: root.appendingPathComponent("src"), withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try write("src/Cart.kt", cart)
        try write("src/Legacy.kt", "class Legacy\n")
        try write("docs.md", "# Docs\n\nSome text that stays the same.\nMore text.\n")
        try write("run.sh", "#!/bin/sh\necho one\necho two\n")
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: root.appendingPathComponent("run.sh").path)
        try write("a*.txt", "star\n")
        try write("ab.txt", "plain\n")
        try git("add", "-A")
        try git("commit", "-q", "-m", "Initial import")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
    }

    func write(_ path: String, _ text: String) throws {
        try Data(text.utf8).write(to: root.appendingPathComponent(path))
    }

    func read(_ path: String) -> String? {
        (try? Data(contentsOf: root.appendingPathComponent(path))).map { String(decoding: $0, as: UTF8.self) }
    }

    func exists(_ path: String) -> Bool { fm.fileExists(atPath: root.appendingPathComponent(path).path) }

    func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Dif Tests", "-c", "user.email=tests@example.invalid", "-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    func changes() async throws -> [String: FileChange] {
        Dictionary(uniqueKeysWithValues: try await Git.status(in: repo).changes.map { ($0.path, $0) })
    }

    func edited(_ line: Int...) -> String {
        (1...20).map { line.contains($0) ? "val line\($0) = CHANGED" : "val line\($0) = \($0)" }.joined(separator: "\n") + "\n"
    }

    // MARK: Rollback

    func testRollbackRestoresModifiedAndDeletedFilesStagedOrNot() async throws {
        try write("src/Cart.kt", edited(5))
        try git("add", "src/Cart.kt")
        try write("src/Cart.kt", edited(5, 9))          // staged and then edited again
        try fm.removeItem(at: root.appendingPathComponent("src/Legacy.kt"))
        try git("rm", "-q", "--cached", "docs.md")       // staged deletion, file still on disk
        try fm.removeItem(at: root.appendingPathComponent("docs.md"))
        var now = try await changes()
        XCTAssertEqual(Set(now.keys), ["src/Cart.kt", "src/Legacy.kt", "docs.md"])

        let (record, failure) = try await WorkingTree.rollback(Array(now.values), in: repo)
        XCTAssertNil(failure)
        now = try await changes()
        XCTAssertTrue(now.isEmpty, "\(now.keys)")
        XCTAssertEqual(read("src/Cart.kt"), cart)
        XCTAssertEqual(read("src/Legacy.kt"), "class Legacy\n")
        XCTAssertTrue(exists("docs.md"))

        // Undo brings the edits and the deletions back.
        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 0)
        XCTAssertEqual(read("src/Cart.kt"), edited(5, 9))
        XCTAssertFalse(exists("src/Legacy.kt"))
        XCTAssertFalse(exists("docs.md"))
        now = try await changes()
        XCTAssertEqual(now["src/Cart.kt"]?.kind, .modified)
        XCTAssertEqual(now["src/Legacy.kt"]?.kind, .deleted)
        XCTAssertEqual(now["docs.md"]?.kind, .deleted)
    }

    func testRollbackOfAnAddedFileOnlyUnstagesIt() async throws {
        try write("src/New.kt", "class New\n")
        try git("add", "src/New.kt")
        try write("src/New.kt", "class New // edited after staging\n")
        try write("loose.txt", "untracked\n")
        var now = try await changes()
        XCTAssertEqual(now["src/New.kt"]?.kind, .added)

        let (record, _) = try await WorkingTree.rollback(Array(now.values), in: repo)
        now = try await changes()
        XCTAssertEqual(now["src/New.kt"]?.kind, .untracked)
        XCTAssertEqual(read("src/New.kt"), "class New // edited after staging\n")
        XCTAssertEqual(read("loose.txt"), "untracked\n", "untracked files are never rolled back")

        _ = await WorkingTree.undo(record)
        now = try await changes()
        XCTAssertEqual(now["src/New.kt"]?.kind, .added)
    }

    func testRollbackOfARenameBringsTheOldNameBack() async throws {
        try git("mv", "docs.md", "guide.md")
        try write("guide.md", "# Docs\n\nSome text that stays the same.\nMore text.\nA new last line.\n")
        var now = try await changes()
        XCTAssertEqual(now["guide.md"]?.kind, .renamed)
        XCTAssertEqual(now["guide.md"]?.oldPath, "docs.md")

        let (record, _) = try await WorkingTree.rollback(Array(now.values), in: repo)
        now = try await changes()
        XCTAssertTrue(now.isEmpty, "\(now.keys)")
        XCTAssertTrue(exists("docs.md"))
        XCTAssertFalse(exists("guide.md"))

        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 0)
        now = try await changes()
        XCTAssertEqual(now["guide.md"]?.kind, .renamed)
        XCTAssertEqual(read("guide.md")?.hasSuffix("A new last line.\n"), true)
        XCTAssertFalse(exists("docs.md"))
    }

    func testPathsAreTakenLiterally() async throws {
        // Rolling back "a*.txt" must not touch "ab.txt", which the name would match as a pattern.
        try write("a*.txt", "star, edited\n")
        try write("ab.txt", "plain, edited\n")
        let now = try await changes()
        _ = try await WorkingTree.rollback([try XCTUnwrap(now["a*.txt"])], in: repo)
        XCTAssertEqual(read("a*.txt"), "star\n")
        XCTAssertEqual(read("ab.txt"), "plain, edited\n")
    }

    func testUndoLeavesAFileAloneOnceItHasChangedAgain() async throws {
        try write("src/Cart.kt", edited(5))
        try write("src/Legacy.kt", "class Legacy // edited\n")
        let now = try await changes()
        let (record, _) = try await WorkingTree.rollback(Array(now.values), in: repo)
        try write("src/Cart.kt", "something written after the rollback, long enough to differ in size\n")

        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 1)
        XCTAssertEqual(read("src/Cart.kt"), "something written after the rollback, long enough to differ in size\n")
        XCTAssertEqual(read("src/Legacy.kt"), "class Legacy // edited\n")
    }

    func testRollbackWithNothingToDoIsAnError() async throws {
        try write("loose.txt", "untracked\n")
        let now = try await changes()
        do {
            _ = try await WorkingTree.rollback(Array(now.values), in: repo)
            XCTFail("expected an error")
        } catch {}
        XCTAssertEqual(read("loose.txt"), "untracked\n")
    }

    func testAStaleListNeverUnstagesOrTrashesACommittedFile() async throws {
        // The list said "added"; by the time the user confirms, the file has been committed and edited again.
        try write("src/New.kt", "class New\n")
        try git("add", "src/New.kt")
        let stale = try await changes()
        XCTAssertEqual(stale["src/New.kt"]?.kind, .added)
        try git("commit", "-q", "-m", "Add New")
        try write("src/New.kt", "class New // edited\n")

        // Rollback goes by what HEAD has now: the file is restored, not dropped from the index.
        _ = try await WorkingTree.rollback(Array(stale.values), in: repo)
        XCTAssertEqual(read("src/New.kt"), "class New\n")
        var now = try await changes()
        XCTAssertTrue(now.isEmpty, "\(now.keys)")

        // Delete leaves it where it is.
        let (record, failed) = try await WorkingTree.trash(Array(stale.values), in: repo)
        XCTAssertTrue(record.entries.isEmpty)
        XCTAssertEqual(failed, ["src/New.kt"])
        XCTAssertTrue(exists("src/New.kt"))
        now = try await changes()
        XCTAssertTrue(now.isEmpty, "\(now.keys)")
    }

    func testAFailureFromGitLeavesEverythingAsItWas() async throws {
        try write("src/Cart.kt", edited(5))
        let now = try await changes()
        // Another git process holds the index, as an agent committing in the terminal would.
        let lock = root.appendingPathComponent(".git/index.lock")
        try Data().write(to: lock)
        let (record, failure) = try await WorkingTree.rollback(Array(now.values), in: repo)
        try fm.removeItem(at: lock)
        XCTAssertNotNil(failure)
        XCTAssertEqual(read("src/Cart.kt"), edited(5))
        // Undoing the part that was done (none of it) changes nothing either.
        _ = await WorkingTree.undo(record)
        XCTAssertEqual(read("src/Cart.kt"), edited(5))
    }

    // MARK: Hunks

    private func document(_ path: String) async throws -> (request: DiffRequest, document: DiffDocument) {
        let now = try await changes()
        let change = try XCTUnwrap(now[path])
        let request = DiffRequest(root: repo, path: change.path, oldPath: change.oldPath, kind: change.kind, source: .worktree(base: "HEAD"))
        return (request, await DiffLoader.load(request))
    }

    private func revert(_ path: String, hunk index: Int) async throws -> WorkingTree.HunkResult {
        let (request, doc) = try await document(path)
        return try await WorkingTree.revertHunk(request: request, hunk: doc.hunks[index],
                                                expectedLeft: doc.left.lines, expectedRight: doc.right.lines)
    }

    func testRevertingOneHunkLeavesTheOthers() async throws {
        try write("src/Cart.kt", edited(5, 12) + "val extra = true\n")
        let (_, before) = try await document("src/Cart.kt")
        XCTAssertEqual(before.hunks.count, 3)

        guard case .reverted(let record) = try await revert("src/Cart.kt", hunk: 1) else { return XCTFail("stale") }
        XCTAssertEqual(read("src/Cart.kt"), edited(5) + "val extra = true\n")
        let (_, after) = try await document("src/Cart.kt")
        XCTAssertEqual(after.hunks.count, 2)

        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 0)
        XCTAssertEqual(read("src/Cart.kt"), edited(5, 12) + "val extra = true\n")
    }

    func testRevertingTheLastHunkMakesTheFileCleanEvenIfItWasStaged() async throws {
        try write("src/Cart.kt", edited(5))
        try git("add", "src/Cart.kt")
        guard case .reverted = try await revert("src/Cart.kt", hunk: 0) else { return XCTFail("stale") }
        XCTAssertEqual(read("src/Cart.kt"), cart)
        let now = try await changes()
        XCTAssertNil(now["src/Cart.kt"], "nothing should be left staged")
    }

    func testRevertingAHunkKeepsTheFileExecutable() async throws {
        try write("run.sh", "#!/bin/sh\necho ONE\necho two\n")
        guard case .reverted = try await revert("run.sh", hunk: 0) else { return XCTFail("stale") }
        XCTAssertEqual(read("run.sh"), "#!/bin/sh\necho one\necho two\n")
        let mode = try fm.attributesOfItem(atPath: root.appendingPathComponent("run.sh").path)[.posixPermissions] as? Int
        XCTAssertEqual(mode, 0o755)
        let now = try await changes()
        XCTAssertNil(now["run.sh"])
    }

    func testAHunkIsNotRevertedOnceTheFileHasChangedUnderTheDiff() async throws {
        try write("src/Cart.kt", edited(5, 12))
        let (request, doc) = try await document("src/Cart.kt")
        // Something else rewrites the file after the diff was drawn: a line goes in above the hunk.
        try write("src/Cart.kt", "// inserted\n" + edited(5, 12))
        let result = try await WorkingTree.revertHunk(request: request, hunk: doc.hunks[1],
                                                      expectedLeft: doc.left.lines, expectedRight: doc.right.lines)
        guard case .stale = result else { return XCTFail("the stale diff was applied") }
        XCTAssertEqual(read("src/Cart.kt"), "// inserted\n" + edited(5, 12))
    }

    func testTwoRevertsUndoInOrder() async throws {
        try write("src/Cart.kt", edited(5, 12))
        guard case .reverted(let first) = try await revert("src/Cart.kt", hunk: 0) else { return XCTFail("stale") }
        guard case .reverted(let second) = try await revert("src/Cart.kt", hunk: 0) else { return XCTFail("stale") }
        XCTAssertEqual(read("src/Cart.kt"), cart)

        // The store carries the fresh stamp down the stack after each undo; do the same here.
        var earlier = first
        let undone = await WorkingTree.undo(second)
        XCTAssertEqual(read("src/Cart.kt"), edited(12))
        earlier.entries[0].after = undone.restored["src/Cart.kt"] ?? nil
        let again = await WorkingTree.undo(earlier)
        XCTAssertEqual(again.skipped, 0)
        XCTAssertEqual(read("src/Cart.kt"), edited(5, 12))
    }

    // MARK: Delete

    func testNewFilesGoToTheTrashAndComeBack() async throws {
        try write("scratch.txt", "untracked\n")
        try write("src/New.kt", "class New\n")
        try git("add", "src/New.kt")
        try write("src/Cart.kt", edited(5))
        var now = try await changes()

        let (record, failed) = try await WorkingTree.trash(Array(now.values), in: repo)
        defer {
            record.entries.compactMap(\.backup).forEach { try? fm.removeItem(at: $0) }
            record.discard()
        }
        XCTAssertEqual(failed, [])
        XCTAssertEqual(Set(record.entries.map(\.path)), ["scratch.txt", "src/New.kt"])
        XCTAssertFalse(exists("scratch.txt"))
        XCTAssertFalse(exists("src/New.kt"))
        XCTAssertEqual(read("src/Cart.kt"), edited(5), "a modified file is not something Delete touches")
        now = try await changes()
        XCTAssertEqual(Set(now.keys), ["src/Cart.kt"])

        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 0)
        XCTAssertEqual(read("scratch.txt"), "untracked\n")
        now = try await changes()
        XCTAssertEqual(now["scratch.txt"]?.kind, .untracked)
        XCTAssertEqual(now["src/New.kt"]?.kind, .added)
    }
}

/// The same, on a repository on another computer (#13): a local shell stands in for ssh, as in `SSHTests`, so the
/// copies, moves and checks run as commands "there", and the files are looked at here.
// MARK: Rename, move and delete in the file tree (#81)

extension WorkingTreeTests {
    func testATrackedFileIsRenamedWithGitMvAndComesBack() async throws {
        let record = try await WorkingTree.move("src/Cart.kt", to: "src/model/Basket.kt", in: repo)
        XCTAssertFalse(exists("src/Cart.kt"))
        XCTAssertEqual(read("src/model/Basket.kt"), cart)
        let now = try await changes()
        XCTAssertEqual(now["src/model/Basket.kt"]?.kind, .renamed, "\(now)")
        XCTAssertEqual(now["src/model/Basket.kt"]?.oldPath, "src/Cart.kt")

        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 0)
        XCTAssertEqual(read("src/Cart.kt"), cart)
        XCTAssertFalse(exists("src/model/Basket.kt"))
        XCTAssertFalse(exists("src/model"), "the folder the move made goes with it")
        let after = try await changes()
        XCTAssertEqual(after.count, 0, "\(after)")
    }

    func testAFolderMovesWithWhatGitDoesNotTrackInIt() async throws {
        try write("src/notes.txt", "mine\n")
        let record = try await WorkingTree.move("src", to: "lib/main", in: repo)
        XCTAssertEqual(read("lib/main/Legacy.kt"), "class Legacy\n")
        XCTAssertEqual(read("lib/main/notes.txt"), "mine\n")
        XCTAssertFalse(exists("src"))
        let now = try await changes()
        XCTAssertEqual(now["lib/main/Cart.kt"]?.kind, .renamed, "\(now)")
        XCTAssertEqual(now["lib/main/notes.txt"]?.kind, .untracked, "\(now)")

        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 0)
        XCTAssertEqual(read("src/notes.txt"), "mine\n")
        XCTAssertEqual(read("src/Cart.kt"), cart)
        XCTAssertFalse(exists("lib"))
        let after = try await changes()
        XCTAssertEqual(Set(after.keys), ["src/notes.txt"])
    }

    func testAnUntrackedFileIsMovedAsItIs() async throws {
        try write("scratch.txt", "draft\n")
        let record = try await WorkingTree.move("scratch.txt", to: "notes/scratch.txt", in: repo)
        XCTAssertEqual(read("notes/scratch.txt"), "draft\n")
        XCTAssertFalse(exists("scratch.txt"))
        _ = await WorkingTree.undo(record)
        XCTAssertEqual(read("scratch.txt"), "draft\n")
    }

    func testNothingIsMovedOntoWhatIsThere() async throws {
        do {
            _ = try await WorkingTree.move("docs.md", to: "run.sh", in: repo)
            XCTFail("moved onto run.sh")
        } catch {}
        XCTAssertEqual(read("run.sh"), "#!/bin/sh\necho one\necho two\n")
        XCTAssertTrue(exists("docs.md"))
    }

    func testATrackedFolderGoesAndComesBack() async throws {
        let (record, failed) = try await WorkingTree.trashPaths(["src"], in: repo)
        defer { record.discard() }
        XCTAssertEqual(failed, [])
        XCTAssertFalse(exists("src"))
        _ = await WorkingTree.undo(record)
        XCTAssertEqual(read("src/Cart.kt"), cart)
        let after = try await changes()
        XCTAssertEqual(after.count, 0, "\(after)")
    }

    func testAFileStagedAsNewLeavesTheIndexWithIt() async throws {
        try write("src/New.kt", "class New\n")
        try git("add", "src/New.kt")
        let (record, _) = try await WorkingTree.trashPaths(["src/New.kt"], in: repo)
        defer { record.discard() }
        let now = try await changes()
        XCTAssertNil(now["src/New.kt"], "\(now)")
        _ = await WorkingTree.undo(record)
        let after = try await changes()
        XCTAssertEqual(after["src/New.kt"]?.kind, .added, "\(after)")
    }

    func testTypedPathsAreChecked() {
        let taken: Set<String> = ["src", "src/Cart.kt", "docs.md"]
        func problem(_ text: String, from old: String = "src/Cart.kt") -> String? {
            WorkingTree.newPathProblem(text, from: old) { taken.contains($0) }
        }
        XCTAssertNil(problem("src/Basket.kt"))
        XCTAssertNil(problem("./lib/Cart.kt/"))
        XCTAssertNil(problem("src/Cart.kt"), "unchanged: nothing to do, nothing wrong")
        XCTAssertNil(problem("src/cart.kt"), "a change of case")
        XCTAssertNotNil(problem(""))
        XCTAssertNotNil(problem("docs.md"))
        XCTAssertNotNil(problem("/etc/Cart.kt"))
        XCTAssertNotNil(problem("../Cart.kt"))
        XCTAssertNotNil(problem("src//Cart.kt2"))
        XCTAssertNotNil(problem(".git/Cart.kt"))
        XCTAssertNotNil(problem("src/inner", from: "src"), "a folder into itself")
        XCTAssertEqual(WorkingTree.normalizedPath(" ./a/b/ "), "a/b")
    }
}

final class RemoteWorkingTreeTests: WorkingTreeTests {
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

    func testTheCopiesStayThereAndGoWithTheRecord() async throws {
        try write("src/Cart.kt", edited(5))
        let now = try await changes()
        let (record, _) = try await WorkingTree.rollback(Array(now.values), in: repo)
        let directory = try XCTUnwrap(record.directory)
        XCTAssertTrue(directory.isSSH)
        XCTAssertTrue(directory.path.hasPrefix(root.appendingPathComponent(".git/diffcode-undo/").path), directory.path)
        XCTAssertEqual(try String(contentsOfFile: directory.path + "/0", encoding: .utf8), edited(5))
        record.discard()
        for _ in 0..<100 where fm.fileExists(atPath: directory.path) { try await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertFalse(fm.fileExists(atPath: directory.path))
    }

    func testADeletedFileAndLinkComeBackAsTheyWere() async throws {
        try fm.createDirectory(at: root.appendingPathComponent("build/out"), withIntermediateDirectories: true)
        try write("build/out/a.bin", "1")
        try fm.createSymbolicLink(atPath: root.appendingPathComponent("latest").path, withDestinationPath: "build/out")
        let now = try await changes()
        let targets = now.values.filter { $0.path == "latest" || $0.path.hasPrefix("build/") }
        XCTAssertEqual(targets.count, 2, "\(now.keys)")
        let (record, failed) = try await WorkingTree.trash(targets, in: repo)
        defer { record.discard() }
        XCTAssertEqual(failed, [])
        XCTAssertFalse(exists("build/out/a.bin"))
        XCTAssertNil(try? fm.destinationOfSymbolicLink(atPath: root.appendingPathComponent("latest").path))

        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 0)
        XCTAssertEqual(read("build/out/a.bin"), "1")
        XCTAssertEqual(try fm.destinationOfSymbolicLink(atPath: root.appendingPathComponent("latest").path), "build/out")
    }
}
