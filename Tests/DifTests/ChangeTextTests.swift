import XCTest
@testable import DifKit

/// "Copy This Change" (#115): one change of the diff on screen, as `git diff -U0` writes it.
final class ChangeTextTests: XCTestCase {
    private func side(_ path: String?, _ lines: [String], newline: Bool = true) -> ChangeText.Side {
        ChangeText.Side(path: path, lines: lines, finalNewline: newline)
    }

    func testAChangeIsWrittenAsGitWritesIt() {
        let old = side("src/Cart.kt", ["package shop", "", "class Cart {", "    fun total() = 0", "    fun count() = 1", "}"])
        let new = side("src/Cart.kt", ["package shop", "", "class Cart {", "    fun total() = items.sumOf { it.price }",
                                       "    fun count() = 1", "    fun empty() = items.isEmpty()", "}"])
        // One line for one: no counts, and the class it is in after the `@@`.
        XCTAssertEqual(ChangeText.patch(Hunk(leftStart: 3, leftCount: 1, rightStart: 3, rightCount: 1), old: old, new: new),
                       "--- a/src/Cart.kt\n+++ b/src/Cart.kt\n@@ -4 +4 @@ class Cart {\n-    fun total() = 0\n+    fun total() = items.sumOf { it.price }\n")
        // Added after line 5: no lines on the left, placed after the line they follow.
        XCTAssertEqual(ChangeText.patch(Hunk(leftStart: 5, leftCount: 0, rightStart: 5, rightCount: 1), old: old, new: new),
                       "--- a/src/Cart.kt\n+++ b/src/Cart.kt\n@@ -5,0 +6 @@ class Cart {\n+    fun empty() = items.isEmpty()\n")
        // Nothing above starts a function: nothing after the `@@`.
        XCTAssertEqual(ChangeText.patch(Hunk(leftStart: 0, leftCount: 2, rightStart: 0, rightCount: 0), old: old, new: side("x", [])),
                       "--- a/src/Cart.kt\n+++ b/x\n@@ -1,2 +0,0 @@\n-package shop\n-\n")
        // A change that does not fit the lines is none.
        XCTAssertNil(ChangeText.patch(Hunk(leftStart: 5, leftCount: 3, rightStart: 0, rightCount: 1), old: old, new: new))
    }

    func testNewAndDeletedFilesAndAMissingLastLineBreak() {
        XCTAssertEqual(ChangeText.patch(Hunk(leftStart: 0, leftCount: 0, rightStart: 0, rightCount: 2),
                                        old: side(nil, []), new: side("added.txt", ["fresh", "file"], newline: false)),
                       "--- /dev/null\n+++ b/added.txt\n@@ -0,0 +1,2 @@\n+fresh\n+file\n\\ No newline at end of file\n")
        XCTAssertEqual(ChangeText.patch(Hunk(leftStart: 0, leftCount: 2, rightStart: 0, rightCount: 0),
                                        old: side("gone.txt", ["alpha", "beta"]), new: side(nil, [])),
                       "--- a/gone.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-alpha\n-beta\n")
        // The old last line lost nothing but its missing line break: said after the `-` line, as git does.
        XCTAssertEqual(ChangeText.patch(Hunk(leftStart: 2, leftCount: 1, rightStart: 2, rightCount: 1),
                                        old: side("n.txt", ["one", "two", "three"], newline: false), new: side("n.txt", ["one", "two", "three"])),
                       "--- a/n.txt\n+++ b/n.txt\n@@ -3 +3 @@ two\n-three\n\\ No newline at end of file\n+three\n")
        // Not the last line: nothing to say.
        XCTAssertEqual(ChangeText.patch(Hunk(leftStart: 0, leftCount: 1, rightStart: 0, rightCount: 1),
                                        old: side("n.txt", ["one", "two"], newline: false), new: side("n.txt", ["ONE", "two"], newline: false)),
                       "--- a/n.txt\n+++ b/n.txt\n@@ -1 +1 @@\n-one\n+ONE\n")
    }

