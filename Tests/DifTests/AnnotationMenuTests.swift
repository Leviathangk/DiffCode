import XCTest
@testable import DifKit

/// The Annotate column's menu (#119): what the blame says of each line's commit (its line there, the commit before it),
/// how a line of a commit is found again in the commit before, and the file at a commit shown on its own.
final class AnnotationMenuTests: XCTestCase {
    private let a = String(repeating: "a", count: 40)
    private let b = String(repeating: "b", count: 40)
    private var root: URL!
    private let fm = FileManager.default

    // MARK: Parsing

    func testBlameKeepsEachLinesPlaceInItsCommitAndTheCommitBefore() {
        let porcelain = """
        \(a) 1 1 2
        author Ana Lima
        author-mail <ana@example.com>
        author-time 1767290400
        author-tz -0800
        summary first
        boundary
        filename old/Cart.kt
        \tone
        \(a) 2 2
        \ttwo
        \(b) 2 3 1
        author Bo Chen
        author-mail <bo@example.com>
        author-time 1772388000
        author-tz -0800
        summary second
        previous \(a) "old/Q\\"uote\\tTab.kt"
        filename src/Cart.kt
        \tTHREE
        \(Git.uncommittedHash) 4 4 1
        author Not Committed Yet
        author-mail <not.committed.yet>
        author-time 1773000000
        author-tz -0800
        summary Version of src/Cart.kt from src/Cart.kt
        filename src/Cart.kt
        \tfour
        \(a) 7 5 1
        previous \(b) elsewhere.kt
        filename elsewhere.kt
        \tfive

        """
        let blame = Git.parseBlame(Data(porcelain.utf8))
        XCTAssertEqual(blame.lines, [0, 0, 1, -1, 0])
        XCTAssertEqual(blame.origins, [0, 1, 1, -1, 6], "the line in its commit, 0-based; none when not committed")
        XCTAssertEqual(blame.entries[0].path, "old/Cart.kt")
        XCTAssertNil(blame.entries[0].previousHash, "the commit that added the file has nothing before it")
        XCTAssertEqual(blame.entries[1].path, "src/Cart.kt")
        XCTAssertEqual(blame.entries[1].previousHash, a)
        XCTAssertEqual(blame.entries[1].previousPath, "old/Q\"uote\tTab.kt", "quoted paths are read back")
        XCTAssertEqual(blame.entries[0].path, "old/Cart.kt", "a commit's file named again later keeps its first name")
        XCTAssertNil(blame.entries[0].previousHash)

        let annotations = LineAnnotations(blame: blame, lineCount: 6)
        XCTAssertEqual(annotations.origin(atLine: 2), 1)
        XCTAssertEqual(annotations.entries[1].previousPath, "old/Q\"uote\tTab.kt")
        XCTAssertEqual(annotations.entries[1].path, "src/Cart.kt")
        XCTAssertNil(annotations.origin(atLine: 3), "not committed")
        XCTAssertNil(annotations.origin(atLine: 5), "past the blame")
    }

    func testEditsLeaveTheOriginsInStepWithTheLines() {
        var annotations = LineAnnotations(entries: [], lines: [0, 0, 1, 1], origins: [0, 1, 5, 6], columns: 16)
        annotations.apply(LineEdit(start: 1, removed: 1, inserted: 2))
        XCTAssertEqual(annotations.lines, [0, -1, -1, 1, 1])
        XCTAssertEqual(annotations.origins, [0, -1, -1, 5, 6])
    }

    func testQuotedPathsAreUnquoted() {
        XCTAssertEqual(Git.unquotePath("src/Cart.kt"), "src/Cart.kt")
        XCTAssertEqual(Git.unquotePath("\"a\\\\b\\\"c\""), "a\\b\"c")
        XCTAssertEqual(Git.unquotePath("\"tab\\there\\nnew\""), "tab\there\nnew")
        XCTAssertEqual(Git.unquotePath("\"\\344\\275\\240.kt\""), "你.kt", "octal bytes, as git writes them with quotePath on")
        XCTAssertEqual(Git.unquotePath("\"购物车.kt\""), "购物车.kt")
        XCTAssertEqual(Git.unquotePath("\""), "\"")
    }

