import XCTest
@testable import DifKit

/// Show Ignored Files (#24, #34): what git leaves out, how the tree shows it, and ignored folders read when opened.
final class IgnoredFilesTests: XCTestCase {
    private var repo: URL!

    override func setUp() async throws {
        repo = FileManager.default.temporaryDirectory.appendingPathComponent("ignored-\(UUID().uuidString)")
        try git("init", "-q", "-b", "main")
        try write(".gitignore", ".env\nnode_modules/\n*.log\nbuild/\n")
        try write("a.txt", "a\n")
        try write("src/main.kt", "fun main() {}\n")
        try git("add", "-A")
        try git("commit", "-q", "-m", "Start")
        try write("new.txt", "untracked\n")
        try write(".env", "SECRET=1\n")
        try write("node_modules/pkg/index.js", "module.exports = 1\n")
        try write("node_modules/pkg/lib/util.js", "\n")
        try write("logs/app.log", "log\n")
        try write("src/debug.log", "log\n")
        try write("build/out/Main.class", "\n")
        try write("mixed/a.log", "log\n")
        try write("mixed/b.txt", "untracked\n")
        try FileManager.default.createDirectory(at: repo.appendingPathComponent("empty-build/build"), withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: repo)
    }

    private func write(_ path: String, _ text: String) throws {
        let url = repo.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func git(_ arguments: String...) throws {
        try FileManager.default.createDirectory(at: repo, withIntermediateDirectories: true)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = repo
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    func testIgnoredFoldersAreListedOnceAndFilesOneByOne() async {
        let ignored = await Git.listIgnored(in: repo)
        // A folder an ignore pattern matches is one entry however much it holds, an empty one too. A folder that only
        // holds ignored files (logs) is not ignored itself: its files are listed, as is one in an untracked folder.
        XCTAssertEqual(ignored.sorted(), [".env", "build/", "empty-build/build/", "logs/app.log", "mixed/a.log", "node_modules/", "src/debug.log"])
        let listed = await Git.listFiles(in: repo)
        XCTAssertEqual(listed.sorted(), [".gitignore", "a.txt", "mixed/b.txt", "new.txt", "src/main.kt"])
    }

    private func names(_ rows: [TreeRow]) -> [String] {
        rows.map { String(repeating: "  ", count: $0.depth) + ($0.isIgnored ? "~" : "") + $0.name }
    }

    func testTheTreeShowsIgnoredEntriesDimmedAndReadsIgnoredFoldersWhenOpened() async {
        let listed = await Git.listFiles(in: repo)
        let ignored = await Git.listIgnored(in: repo)
        let index = FileTreeIndex(paths: listed, ignored: ignored, folder: repo)
        // "~" marks an ignored row.
        XCTAssertEqual(names(FileTree.rows(index: index, expanded: [], changes: [])),
                       ["~build", "~empty-build/build", "logs", "mixed", "~node_modules", "src", "~.env", ".gitignore", "a.txt", "new.txt"])
        XCTAssertTrue(index.isBuilt(from: listed, ignored: ignored))
        XCTAssertFalse(index.isBuilt(from: listed, ignored: ignored + ["other.log"]))
        XCTAssertEqual(Array(index.listedPaths), listed)

        // Opened, an ignored folder is read from disk; it keeps its own row (no "node_modules/pkg" chain), and what it
        // holds is ignored too. Files ignored next to others are in folders that are not.
        let open = FileTree.rows(index: index, expanded: ["node_modules", "node_modules/pkg", "src", "mixed", "logs"], changes: [])
        XCTAssertEqual(names(open), ["~build", "~empty-build/build", "logs", "  ~app.log", "mixed", "  ~a.log", "  b.txt",
                                     "~node_modules", "  ~pkg", "    ~lib", "    ~index.js", "src", "  ~debug.log", "  main.kt",
                                     "~.env", ".gitignore", "a.txt", "new.txt"])
        XCTAssertEqual(open[10].path, "node_modules/pkg/index.js")
        XCTAssertTrue(index.paths.contains("node_modules/pkg/index.js"))
        XCTAssertTrue(index.ignoredFiles.contains("node_modules/pkg/index.js"))

        // A file made in an opened ignored folder changes nothing git lists; the folder is read again to notice.
        XCTAssertFalse(index.listedFoldersChanged())
        try? write("node_modules/pkg/added.js", "\n")
        XCTAssertTrue(index.listedFoldersChanged())

        let matches = FileTree.rows(matches: [Fuzzy.Ranked(path: ".env", score: 1, positions: [])], changes: [],
                                    ignored: index.ignoredFiles)
        XCTAssertTrue(matches[0].isIgnored)
    }

    func testWithoutIgnoredFilesTheTreeIsAsBefore() async {
        let listed = await Git.listFiles(in: repo)
        let index = FileTreeIndex(paths: listed)
        XCTAssertEqual(names(FileTree.rows(index: index, expanded: [], changes: [])), ["mixed", "src", ".gitignore", "a.txt", "new.txt"])
    }
}