    /// A line break typed at the end of a file that had none: the editor holds an empty last line, git does not.
    func testALineBreakTypedAtTheEndIsCopiedAsGitSeesIt() {
        let root = URL(fileURLWithPath: "/nowhere")
        // A new file: the app's own change covers every line of the editor's.
        let added = DiffDocument(left: .empty, right: TextBuffer(lines: ["a", "b", ""]),
                                 hunks: [Hunk(leftStart: 0, leftCount: 0, rightStart: 0, rightCount: 3)], language: .plain)
        added.rightFile = SideFile(exists: true, finalNewline: false)
        let new = DiffRequest(root: root, path: "new.txt", oldPath: nil, kind: .added, source: .worktree(base: "HEAD"))
        XCTAssertEqual(added.changeText(0, request: new, rightFinalNewline: false), "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+a\n+b\n")
        // A changed one: git's change, the old side still without its line break.
        let changed = DiffDocument(left: TextBuffer(lines: ["a", "b"]), right: TextBuffer(lines: ["x", "b", ""]),
                                   hunks: [Hunk(leftStart: 0, leftCount: 2, rightStart: 0, rightCount: 2)], language: .plain)
        changed.leftFile = SideFile(exists: true, finalNewline: false)
        changed.rightFile = SideFile(exists: true, finalNewline: false)
        let modified = DiffRequest(root: root, path: "n.txt", oldPath: nil, kind: .modified, source: .worktree(base: "HEAD"))
        XCTAssertEqual(changed.changeText(0, request: modified, rightFinalNewline: false),
                       "--- a/n.txt\n+++ b/n.txt\n@@ -1,2 +1,2 @@\n-a\n-b\n\\ No newline at end of file\n+x\n+b\n")
    }

    func testPathsAreQuotedAsGitQuotesThem() {
        XCTAssertEqual(ChangeText.label("a/", "src/main.rs"), "a/src/main.rs")
        XCTAssertEqual(ChangeText.label("b/", nil), "/dev/null")
        // A space: git ends the line with a tab, so a patch tool knows where the name ends.
        XCTAssertEqual(ChangeText.label("a/", "my file.txt"), "a/my file.txt\t")
        XCTAssertEqual(ChangeText.label("a/", "we\"ird\\name.txt"), "\"a/we\\\"ird\\\\name.txt\"")
        XCTAssertEqual(ChangeText.label("b/", "tab\tname\u{1}.txt"), "\"b/tab\\tname\\001.txt\"")
        XCTAssertEqual(ChangeText.label("b/", "del\u{7F} x"), "\"b/del\\177 x\"\t")
        // Names in Chinese stay readable (git with core.quotePath=false).
        XCTAssertEqual(ChangeText.label("a/", "文档/说明.md"), "a/文档/说明.md")
    }

    func testTheFunctionLineIsCutAt80BytesAndTrimmed() {
        let long = "function " + String(repeating: "x", count: 100)
        XCTAssertEqual(ChangeText.functionLine(before: 1, in: [long]), String(long.prefix(80)))
        XCTAssertEqual(ChangeText.functionLine(before: 2, in: ["fun main() {   ", "    body"]), "fun main() {")
        XCTAssertEqual(ChangeText.functionLine(before: 2, in: ["_private", "$dollar"]), "$dollar")
        XCTAssertNil(ChangeText.functionLine(before: 2, in: ["    indented", "// comment"]))
        XCTAssertNil(ChangeText.functionLine(before: 0, in: ["fun main() {"]))
        // Git's own `isspace` leaves a vertical tab alone.
        XCTAssertEqual(ChangeText.functionLine(before: 1, in: ["fun a() {\u{0B}"]), "fun a() {\u{0B}")
        // A character the 80th byte falls inside is left out rather than cut in two.
        let wide = "a" + String(repeating: "中", count: 30)
        XCTAssertEqual(ChangeText.functionLine(before: 1, in: [wide]), "a" + String(repeating: "中", count: 26))
    }

    // MARK: Against git itself

    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-changetext-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    @discardableResult
    private func git(_ arguments: String...) throws -> String { try git(arguments) }