    // MARK: Finding a line in the commit before

    func testUnchangedLinesKeepTheirPlace() {
        XCTAssertEqual(Hunk.oldLine(forNew: 3, in: [], oldCount: 10), 3)
        let inserted = [Hunk(leftStart: 2, leftCount: 0, rightStart: 2, rightCount: 3)]
        XCTAssertEqual(Hunk.oldLine(forNew: 1, in: inserted, oldCount: 10), 1)
        XCTAssertEqual(Hunk.oldLine(forNew: 6, in: inserted, oldCount: 10), 3, "below the lines put in")
    }

    func testAChangedLineGoesToWhereItsChangeStarts() {
        let modified = [Hunk(leftStart: 3, leftCount: 2, rightStart: 3, rightCount: 4)]
        XCTAssertEqual(Hunk.oldLine(forNew: 3, in: modified, oldCount: 10), 3)
        XCTAssertEqual(Hunk.oldLine(forNew: 6, in: modified, oldCount: 10), 3)
        XCTAssertEqual(Hunk.oldLine(forNew: 7, in: modified, oldCount: 10), 5)
        // Only added: where they went in.
        let inserted = [Hunk(leftStart: 2, leftCount: 0, rightStart: 2, rightCount: 3)]
        XCTAssertEqual(Hunk.oldLine(forNew: 3, in: inserted, oldCount: 10), 2)
        // Below lines taken out.
        let deleted = [Hunk(leftStart: 1, leftCount: 3, rightStart: 1, rightCount: 0)]
        XCTAssertEqual(Hunk.oldLine(forNew: 1, in: deleted, oldCount: 10), 4)
    }

    func testLinesStayInsideTheOldText() {
        let appended = [Hunk(leftStart: 4, leftCount: 0, rightStart: 4, rightCount: 2)]
        XCTAssertEqual(Hunk.oldLine(forNew: 5, in: appended, oldCount: 4), 3)
        XCTAssertEqual(Hunk.oldLine(forNew: 9, in: [], oldCount: 4), 3)
        XCTAssertEqual(Hunk.oldLine(forNew: 0, in: [], oldCount: 0), 0)
    }

    // MARK: Against a real repository

