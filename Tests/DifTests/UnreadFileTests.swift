import XCTest
@testable import DifKit

/// What could not be read is not taken for what is not there (#172): without its committed version a changed file showed
/// whole, as a new one, until another file had been looked at. The same cases as in `git.rs` and `viewer.rs`.
@MainActor
final class UnreadFileTests: XCTestCase {
    private var root: URL!
    private var branch: URL { root.appendingPathComponent(".git/refs/heads/main") }
    private var away: URL { root.appendingPathComponent(".git/away") }

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-unread-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: root) }

    @discardableResult private func git(succeeds: Bool = true, _ arguments: String...) throws -> String {
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false",
                             "-c", "core.autocrlf=false"] + arguments
        process.currentDirectoryURL = root
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let output = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus == 0, succeeds, "git \(arguments.joined(separator: " "))")
        return String(decoding: output, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func write(_ path: String, _ text: String) throws {
        let file = root.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: file)
    }

    private func commit(_ message: String) throws {
        try git("add", "-A")
        try git("commit", "-q", "-m", message)
    }

    private func move(_ from: URL, _ to: URL) throws { try FileManager.default.moveItem(at: from, to: to) }

    func testAVersionThatCannotBeReadIsNotAMissingOne() async throws {
        func read(_ rev: String, _ path: String) async -> String {
            do {
                guard let data = try await Git.readBlob(rev: rev, path: path, in: root) else { return "none" }
                return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .newlines)
            } catch { return "unread" }
        }
        func check(_ rev: String, _ path: String, _ expected: String, line: UInt = #line) async {
            let found = await read(rev, path)
            XCTAssertEqual(found, expected, "\(rev):\(path)", line: line)
        }
        try write("a.txt", "one\n")
        try write("docs/a[1].txt", "bracket\n")
        try commit("Start")
        let first = try git("rev-parse", "HEAD")
        // A submodule, which is no file, and a file only the index has.
        try git("update-index", "--add", "--cacheinfo", "160000,\(first),lib")
        try git("commit", "-q", "-m", "A library")
        try write("staged.txt", "staged\n")
        try git("add", "staged.txt")

        for rev in ["HEAD", first, Git.indexRev] {
            await check(rev, "a.txt", "one")
            await check(rev, "docs/a[1].txt", "bracket")
            await check(rev, "staged.txt", rev == Git.indexRev ? "staged" : "none")
            for path in ["gone.txt", "docs", "lib", "docs/a1.txt"] { await check(rev, path, "none") }
        }
        await check(Git.emptyTree, "a.txt", "none")

        // The branch, then the index, cannot be read.
        try move(branch, away)
        await check("HEAD", "a.txt", "unread")
        await check(first, "a.txt", "one")
        try move(away, branch)
        let index = root.appendingPathComponent(".git/index")
        try move(index, away)
        try Data("no index".utf8).write(to: index)
        await check(Git.indexRev, "a.txt", "unread")
        await check("HEAD", "a.txt", "one")
        try FileManager.default.removeItem(at: index)
        try move(away, index)
        await check(Git.indexRev, "a.txt", "one")

        // A conflict: only what both sides started from has all three versions.
        try commit("A staged file")
        try git("checkout", "-q", "-b", "other")
        try write("a.txt", "theirs\n")
        try write("both.txt", "theirs\n")
        try commit("Theirs")
        try git("checkout", "-q", "main")
        try write("a.txt", "ours\n")
        try write("both.txt", "ours\n")
        try commit("Ours")
        try git(succeeds: false, "merge", "-q", "other")
        await check(":1", "a.txt", "one")
        await check(":3", "a.txt", "theirs")
        await check(":1", "both.txt", "none")
        await check(":3", "both.txt", "theirs")
        await check(Git.indexRev, "both.txt", "none")
    }

    /// Waits for the viewer and says what it shows.
    private func settled(_ viewer: ViewerModel) async throws -> String {
        for _ in 0..<2000 where viewer.isLoading { try await Task.sleep(nanoseconds: 5_000_000) }
        let doc = try XCTUnwrap(viewer.document)
        guard case .text = doc.content else { return "not read" }
        return "\(doc.right.lines.count) lines, -\(doc.deletions) +\(doc.additions)"
    }

    func testAFileThatCouldNotBeReadIsReadAgain() async throws {
        func check(_ viewer: ViewerModel, _ expected: String, line: UInt = #line) async throws {
            let shown = try await settled(viewer)
            XCTAssertEqual(shown, expected, line: line)
        }
        try write("notes.txt", "one\ntwo\nthree\n")
        try commit("Start")
        let first = try git("rev-parse", "HEAD")
        try write("notes.txt", "one\ntwo, changed\nthree\n")
        let local = DiffRequest(root: root, path: "notes.txt", oldPath: nil, kind: .modified, source: .worktree(base: "HEAD"))

        // The branch cannot be read for a moment, as when something writes it.
        let viewer = ViewerModel()
        try move(branch, away)
        viewer.open(local)
        try await check(viewer, "not read")
        viewer.reloadIfStale(base: nil)
        try await check(viewer, "not read")
        try move(away, branch)
        viewer.reloadIfStale(base: nil)
        try await check(viewer, "3 lines, -1 +1")

        // Already on screen, it stays there until it can be read again.
        try move(branch, away)
        try write("notes.txt", "one\ntwo, changed\nthree\nfour\n")
        viewer.reloadIfStale(base: nil)
        try await check(viewer, "3 lines, -1 +1")
        try move(away, branch)
        viewer.reloadIfStale(base: nil)
        try await check(viewer, "4 lines, -1 +2")

        // A commit's change is asked for again too, though a commit never changes.
        try git("commit", "-q", "-a", "-m", "More")
        let second = try git("rev-parse", "HEAD"), version = try git("rev-parse", "\(first):notes.txt")
        let object = root.appendingPathComponent(".git/objects/\(version.prefix(2))/\(version.dropFirst(2))")
        let shown = DiffRequest(root: root, path: "notes.txt", oldPath: nil, kind: .modified, source: .commit(hash: second, parent: first))
        try move(object, away)
        viewer.open(shown)
        try await check(viewer, "not read")
        try move(away, object)
        viewer.open(shown)
        try await check(viewer, "4 lines, -1 +2")

        // Nobody asks: it is read again by itself, where the message is and where the file is on screen already.
        func byItself(_ expected: String, line: UInt = #line) async throws {
            let started = Date()
            var shown = try await settled(viewer)
            while shown != expected, Date().timeIntervalSince(started) < 20 {
                try await Task.sleep(nanoseconds: 20_000_000)
                shown = try await settled(viewer)
            }
            XCTAssertEqual(shown, expected, line: line)
        }
        try move(branch, away)
        try write("notes.txt", "one\ntwo\nthree\nfour, changed\n")
        viewer.open(local)
        try await check(viewer, "not read")
        try move(away, branch)
        try await byItself("4 lines, -2 +2")
        try move(branch, away)
        try write("notes.txt", "one\n")
        viewer.reloadIfStale(base: nil)
        try await check(viewer, "4 lines, -2 +2")
        try move(away, branch)
        try await byItself("1 lines, -3 +0")

        // What the commit really does not have is new, whatever the list said.
        try write("new.txt", "new\n")
        viewer.open(DiffRequest(root: root, path: "new.txt", oldPath: nil, kind: .modified, source: .worktree(base: "HEAD")))
        try await check(viewer, "1 lines, -0 +1")
    }

    /// A file written again while its diff was being made, by a tool that empties it first, say: what was read is old by
    /// the time it shows, so the next look reads it again.
    func testAFileWrittenWhileItIsReadIsReadAgain() async throws {
        try write("notes.txt", "one\n")
        try commit("Start")
        try write("notes.txt", "")
        let viewer = ViewerModel()
        viewer.open(DiffRequest(root: root, path: "notes.txt", oldPath: nil, kind: .modified, source: .worktree(base: "HEAD")))
        // The load begins on this thread and goes on on others: long enough for the empty file to be read. It shows only
        // once this thread is free again.
        for _ in 0..<5 { await Task.yield() }
        usleep(400_000)
        try write("notes.txt", "one\ntwo\n")
        _ = try await settled(viewer)
        viewer.reloadIfStale(base: nil)
        let shown = try await settled(viewer)
        XCTAssertEqual(shown, "2 lines, -0 +1")
    }

    /// What is there and kept from others, and what is not there, here and on another computer (#13).
    func testAFileKeptFromOthersIsNotAMissingOne() async throws {
        let launcher = SSH.launcher
        defer { SSH.launcher = launcher }
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        try write("notes.txt", "one\n")
        try write("docs/guide.txt", "guide\n")
        let file = root.appendingPathComponent("notes.txt")
        for place in [root!, URL.ssh(SSHTarget(user: "test", host: "stand-in"), path: root.path)] {
            let text = try await HostFiles.readOrExplain(place.appendingPathComponent("notes.txt"))
            XCTAssertEqual(text, Data("one\n".utf8))
            for path in ["docs", "gone.txt", "notes.txt/inside"] {
                let nothing = try await HostFiles.readOrExplain(place.appendingPathComponent(path))
                XCTAssertNil(nothing, path)
            }
            chmod(file.path, 0o000)
            let unread = await DiffLoader.load(DiffRequest(root: place, path: "notes.txt", oldPath: nil, kind: .untracked, source: .worktree(base: "HEAD")))
            // Root may read everything.
            XCTAssertTrue(unread.isUnread || getuid() == 0)
            chmod(file.path, 0o644)
        }
        // A computer that does not answer: its files are not new ones.
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "echo 'ssh: connect to host stand-in port 22: Connection refused' >&2; exit 255"]) }
        let there = URL.ssh(SSHTarget(user: "test", host: "stand-in-away"), path: root.path)
        let doc = await DiffLoader.load(DiffRequest(root: there, path: "notes.txt", oldPath: nil, kind: .modified, source: .worktree(base: "HEAD")))
        XCTAssertTrue(doc.isUnread)
    }
}
