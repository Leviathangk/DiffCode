import XCTest
@testable import DifKit

/// A diff compares the text of the lines, not how they end: with CRLF in the working tree and LF in git, one changed line
/// showed as all of them when the rule to turn one into the other was the repository's own. The same cases as in
/// `text_codec.rs`, `diff.rs`, `commit.rs` and `line_endings.rs`.
final class LineEndingTests: XCTestCase {
    private func data(_ text: String) -> Data { Data(text.utf8) }
    private func text(_ data: Data?) -> String? { data.map { String(decoding: $0, as: UTF8.self) } }
    private let second = [Hunk(leftStart: 1, leftCount: 1, rightStart: 1, rightCount: 1)]

    func testLineBreaksAreReadAndCarriedOver() {
        let samples: [(String, String, LineBreak?)] = [
            ("", "", nil),
            ("one", "one", nil),
            ("one\r", "one", nil),
            ("one\ntwo\n", "one\ntwo\n", .lf),
            ("one\r\ntwo\r\n", "one\ntwo\n", .crlf),
            ("one\r\ntwo", "one\ntwo", .crlf),
            ("one\r\ntwo\n", "one\ntwo\n", .mixed),
            ("o\rne\ntwo\n", "o\rne\ntwo\n", .lf),
            ("one\r\r\n\r\n", "one\r\n\n", .crlf),
        ]
        for (sample, plain, kind) in samples {
            XCTAssertEqual(LineEndings.plain(data(sample)), data(plain), sample.debugDescription)
            XCTAssertEqual(LineBreak(data(sample)), kind, sample.debugDescription)
            XCTAssertEqual(TextCodec.splitLines(plain).count, TextCodec.splitLines(sample).count, sample.debugDescription)
        }
        // A part of a larger file, whose places do not begin at 0.
        XCTAssertEqual(LineEndings.plain(data("zero\r\none\r\ntwo").dropFirst(6)), data("one\ntwo"))
        func matching(_ old: String, _ new: String) -> String? { text(LineEndings.matching(data(old), to: data(new))) }
        XCTAssertEqual(matching("one\ntwo", "1\r\n"), "one\r\ntwo")
        XCTAssertEqual(matching("one\r\ntwo\r\n", "1\n2"), "one\ntwo\n")
        // Lines that end both ways, or alike already, or no line break to go by: as they are.
        for new in ["1\r\n2\n", "1\n", "1"] { XCTAssertEqual(matching("one\ntwo\n", new), "one\ntwo\n") }
        XCTAssertEqual(matching("one\r\ntwo\n", "1\r\n"), "one\r\ntwo\n")
    }

    /// Whatever git is set to on this computer.
    func testHowLinesEndIsNoChangeOfThem() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("dif-endings-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let wide = Data([0xFF, 0xFE]) + "one\r\nTWO\r\nthree\r\n".data(using: .utf16LittleEndian)!
        let cases: [(Data, Data, [Hunk])] = [
            (data("one\ntwo\nthree\n"), data("one\r\nTWO\r\nthree\r\n"), second),
            (data("one\r\ntwo\r\nthree\r\n"), data("one\nTWO\nthree\n"), second),
            (data("one\ntwo\nthree\n"), wide, second),
            (data("one\ntwo\nthree\n"), data("one\r\nTWO\nthree\n"), second),
            (data("one\ntwo\n"), data("one\r\ntwo\r\n"), []),
            (data("one\ntwo"), data("one\r\ntwo"), []),
            // A last line that got its line break is a change, and so is a return within a line.
            (data("one\ntwo"), data("one\r\ntwo\r\n"), second),
            (data("one\ntwo\n"), data("one\r\nt\rwo\r\n"), second),
        ]
        for setting in ["false", "true", "input"] {
            let config = dir.appendingPathComponent(setting)
            try data("[core]\n\tautocrlf = \(setting)\n").write(to: config)
            for (old, new, expected) in cases {
                let found = await DiffLoader.computeHunks(old: old, new: new, ignoreWhitespace: false,
                                                          environment: ["GIT_CONFIG_GLOBAL": config.path, "GIT_CONFIG_NOSYSTEM": "1"])
                XCTAssertEqual(found, expected, "autocrlf=\(setting) \(text(old)!.debugDescription) \(text(new)!.debugDescription)")
            }
        }
    }