    private func makeRepository() throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-annotation-menu-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        for args in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                     ["config", "commit.gpgsign", "false"]] { try git(args) }
        try fm.createDirectory(at: root.appendingPathComponent("old"), withIntermediateDirectories: true)
        try write("old/Cart.kt", "one\ntwo\nthree\nfour\n")
        try git(["add", "-A"])
        try git(["commit", "-q", "-m", "Add the cart"])
        try write("old/Cart.kt", "one\nnew\ntwo\nTHREE\nfour\n")
        try git(["commit", "-q", "-am", "Change the cart"])
        try fm.createDirectory(at: root.appendingPathComponent("src"), withIntermediateDirectories: true)
        try git(["mv", "old/Cart.kt", "src/Cart.kt"])
        try git(["commit", "-q", "-m", "Move the cart"])
        try write("src/Cart.kt", "one\nnew\ntwo\nTHREE\nFOUR\n")
        try git(["commit", "-q", "-am", "Shout four"])
        try write("notes.txt", "x\n")
        try git(["add", "-A"])
        try git(["commit", "-q", "-m", "Notes"])
        try write("notes.txt", "changed\n")
    }

    override func tearDownWithError() throws {
        if let root { try? fm.removeItem(at: root) }
    }

    private func write(_ path: String, _ text: String) throws {
        try Data(text.utf8).write(to: root.appendingPathComponent(path))
    }

    private func git(_ arguments: [String]) throws {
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

    private func hash(_ rev: String) async throws -> String {
        try await Git.runString(["rev-parse", rev], in: root).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    @MainActor private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<250 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTFail("timed out", file: file, line: line)
    }

    func testBlameFollowsTheFileBackThroughItsRename() async throws {
        try makeRepository()
        let blame = try await Git.blame("src/Cart.kt", rev: nil, in: root)
        let add = try await hash("HEAD~4"), change = try await hash("HEAD~3"), move = try await hash("HEAD~2"),
            four = try await hash("HEAD~1")
        let hashes = blame.lines.map { blame.entries[Int($0)].hash }
        XCTAssertEqual(hashes, [add, change, add, change, four])
        XCTAssertEqual(blame.origins, [0, 1, 1, 3, 4])
        let changed = blame.entries[Int(blame.lines[3])]
        XCTAssertEqual(changed.path, "old/Cart.kt", "named as that commit had it")
        XCTAssertEqual(changed.previousHash, add)
        XCTAssertEqual(changed.previousPath, "old/Cart.kt")
        let shouted = blame.entries[Int(blame.lines[4])]
        XCTAssertEqual(shouted.path, "src/Cart.kt")
        XCTAssertEqual(shouted.previousHash, move)
        XCTAssertEqual(shouted.previousPath, "src/Cart.kt")
        XCTAssertNil(blame.entries[Int(blame.lines[0])].previousHash, "the commit that added the file")

        // The line "THREE" of the change, found again in the commit before: where "three" was.
        let new = try await Git.run(["show", "\(change):old/Cart.kt"], in: root)
        let old = try await Git.run(["show", "\(add):old/Cart.kt"], in: root)
        let three = await AppStore.previousLine(3, new: new, old: old)
        XCTAssertEqual(three, 2)
        let inserted = await AppStore.previousLine(1, new: new, old: old)
        XCTAssertEqual(inserted, 1, "a line only added goes where it went in")
        let unchanged = await AppStore.previousLine(4, new: new, old: old)
        XCTAssertEqual(unchanged, 3)
    }

    @MainActor func testTheMenuOffersOnlyClosingOnALineNotCommitted() throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-annotation-menu-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false))
        func states(_ menu: NSMenu) -> [String] {
            menu.items.map { item in
                if item.isSeparatorItem { return "—" }
                return (item as? ClosureMenuItem)?.validateMenuItem(item) == false ? item.title + " (off)" : item.title
            }
        }
        let first = LineAnnotations.Entry(hash: a, author: "Ana Lima", email: "ana@example.com", date: .distantPast, summary: "first",
                                          label: "", recency: 0, path: "src/Cart.kt")
        var second = first
        second.hash = b
        second.previousHash = a
        second.previousPath = "src/Cart.kt"
        let annotations = LineAnnotations(entries: [first, second], lines: [0, 1, -1], origins: [0, 3, -1], columns: 16)
        let off = states(store.annotationMenu(line: 2, in: annotations))
        XCTAssertEqual(off.filter { !$0.hasSuffix("(off)") && $0 != "—" }.count, 1, "only closing: \(off)")
        let added = states(store.annotationMenu(line: 0, in: annotations))
        XCTAssertEqual(added.filter { $0.hasSuffix("(off)") }.count, 1, "only the previous revision is off: \(added)")
        let changed = states(store.annotationMenu(line: 1, in: annotations))
        XCTAssertEqual(changed.filter { $0.hasSuffix("(off)") }, [])
        XCTAssertEqual(changed.filter { $0 != "—" }.count, 6)
        XCTAssertEqual(states(store.annotationMenu(line: nil, in: annotations)), off, "below the last line")
    }

    @MainActor func testTheFileAtACommitStaysOnScreenUntilSomethingElseIsPicked() async throws {
        try makeRepository()
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.addInstalled(project)
        defer { project.stopWatching() }
        store.select(project)
        try await waitUntil { project.hasLoaded && !project.isRefreshing }
        store.syncViewer()
        XCTAssertEqual(store.viewer.request?.path, "notes.txt")

        let change = try await hash("HEAD~3")
        store.openRevision(change, path: "old/Cart.kt", line: 3)
        let request = DiffRequest(root: project.url, path: "old/Cart.kt", oldPath: nil, kind: nil, source: .revision(hash: change))
        XCTAssertEqual(store.viewer.request, request)
        XCTAssertEqual(project.revisionView, request)
        try await waitUntil { store.viewer.document != nil && !store.viewer.isLoading }
        let doc = try XCTUnwrap(store.viewer.document)
        XCTAssertTrue(doc.isPlainFile, "on its own, no diff")
        XCTAssertEqual(doc.right.lines, ["one", "new", "two", "THREE", "four"], "as that commit has it")
        XCTAssertEqual(doc.rightTitle, String(change.prefix(7)))
        XCTAssertNil(store.viewer.editor, "never edited")
        XCTAssertTrue(store.viewer.canAnnotate)

        // Refreshes and the file's own events leave it on screen.
        store.syncViewer()
        project.refresh()
        try await waitUntil { !project.isRefreshing }
        store.syncViewer()
        XCTAssertEqual(store.viewer.request, request)

        // Clicking the row already selected brings its diff back.
        project.selectedChangeID = ChangeRow.fileID("notes.txt")
        store.pickedInChanges(project)
        XCTAssertNil(project.revisionView)
        XCTAssertEqual(store.viewer.request?.path, "notes.txt")
        if case .worktree = store.viewer.request?.source {} else { XCTFail("the change's diff again") }

        // Another tab lets go of it too.
        store.openRevision(change, path: "old/Cart.kt", line: nil)
        XCTAssertNotNil(project.revisionView)
        store.setTab(.log)
        XCTAssertNil(project.revisionView)
    }

    @MainActor func testShowDiffOpensTheCommitInTheLogWithTheFilePicked() async throws {
        try makeRepository()
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.addInstalled(project)
        defer { project.stopWatching() }
        store.select(project)
        try await waitUntil { project.hasLoaded && !project.isRefreshing }
        store.syncViewer()
        // From a file's history, which the Log leaves for the branch.
        project.history = HistoryFilter(path: "src/Cart.kt")

        let change = try await hash("HEAD~3"), add = try await hash("HEAD~4")
        let entry = LineAnnotations.Entry(hash: change, author: "Test Author", email: "test@example.com", date: .distantPast,
                                          summary: "Change the cart", label: "", recency: 1, path: "old/Cart.kt",
                                          previousHash: add, previousPath: "old/Cart.kt")
        store.showAnnotationDiff(entry)
        XCTAssertEqual(project.tab, .log)
        XCTAssertNil(project.history, "the branch's history, not the file's")
        try await waitUntil { if case .commit(change, _) = store.viewer.request?.source { return true } else { return false } }
        XCTAssertEqual(project.selectedCommitID, change)
        XCTAssertEqual(project.selectedCommitFileID, ChangeRow.fileID("old/Cart.kt"))
        XCTAssertEqual(store.viewer.request?.path, "old/Cart.kt")
        XCTAssertGreaterThan(project.commits.count, 1, "the commit among the branch's others")

        // Annotate Previous Revision from there: the file as the commit before had it.
        store.annotatePreviousRevision(entry, line: 3)
        try await waitUntil { store.viewer.request?.source == .revision(hash: add) }
        XCTAssertEqual(store.viewer.request?.path, "old/Cart.kt")
        XCTAssertNotNil(project.revisionView)
        try await waitUntil { store.viewer.document != nil && !store.viewer.isLoading }
        XCTAssertEqual(store.viewer.document?.right.lines, ["one", "two", "three", "four"])
    }
}