    private func git(_ arguments: [String]) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false",
                             "-c", "core.quotePath=false"] + arguments
        process.currentDirectoryURL = root
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let output = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertTrue([0, 1].contains(process.terminationStatus), "git \(arguments.joined(separator: " "))")
        return String(decoding: output, as: UTF8.self)
    }

    private func write(_ path: String, _ text: String) throws {
        let url = root.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    /// git's patch for one file, as each of its changes would be copied: its `---`/`+++` lines, then one `@@` each.
    private func gitPatches(_ output: String) -> [String] {
        var header = "", hunks: [String] = []
        for line in output.components(separatedBy: "\n").dropLast() {
            if line.hasPrefix("--- ") || line.hasPrefix("+++ ") {
                header += line + "\n"
            } else if line.hasPrefix("@@ ") {
                hunks.append(line + "\n")
            } else if !hunks.isEmpty {
                hunks[hunks.count - 1] += line + "\n"
            }
        }
        return hunks.map { header + $0 }
    }

    /// Every change of every file, staged, committed and in the working tree, copied as git writes it.
    func testEveryChangeIsCopiedAsGitDiffU0WritesIt() async throws {
        let cart = "package shop\n\nclass Cart {\n    fun total() = 0\n    fun count() = 1\n}\n\nfun helper() {\n    println(\"a\")\n    println(\"b\")\n}\n"
        let long = "function_with_a_name_long_enough_to_be_cut_by_git_after_eighty_bytes_of_it_xxxxxxxxxx() {\n    one()\n}\n"
        try git("init", "-q")
        try write("src/Cart.kt", cart)
        try write("nonl.txt", "one\ntwo\nthree")
        try write("tail.txt", "a\nb")
        try write("gone.txt", "alpha\nbeta\n")
        try write("my file.txt", "x\n")
        try write("文档/说明.md", "# 标题\n\n第一段\n")
        try write("old-name.txt", "r1\nr2\nr3\nr4\n")
        try write("long.js", long)
        try git("add", "-A")
        try git("commit", "-qm", "init")

        try write("src/Cart.kt", "package shop\n\nclass Cart {\n    fun total() = items.sumOf { it.price }\n    fun count() = 1\n    fun empty() = items.isEmpty()\n}\n\nfun helper() {\n    println(\"b\")\n}\n")
        try write("nonl.txt", "one\ntwo\nthree\n")
        try write("tail.txt", "a\nc")
        try FileManager.default.removeItem(at: root.appendingPathComponent("gone.txt"))
        try write("my file.txt", "x\ny\n")
        try write("文档/说明.md", "# 标题\n\n第一段\n第二段\n")
        try FileManager.default.moveItem(at: root.appendingPathComponent("old-name.txt"), to: root.appendingPathComponent("new-name.txt"))
        try write("new-name.txt", "r1\nR2\nr3\nr4\n")
        try write("long.js", long.replacingOccurrences(of: "one()", with: "two()"))
        try write("added.txt", "fresh\nfile")
        try git("add", "-A")

        let files: [(path: String, old: String?, kind: FileChange.Kind)] = [
            ("src/Cart.kt", nil, .modified), ("nonl.txt", nil, .modified), ("tail.txt", nil, .modified), ("gone.txt", nil, .deleted),
            ("my file.txt", nil, .modified), ("文档/说明.md", nil, .modified), ("new-name.txt", "old-name.txt", .renamed),
            ("long.js", nil, .modified), ("added.txt", nil, .added),
        ]
        func check(_ source: DiffRequest.Source, _ diff: [String]) async throws {
            for file in files {
                let request = DiffRequest(root: root, path: file.path, oldPath: file.old, kind: file.kind, source: source)
                let doc = await DiffLoader.load(request)
                let expected = gitPatches(try git(diff + ["--"] + [file.old, file.path].compactMap { $0 }))
                XCTAssertEqual(doc.hunks.count, expected.count, file.path)
                XCTAssertFalse(expected.isEmpty, file.path)
                for (index, patch) in expected.enumerated() {
                    XCTAssertEqual(doc.changeText(index, request: request), patch, "\(file.path) change \(index)")
                }
            }
        }
        let u0 = ["-U0", "--diff-algorithm=patience", "-M"]
        try await check(.staged(base: "HEAD"), ["diff", "--cached"] + u0)
        try await check(.worktree(base: "HEAD"), ["diff", "HEAD"] + u0)
        try git("commit", "-qm", "changes")
        let hash = try git("rev-parse", "HEAD").trimmingCharacters(in: .whitespacesAndNewlines)
        let parent = try git("rev-parse", "HEAD~1").trimmingCharacters(in: .whitespacesAndNewlines)
        try await check(.commit(hash: hash, parent: parent), ["diff", parent, hash] + u0)
    }
}