    /// Where the endings are a change of their own, the titles name them.
    func testTitlesNameLineEndingsThatChanged() async {
        func titles(_ old: String, _ new: String, worktree: Bool, counted: (Int, Int)?) async -> [String] {
            func side(_ text: String) -> TextBuffer { TextBuffer(lines: TextCodec.splitLines(text)) }
            let hunks = await DiffLoader.computeHunks(old: data(old), new: data(new), ignoreWhitespace: false)
            let doc = DiffDocument(left: side(old), right: side(new), hunks: hunks ?? [], language: .plain)
            (doc.leftTitle, doc.rightTitle) = ("HEAD", "now")
            (doc.leftFile, doc.rightFile) = (SideFile(data(old)), SideFile(data(new)))
            doc.editing = worktree ? EditInfo() : nil
            let titles = doc.titles { counted }
            return [titles.left, titles.right]
        }
        let lf = "one\ntwo\nthree\n", crlf = "one\r\nTWO\r\nthree\r\n"
        let lfOpen = "one\ntwo\nthree", crlfOpen = "one\r\nTWO\r\nthree", mixed = "one\r\ntwo\nthree\n"
        let cases: [(old: String, new: String, worktree: Bool, counted: (Int, Int)?, named: Bool)] = [
            // Two versions git keeps: they differ as they are.
            (lf, crlf, false, nil, true),
            (lf, "one\nTWO\nthree\n", false, nil, false),
            // The working tree: git counts one line when it turns CRLF into LF itself, and all of them when it does not.
            (lf, crlf, true, (1, 1), false),
            (lf, crlf, true, nil, false),
            (lf, crlf, true, (3, 3), true),
            // More than differ here, but not all: a count from before the last change was taken back.
            (lf, crlf, true, (2, 2), false),
            // Written anew: only its blank line is the same, and CRLF is git's doing.
            ("one\n\ntwo\nthree\n", "1\r\n\r\n2\r\n3\r\n", true, (4, 4), false),
            // A line typed since git counted.
            (lf, "one\r\nTWO\r\nthree\r\nfour\r\n", true, (3, 3), true),
            // A last line without a line break is the same to git.
            (lfOpen, crlfOpen, true, (2, 2), true),
            (lfOpen, crlfOpen, true, (1, 1), false),
            // Only some lines end otherwise.
            (lf, mixed, true, (1, 1), true),
            (lf, mixed, true, (0, 0), false),
        ]
        for one in cases {
            let found = await titles(one.old, one.new, worktree: one.worktree, counted: one.counted)
            let ending = one.new == mixed ? LineBreak.mixed : .crlf
            XCTAssertEqual(found, one.named ? ["HEAD · LF", "now · \(ending.name)"] : ["HEAD", "now"], "\(one)")
        }
    }

    /// Lines left out of a commit, or put back in the working tree, end like the rest of the file.
    func testLinesOfTheOldVersionEndLikeTheOthers() {
        let hunks = second + [Hunk(leftStart: 3, leftCount: 0, rightStart: 3, rightCount: 1)]
        func partial(_ old: String, _ new: String) -> String? {
            text(WorkingTree.partialContent(old: data(old), new: data(new), hunks: hunks,
                                            excluded: [ChangeLine(removed: true, line: 1, text: "b"), ChangeLine(removed: false, line: 1, text: "B")]))
        }
        XCTAssertEqual(partial("a\nb\nc\n", "a\r\nB\r\nc\r\nd\r\n"), "a\r\nb\r\nc\r\nd\r\n")
        XCTAssertEqual(partial("a\r\nb\r\nc\r\n", "a\nB\nc\nd\n"), "a\nb\nc\nd\n")
        // Both ways in one of them already: as they are.
        XCTAssertEqual(partial("a\nb\nc\n", "a\r\nB\nc\r\nd\r\n"), "a\r\nb\nc\r\nd\r\n")
        XCTAssertEqual(text(HunkPatch.revert(second[0], old: data("a\nb\nc\n"), new: data("a\r\nB\r\nc\r\nd"))), "a\r\nb\r\nc\r\nd")
    }

    // MARK: In a repository

    private var root: URL!

    private func git(_ arguments: String...) async throws -> String {
        let identity = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"]
        return try await Git.runString(identity + arguments, in: root)
    }

    private func write(_ text: String, to names: String...) throws {
        for name in names { try data(text).write(to: root.appendingPathComponent(name)) }
    }

