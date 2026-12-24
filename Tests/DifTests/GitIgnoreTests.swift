import XCTest
@testable import DifKit

/// "Add to .gitignore" and "Add to .git/info/exclude": the line written for a path, how it joins a file, and, against
/// real repositories, that git then leaves out exactly that path and that undoing gives the file back.
final class GitIgnoreTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default

    override func setUp() async throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-ignore-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
    }

    private func write(_ path: String, _ text: String = "x\n") throws {
        let url = root.appendingPathComponent(path)
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    private func untracked() async throws -> [String] {
        try await Git.status(in: root).changes.filter { $0.kind == .untracked }.map(\.path).sorted()
    }

    func testAPatternIsAnchoredAndEscaped() {
        XCTAssertEqual(GitIgnore.pattern(for: ".wiscode", isDirectory: true), "/.wiscode/")
        XCTAssertEqual(GitIgnore.pattern(for: "build/out.log", isDirectory: false), "/build/out.log")
        XCTAssertEqual(GitIgnore.pattern(for: "a*b?[c].txt", isDirectory: false), "/a\\*b\\?\\[c].txt")
        XCTAssertEqual(GitIgnore.pattern(for: "back\\slash", isDirectory: false), "/back\\\\slash")
        XCTAssertEqual(GitIgnore.pattern(for: "two  ", isDirectory: false), "/two\\ \\ ")
        // At the start of a line these would be a comment or a negation; after the slash they are plain.
        XCTAssertEqual(GitIgnore.pattern(for: "#notes", isDirectory: false), "/#notes")
        XCTAssertEqual(GitIgnore.pattern(for: "!keep", isDirectory: false), "/!keep")
    }

    func testPatternsJoinTheFileInItsOwnLineEndingsAndOnlyOnce() throws {
        XCTAssertEqual(GitIgnore.appending(["/a/"], to: Data()).map { String(decoding: $0, as: UTF8.self) }, "/a/\n")
        XCTAssertEqual(GitIgnore.appending(["/b"], to: Data("*.log".utf8)).map { String(decoding: $0, as: UTF8.self) }, "*.log\n/b\n")
        XCTAssertEqual(GitIgnore.appending(["/b", "/c"], to: Data("*.log\r\n/b\r\n".utf8)).map { String(decoding: $0, as: UTF8.self) },
                       "*.log\r\n/b\r\n/c\r\n")
        XCTAssertNil(GitIgnore.appending(["/b", "/b"], to: Data("/b\n".utf8)))
        XCTAssertEqual(GitIgnore.appending(["/d", "/d"], to: Data()).map { String(decoding: $0, as: UTF8.self) }, "/d\n")
    }

    func testAFolderAddedToGitignoreLeavesTheListAndUndoTakesTheFileAway() async throws {
        try write(".wiscode/ci-cache/flutter/a.dart")
        try write(".wiscode/runtime-assets/b.json")
        try write("lib/.wiscode/c.txt")  // the same name elsewhere stays
        try write("notes.md")
        let url = root.appendingPathComponent(".gitignore")
        let added = try await WorkingTree.addIgnorePatterns([GitIgnore.pattern(for: ".wiscode", isDirectory: true)], to: url, in: root)
        let record = try XCTUnwrap(added)
        defer { record.discard() }
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "/.wiscode/\n")
        let left = try await untracked()
        XCTAssertEqual(left, [".gitignore", "lib/.wiscode/c.txt", "notes.md"])
        // Again: nothing to add.
        let again = try await WorkingTree.addIgnorePatterns(["/.wiscode/"], to: url, in: root)
        XCTAssertNil(again)

        let result = await WorkingTree.undo(record)
        XCTAssertEqual(result.skipped, 0)
        XCTAssertFalse(fm.fileExists(atPath: url.path), "the .gitignore made for it is gone again")
        let back = try await untracked()
        XCTAssertEqual(back.count, 4)
    }

    func testAWildcardInANameIgnoresOnlyThatFile() async throws {
        try write("a*b.txt")
        try write("aXb.txt")
        try write("[x].md")
        try write("x.md")
        let url = root.appendingPathComponent(".gitignore")
        let patterns = [GitIgnore.pattern(for: "a*b.txt", isDirectory: false), GitIgnore.pattern(for: "[x].md", isDirectory: false)]
        let added = try await WorkingTree.addIgnorePatterns(patterns, to: url, in: root)
        let record = try XCTUnwrap(added)
        defer { record.discard() }
        let left = try await untracked()
        XCTAssertEqual(left, [".gitignore", "aXb.txt", "x.md"])
    }

    func testUndoGivesAnExistingFileBackAsItWas() async throws {
        try write(".gitignore", "*.log")
        try write("tmp/x.txt")
        let url = root.appendingPathComponent(".gitignore")
        let added = try await WorkingTree.addIgnorePatterns(["/tmp/"], to: url, in: root)
        let record = try XCTUnwrap(added)
        defer { record.discard() }
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "*.log\n/tmp/\n")
        _ = await WorkingTree.undo(record)
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "*.log")
    }

    func testTheExcludeFileIsThisClonesOwnEvenInALinkedWorkTree() async throws {
        let exclude = try await WorkingTree.excludeFile(in: root)
        XCTAssertEqual(exclude.resolvingSymlinksInPath().path, root.appendingPathComponent(".git/info/exclude").resolvingSymlinksInPath().path)

        try write("a.txt")
        try git("add", "-A")
        try git("commit", "-q", "-m", "Initial import")
        let linked = root.appendingPathComponent("linked")
        try git("worktree", "add", "-q", linked.path, "-b", "side")
        let fromLinked = try await WorkingTree.excludeFile(in: linked)
        XCTAssertEqual(fromLinked.resolvingSymlinksInPath().path, exclude.resolvingSymlinksInPath().path)

        try write("linked/scratch/y.txt")
        let added = try await WorkingTree.addIgnorePatterns(["/scratch/"], to: fromLinked, in: linked)
        let record = try XCTUnwrap(added)
        defer { record.discard() }
        let status = try await Git.status(in: linked)
        XCTAssertFalse(status.changes.contains { $0.path.hasPrefix("scratch/") })
        XCTAssertFalse(fm.fileExists(atPath: linked.appendingPathComponent(".gitignore").path), "nothing to commit")
    }
}
