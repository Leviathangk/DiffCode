import AppKit
import XCTest
@testable import DifKit

/// What a turn of Codex's changed as the viewer shows it, and the window that lists the turns (#206).
@MainActor
final class CodexTurnsTests: XCTestCase {
    private var dir: URL!
    private var shop: URL { dir.appendingPathComponent("shop") }

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent("turns-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: shop, withIntermediateDirectories: true)
        setenv("CODEX_HOME", dir.appendingPathComponent("codex").path, 1)
    }

    override func tearDown() async throws {
        unsetenv("CODEX_HOME")
        try? FileManager.default.removeItem(at: dir)
    }

    private func waitFor(_ what: String, line: UInt = #line, _ condition: () -> Bool) async throws {
        for _ in 0..<3000 where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition(), "timed out: " + what, line: line)
    }

    /// Writes a session with a turn for each prompt, each changing line 5 of the file.
    private func session(_ id: String, _ prompts: [String], file: String = "src/a.kt", day: Int = 1) throws {
        func json(_ value: Any) -> String { String(decoding: try! JSONSerialization.data(withJSONObject: value, options: [.withoutEscapingSlashes, .sortedKeys, .fragmentsAllowed]), as: UTF8.self) }
        var lines = ["{\"type\":\"session_meta\",\"payload\":{\"session_id\":\"\(id)\",\"cwd\":\(json(shop.path))}}"]
        for (index, prompt) in prompts.enumerated() {
            let turn = "\(id)-\(index)", stamp = "2027-01-0\(day)T10:00:0\(index).000Z"
            let change = ["type": "update", "unified_diff": "@@ -4,3 +4,3 @@\n fun a() {\n-    \(index)\n+    \(index + 1)\n }\n"]
            for item in [["type": "UserMessage", "id": "m", "content": [["type": "text", "text": prompt]]] as [String: Any],
                         ["type": "FileChange", "id": "c", "status": "completed", "changes": [shop.path + "/" + file: change]]] {
                var item = item
                let type = json(item.removeValue(forKey: "type")!)
                lines.append("{\"timestamp\":\"\(stamp)\",\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"turn_id\":\"\(turn)\",\"item\":{\"type\":\(type)," + json(item).dropFirst() + "}}")
            }
        }
        // Sessions are known by their files' names, which are never the same twice.
        let file = dir.appendingPathComponent("codex/sessions/2027/01/0\(day)/rollout-2027-01-0\(day)T10-00-00-\(dir.lastPathComponent)-\(id).jsonl")
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(lines.joined(separator: "\n").utf8).write(to: file)
    }

    private func turn(_ patches: String...) -> CodexRecords.Turn {
        var file = PatchedFile()
        for patch in patches { XCTAssertTrue(file.apply(patch)) }
        return CodexRecords.Turn(id: "t", prompt: "Do it", date: .now, comparison: file.comparison)
    }

    private func load(_ turn: CodexRecords.Turn, _ path: String = "src/a.kt", ignoreWhitespace: Bool = false) async -> (DiffDocument, DiffRequest) {
        let request = DiffRequest(root: shop, path: path, kind: .modified, source: .turn(turn), ignoreWhitespace: ignoreWhitespace)
        return (await DiffLoader.load(request), request)
    }

    // MARK: The viewer

    func testATurnShowsTheLinesItNamesWithTheirNumbers() async throws {
        let turn = turn("@@ -10,2 +10,3 @@\n fun a() {\n-    old(1)\n+    old(2)\n+    newer()\n@@ -120,1 +121,2 @@\n }\n+/* open\n")
        let (doc, request) = await load(turn)
        XCTAssertEqual(doc.left.lines, ["fun a() {", "    old(1)", "⋯", "}"])
        XCTAssertEqual((0..<4).map(doc.left.number), [10, 11, nil, 120])
        XCTAssertEqual((0..<6).map(doc.right.number), [10, 11, 12, nil, 121, 122])
        XCTAssertEqual(doc.right.lastNumber, 122, "the gutter has room for it")
        XCTAssertEqual([1, 11, 60, 122, 999].map(doc.right.line(numbered:)), [0, 1, 2, 5, 5], "the one asked for, or the last before it")
        XCTAssertEqual(doc.right.spans.count, doc.right.lines.count, "a colour for each line, the ones that stand for others too")
        XCTAssertEqual(doc.right.spans[3], [SyntaxSpan(start: 0, length: 1, kind: .comment)])
        XCTAssertEqual(doc.right.spans[0].first?.kind, .keyword)
        XCTAssertNil(doc.editing)
        XCTAssertEqual(doc.hunks.first?.rightInline.count, 2, "words that changed are marked")
        XCTAssertTrue(Fold.folds(doc, mode: .sideBySide, context: 0, expanded: []).isEmpty)

        // Copied as git would write it, by the numbers of the file.
        XCTAssertEqual(doc.changeText(0, request: request), "--- a/src/a.kt\n+++ b/src/a.kt\n@@ -11 +11,2 @@\n-    old(1)\n+    old(2)\n+    newer()\n")
        XCTAssertEqual(doc.changeText(1, request: request), "--- a/src/a.kt\n+++ b/src/a.kt\n@@ -120,0 +122 @@\n+/* open\n")
    }

    /// A comment that begins in one part says nothing of the next, between which there are lines nobody knows.
    func testEachPartIsColouredByItself() async throws {
        let (doc, _) = await load(turn("@@ -1,1 +1,2 @@\n+/* open\n a\n@@ -50,1 +51,1 @@\n-val b = 1\n+val b = 2\n"))
        XCTAssertEqual(doc.right.lines.last, "val b = 2")
        XCTAssertEqual(doc.right.spans.last?.first?.kind, .keyword)
        XCTAssertEqual(doc.right.spans[1].first?.kind, .comment)
    }

    func testWhatThereIsToSayOfNoChange() async throws {
        let back = turn("@@ -3 +3 @@\n-a\n+b\n", "@@ -3 +3 @@\n-b\n+a\n")
        let (same, _) = await load(back)
        XCTAssertEqual(same.note, L("Changed, and put back as it was", "改过，又改回了原样"))
        let (spaces, _) = await load(turn("@@ -3 +3 @@\n-a\n+ a\n"), ignoreWhitespace: true)
        XCTAssertEqual(spaces.note, L("Only whitespace differs", "仅空白字符不同"))
        let (shown, _) = await load(turn("@@ -3 +3 @@\n-a\n+ a\n"))
        XCTAssertNil(shown.note)
        XCTAssertEqual(shown.hunks.count, 1)
        var file = PatchedFile()
        XCTAssertTrue(file.write(""))
        let (empty, _) = await load(CodexRecords.Turn(id: "t", prompt: "", date: .now, comparison: file.comparison, isNew: true))
        guard case .message = empty.content else { return XCTFail("nothing to compare") }
    }

    func testNumbersOfAPlainFile() {
        let buffer = TextBuffer(lines: ["a", "b"])
        XCTAssertEqual((0..<2).map(buffer.number), [1, 2])
        XCTAssertEqual([1, 2].map(buffer.line(numbered:)), [0, 1])
        XCTAssertEqual(buffer.lastNumber, 2)
    }

    // MARK: The window

    func testTheWindowListsTheTurnsAndGoesThroughThem() async throws {
        try session("s1", ["Zero to one", "One to two", "Two to three"])
        let store = AppStore(codexTurns: CodexTurnsModel(root: shop, path: "src/a.kt"))
        defer { store.closeDown() }
        let model = try XCTUnwrap(store.codexTurns)
        XCTAssertTrue(store.hasNoProjects)
        XCTAssertFalse(store.isMainWindow || store.isComparisonWindow)
        XCTAssertTrue(store.offers("git.refresh") && store.offers("view.unified"))
        XCTAssertFalse(store.offers("git.push"))
        store.bootstrap()
        XCTAssertTrue(model.isLooking)
        try await waitFor("the turns") { !model.isLooking }
        XCTAssertNil(model.progress)
        XCTAssertEqual(model.turns.map(\.title), ["Two to three", "One to two", "Zero to one"])
        XCTAssertEqual(model.selected?.title, "Two to three", "the latest is on screen")
        guard case .turn(let shown) = store.viewer.request?.source else { return XCTFail("no turn on screen") }
        XCTAssertEqual(shown.id, "s1-2")
        XCTAssertNil(store.peekFile(-1))
        XCTAssertEqual(store.peekFile(1), "One to two")
        XCTAssertFalse(store.stepFile(-1))
        XCTAssertTrue(store.stepFile(1))
        XCTAssertEqual(model.selectedID, "s1-1")
        XCTAssertEqual(store.codexTurnMenu(try XCTUnwrap(model.selected))?.items.map(\.title), [L("Copy Prompt", "复制提问")])

        // Looked for again: there is a newer one, and the one being read stays.
        try session("s2", ["Three to four"], day: 2)
        store.refreshCurrent()
        XCTAssertEqual(model.turns.count, 3, "until all is known")
        try await waitFor("the new turn") { !model.isLooking }
        XCTAssertEqual(model.turns.map(\.title), ["Three to four", "Two to three", "One to two", "Zero to one"])
        XCTAssertEqual(model.selectedID, "s1-1")
        XCTAssertTrue(store.stepFile(1))
        XCTAssertFalse(store.stepFile(1), "the last")

        // Back in the window: it looks by itself, and says nothing of it.
        XCTAssertFalse(model.showsLook)
        store.lookAgainForCodexTurns()
        XCTAssertTrue(model.isLooking && !model.showsLook)
        store.lookForCodexTurns()
        XCTAssertTrue(model.showsLook, "asked for")
        store.lookAgainForCodexTurns()
        XCTAssertTrue(model.showsLook, "that one goes on")
        try await waitFor("the end of the look") { !model.isLooking }
        XCTAssertEqual(model.turns.count, 4)
    }

    func testGoToLineGoesByTheNumbersOnScreen() async throws {
        try session("s1", ["Do it"])
        let store = AppStore(codexTurns: CodexTurnsModel(root: shop, path: "src/a.kt")), container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 900, height: 400))
        defer { store.closeDown() }
        store.viewer.attach(container)
        store.bootstrap()
        try await waitFor("the turn on screen") { store.viewer.document?.hunks.count == 1 }
        // Lines 4 to 6 are there.
        for (asked, line) in [(5, 1), (6, 2), (2, 0), (99, 2)] {
            store.viewer.reveal(line: asked, asShown: true)
            XCTAssertEqual(container.canvas.focusLine?.line, line, "\(asked)")
        }
    }

    func testAMarkdownFileShowsAsText() async throws {
        try session("s1", ["Write it"], file: "README.md")
        let store = AppStore(codexTurns: CodexTurnsModel(root: shop, path: "README.md"))
        defer { store.closeDown() }
        store.bootstrap()
        try await waitFor("the turn on screen") { store.viewer.document?.hunks.count == 1 }
        XCTAssertNil(store.viewer.markdownMode, "a few of its lines are no page")
    }

    func testNothingFound() async throws {
        try session("s1", ["Elsewhere"], file: "src/b.kt")
        let store = AppStore(codexTurns: CodexTurnsModel(root: shop, path: "src/a.kt"))
        defer { store.closeDown() }
        store.bootstrap()
        try await waitFor("the end of the search") { store.codexTurns?.isLooking == false }
        XCTAssertEqual(store.codexTurns?.turns.count, 0)
        XCTAssertNil(store.viewer.request)
        XCTAssertFalse(store.stepFile(1))
    }

    // MARK: The menu item

    func testOnlyWhereCodexWasUsedDoMenusHaveIt() async throws {
        _ = try await Git.run(["init", "-q"], in: shop)
        let store = AppStore(), project = Project(url: shop)
        let title = L("Codex Edit History", "Codex 修改记录")
        func titles() -> [String] {
            let menu = NSMenu()
            store.addCodexItem(to: menu, path: "src/a.kt", in: project)
            return menu.items.map(\.title)
        }
        Project.checkForCodex([project])
        try await waitFor("the first look") { !project.isAskingForCodex }
        XCTAssertFalse(project.usesCodex)
        XCTAssertEqual(titles(), [])
        try await waitFor("the look the menu began") { !project.isAskingForCodex }

        // Used now: the menu asked for once more has it.
        try session("s1", ["Do it"])
        XCTAssertEqual(titles(), [])
        try await waitFor("the look after that") { !project.isAskingForCodex }
        XCTAssertTrue(project.usesCodex)
        XCTAssertEqual(titles(), [title])

        let commit = Commit(hash: "abc", parents: [], author: "Test Author", email: "", date: .now, refs: [], subject: "", body: "")
        let change = FileChange(path: "src/a.kt", kind: .modified)
        XCTAssertTrue(store.commitFileMenu(change, in: commit, project: project).items.map(\.title).contains(title))

        let remote = Project(url: URL(projectKey: "ssh://me@server/shop"))
        Project.checkForCodex([remote])
        XCTAssertFalse(remote.isAskingForCodex, "Codex keeps its records there")
    }
}