    /// A repository with a file whose CRLF git turns into LF, by a rule of its own, and others whose line endings it leaves.
    private func makeRepository() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-endings-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let made = root!
        addTeardownBlock { try? FileManager.default.removeItem(at: made) }
        _ = try await git("init", "-q", "-b", "main")
        _ = try await git("config", "core.autocrlf", "false")
        _ = try await git("config", "user.name", "Test Author")
        _ = try await git("config", "user.email", "test@example.com")
        _ = try await git("config", "commit.gpgsign", "false")
        try write("converted.txt text eol=crlf\n", to: ".gitattributes")
        try write("one\ntwo\nthree\n", to: "converted.txt", "rewritten.txt", "mixed.txt")
        try write("one\ntwo\nthree", to: "open.txt")
        _ = try await git("add", "-A")
        _ = try await git("commit", "-q", "-m", "Start")
        try write("one\r\nTWO\r\nthree\r\nfour\r\n", to: "converted.txt", "rewritten.txt")
        try write("one\r\nTWO\r\nthree", to: "open.txt")
        try write("one\r\ntwo\nthree\n", to: "mixed.txt")
    }

    /// Only the change that was ticked is in the commit.
    func testAPartialCommitWhereTheRepositoryConvertsLineEndings() async throws {
        try await makeRepository()
        let change = try await Git.status(in: root).changes.first { $0.path == "converted.txt" }!
        let sides = try await WorkingTree.partialSides(of: change, in: root)
        XCTAssertEqual(sides.hunks, second + [Hunk(leftStart: 3, leftCount: 0, rightStart: 3, rightCount: 1)])
        let excluded: Set<ChangeLine> = [ChangeLine(removed: true, line: 1, text: "two"), ChangeLine(removed: false, line: 1, text: "TWO")]
        _ = try await WorkingTree.commit(message: "Part", whole: [], partial: [.init(change: change, excluded: excluded)], in: root)
        let (committed, left) = (try await git("show", "HEAD:converted.txt"), try await git("diff", "--numstat", "--", "converted.txt"))
        XCTAssertEqual(committed, "one\ntwo\nthree\nfour\n")
        XCTAssertEqual(left, "1\t1\tconverted.txt\n")
        XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent("converted.txt")), data("one\r\nTWO\r\nthree\r\nfour\r\n"))
    }

    /// CRLF in the working tree is git's doing in one file and a tool's in the other: the same lines differ in both.
    @MainActor func testLineEndingsShowInTheTitlesWhenTheyChanged() async throws {
        try await makeRepository()
        let first = try await git("rev-parse", "HEAD").trimmingCharacters(in: .whitespacesAndNewlines)
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.viewer.attach(CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 900, height: 400)))
        store.addInstalled(project)
        store.select(project)
        addTeardownBlock { @MainActor in project.stopWatching(); store.closeDown() }
        func settle(_ done: () -> Bool) async throws {
            for _ in 0..<500 where !done() { try await Task.sleep(nanoseconds: 10_000_000) }
            XCTAssertTrue(done(), "timed out")
        }
        func shown(_ path: String, commit: String? = nil, ignoreWhitespace: Bool = false) async throws -> String {
            let change = project.changes.first { $0.path == path }
            let request = commit.map { DiffRequest(root: project.url, path: path, oldPath: nil, kind: .modified, source: .commit(hash: $0, parent: first)) }
                ?? project.request(for: change!, ignoreWhitespace: ignoreWhitespace)
            store.viewer.open(request)
            try await settle { store.viewer.request == request && !store.viewer.isLoading && store.viewer.document != nil }
            let doc = store.viewer.document!, titles = doc.titles { store.countedOnScreen }
            return "+\(doc.additions) -\(doc.deletions) " + [titles.left, titles.right].map { title in
                title.components(separatedBy: " · ").dropFirst().first ?? "-"
            }.joined(separator: " ")
        }
        try await settle { project.hasLoaded && !project.isRefreshing && project.changes.count == 4 }
        let worktree = [try await shown("converted.txt"), try await shown("rewritten.txt"),
                        try await shown("rewritten.txt", ignoreWhitespace: true)]
        XCTAssertEqual(worktree, ["+2 -1 - -", "+2 -1 LF CRLF", "+2 -1 - -"])
        let others = [try await shown("open.txt"), try await shown("mixed.txt")]
        XCTAssertEqual(others, ["+1 -1 LF CRLF", "+0 -0 LF \(LineBreak.mixed.name)"])

        _ = try await git("commit", "-q", "-a", "-m", "Rewrite")
        let second = try await git("rev-parse", "HEAD").trimmingCharacters(in: .whitespacesAndNewlines)
        let committed = [try await shown("converted.txt", commit: second), try await shown("rewritten.txt", commit: second)]
        XCTAssertEqual(committed, ["+2 -1 - -", "+2 -1 LF CRLF"])
    }
}
