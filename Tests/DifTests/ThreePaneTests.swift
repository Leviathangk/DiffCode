import AppKit
import XCTest
@testable import DifKit

/// A file in conflict in three panes (#178): how it opens, and what its buttons, typing and undo do to the result and to
/// the file. The same cases as in `app/three_panes.rs`.
@MainActor final class ThreePaneTests: XCTestCase {
    private var root: URL!
    private var three = true

    override func setUp() async throws {
        three = Settings.shared.threePaneMerge
        Settings.shared.threePaneMerge = true
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-panes-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        Settings.shared.threePaneMerge = three
        try? FileManager.default.removeItem(at: root)
    }

    @discardableResult private func git(_ arguments: String..., stopping: Bool = false) throws -> String {
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = root
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let output = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, stopping ? 1 : 0, "git \(arguments.joined(separator: " "))")
        return String(decoding: output, as: UTF8.self)
    }

    private func write(_ text: String, to path: String = "story.txt") throws {
        try Data(text.utf8).write(to: root.appendingPathComponent(path))
    }

    private var file: String { (try? String(contentsOf: root.appendingPathComponent("story.txt"), encoding: .utf8)) ?? "gone" }

    /// A repository stopped at the conflicts of `story.txt`, whose three versions are given; `also` are other files of the same.
    private func merge(_ base: String?, _ ours: String, _ theirs: String, also: [String] = [], autocrlf: Bool = false) throws {
        func commit(_ text: String?, _ message: String) throws {
            if let text { for path in ["story.txt"] + also { try write(text, to: path) } }
            try git("add", "-A")
            try git("commit", "-q", "--allow-empty", "-m", message)
        }
        try git("init", "-q", "-b", "main")
        for (key, value) in [("user.name", "Test Author"), ("user.email", "test@example.com"), ("merge.conflictStyle", "merge"), ("core.autocrlf", "\(autocrlf)")] {
            try git("config", key, value)
        }
        try commit(base, "Start")
        try git("checkout", "-q", "-b", "other")
        try commit(theirs, "Theirs")
        try git("checkout", "-q", "main")
        try commit(ours, "Ours")
        try git("merge", "-q", "other", stopping: true)
    }

    /// Twenty lines, with two conflicts and a change of either side between them.
    private static let base = (1...20).map { "line \($0)" }
    private static let ours = changed([3: ["three of ours"], 8: ["eight of ours"], 17: []])
    private static let theirs = changed([3: ["three of theirs", "and more"], 12: ["line 12", "twelve and a half"], 17: ["seventeen of theirs"]])
    /// What the result reads while both are open.
    private static let result = changed([8: ["eight of ours"], 12: ["line 12", "twelve and a half"]])

    private static func changed(_ lines: [Int: [String]]) -> [String] { base.enumerated().flatMap { lines[$0.offset + 1] ?? [$0.element] } }
    private func text(_ lines: [String]) -> String { lines.map { $0 + "\n" }.joined() }

    private func stopAtTwo(also: [String] = []) throws { try merge(text(Self.base), text(Self.ours), text(Self.theirs), also: also) }

    /// The result with the lines that stand where the conflicts are.
    private func resolved(_ first: [String], _ second: [String]) -> [String] {
        Self.changed([3: first, 8: ["eight of ours"], 12: ["line 12", "twelve and a half"], 17: second])
    }

    private func open(width: CGFloat = 900) async throws -> (AppStore, Project, CodeScrollContainer) {
        let (store, project, container) = openMerge(root, width: width, for: self)
        try await settleMerge(store, project) { store.viewer.request?.kind == .conflicted }
        return (store, project, container)
    }

    /// Picks a file in the list, as a click does.
    private func pick(_ path: String, _ store: AppStore, _ project: Project) {
        project.selectedChangeID = ChangeRow.fileID(path)
        store.pickedInChanges(project)
    }

    private func threeWay(_ store: AppStore, line: UInt = #line) throws -> ThreeWayText { try XCTUnwrap(store.viewer.threeWay, line: line) }

    // MARK: Opening

    func testAFileInConflictOpensInThreePanes() async throws {
        try stopAtTwo()
        let (store, _, container) = try await open()
        let viewer = store.viewer, threeWay = try threeWay(store), document = try XCTUnwrap(viewer.document)
        XCTAssertEqual(document.left.lines, Self.ours)
        XCTAssertEqual(document.right.lines, Self.result, "the conflicts as the common ancestor has them, without git's markers")
        XCTAssertEqual(threeWay.incoming.right.lines, Self.theirs)
        XCTAssertTrue(threeWay.incoming.left === document.right, "one result between the two sides")
        XCTAssertEqual([threeWay.names.ours, threeWay.names.theirs], ["HEAD", "other"])
        XCTAssertEqual(threeWay.merge.conflicts.map(\.rows), [2..<3, 17..<18])
        XCTAssertEqual(threeWay.bands, [.init(rows: 2..<3, look: .conflict), .init(rows: 7..<8, look: .modified),
                                        .init(rows: 12..<13, look: .added), .init(rows: 17..<18, look: .conflict)])
        XCTAssertEqual([viewer.conflictCount, viewer.hunkCount], [2, 4])
        XCTAssertTrue(viewer.showsConflicts)
        XCTAssertFalse(viewer.canRevertHunks)
        XCTAssertNotNil(container.incoming)
        XCTAssertEqual(container.canvas.editSelection?.head, TextPosition(row: 2, column: 0), "ready at the first conflict")
        XCTAssertFalse(viewer.isDirty)
        let titles = store.mergeTitles(threeWay)
        XCTAssertEqual([titles.left, titles.right], ["HEAD · main", L("Incoming · other", "传入 · other")])
    }

    /// Two panes where three texts cannot be shown, or typed in.
    func testOthersOpenInTwo() async throws {
        func check(threePanes: Bool, _ kind: FileChange.Kind = .conflicted, line: UInt = #line) async {
            let request = DiffRequest(root: root, path: "story.txt", oldPath: nil, kind: kind, source: .worktree(base: "HEAD"), ignoreWhitespace: false)
            let document = await DiffLoader.load(request, threePanes: true)
            XCTAssertEqual(document.threeWay != nil, threePanes, line: line)
        }
        try stopAtTwo()
        await check(threePanes: true)
        await check(threePanes: false, .modified)
        // Too long a line to type in, and bytes that are no text.
        try write(file + String(repeating: "x", count: TextEditing.maxLineBytes + 1) + "\n")
        await check(threePanes: false)
        try write(file + "\0")
        await check(threePanes: false)
        // Added as it is, no version of either side is left to show.
        try write(text(Self.base))
        try git("add", "story.txt")
        await check(threePanes: false)
        try git("merge", "--abort")
        try git("rm", "-q", "story.txt")
        try git("commit", "-q", "-m", "Gone here")
        try git("merge", "-q", "other", stopping: true)
        await check(threePanes: false)
    }

    func testTwoPanesByTheSettingAndWhereItIsNarrow() async throws {
        try stopAtTwo()
        let (store, project, container) = try await open(width: 420)
        let viewer = store.viewer
        XCTAssertNil(viewer.threeWay, "no room for three")
        XCTAssertTrue(viewer.offersThreePanes)
        XCTAssertEqual(viewer.conflictCount, 2)
        // The switch over it: three all the same, the viewer alone in the window.
        store.showThreePanes(true)
        XCTAssertEqual(store.shownRegions, [.viewer])
        try await settleMerge(store, project) { viewer.threeWay != nil }
        XCTAssertNotNil(container.incoming)
        store.toggleMaximizeViewer()
        XCTAssertNotNil(viewer.threeWay, "one on screen stays as it is")
        try write(file.replacingOccurrences(of: "line 20", with: "line 20 by another program"))
        project.refresh()
        try await settleMerge(store, project) { viewer.document?.right.lines.last == "line 20 by another program" }
        XCTAssertNotNil(viewer.threeWay, "and when it is read again")
        // Off, and it is off for the next one, too.
        store.showThreePanes(false)
        try await settleMerge(store, project) { viewer.threeWay == nil }
        XCTAssertNil(container.incoming)
        XCTAssertFalse(Settings.shared.threePaneMerge)
        XCTAssertEqual(container.canvas.conflicts.count, 2, "with the buttons two panes have")
    }

    /// Asked for again while it is still being read, or left for it: until then another file is on screen.
    func testAFileAskedForAgainWhileItIsRead() async throws {
        try stopAtTwo(also: ["zebra.txt"])
        try write("line 1\n", to: "another.txt")
        let (store, project, _) = try await open()
        let viewer = store.viewer
        pick("another.txt", store, project)
        try await settleMerge(store, project) { viewer.request?.path == "another.txt" }
        XCTAssertNil(viewer.threeWay)
        pick("story.txt", store, project)
        store.syncViewer()
        XCTAssertTrue(viewer.isLoading)
        XCTAssertEqual(viewer.request?.path, "story.txt")
        viewer.reload()
        try await settleMerge(store, project) { viewer.request?.path == "story.txt" }
        XCTAssertNotNil(viewer.threeWay)

        // The switch was over a file that is left before it was read again: nothing is said over the next one.
        store.showThreePanes(false)
        try await settleMerge(store, project) { viewer.threeWay == nil }
        store.showThreePanes(true)
        XCTAssertTrue(viewer.isLoading)
        pick("another.txt", store, project)
        store.syncViewer()
        XCTAssertEqual(viewer.request?.path, "another.txt")
        try await settleMerge(store, project) { viewer.request?.path == "another.txt" }
        XCTAssertNil(store.toast)
        // One that cannot be shown in three says so.
        pick("story.txt", store, project)
        try await settleMerge(store, project) { viewer.threeWay != nil }
        store.showThreePanes(false)
        try await settleMerge(store, project) { viewer.threeWay == nil }
        try write(file + String(repeating: "x", count: TextEditing.maxLineBytes + 1) + "\n")
        store.showThreePanes(true)
        try await settleMerge(store, project) { store.toast != nil }
        XCTAssertNil(viewer.threeWay)
        XCTAssertEqual(store.toast, L("This file cannot be shown in three panes", "这个文件没法用三栏显示"))
    }

    // MARK: Deciding

    func testASideTakenGoesIntoTheResultAndTheFile() async throws {
        try stopAtTwo()
        let asMerged = file
        let (store, _, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas
        viewer.answerConflict(0, .theirs, take: true)
        XCTAssertEqual(viewer.document?.right.lines, resolved(["three of theirs", "and more"], ["line 17"]))
        XCTAssertEqual(viewer.conflictCount, 1)
        // The one still open keeps git's markers there.
        XCTAssertEqual(file, text(resolved(["three of theirs", "and more"], ["<<<<<<< HEAD", "=======", "seventeen of theirs", ">>>>>>> other"])))
        XCTAssertEqual(canvas.editSelection?.head, TextPosition(row: 2, column: 0))
        XCTAssertFalse(viewer.isDirty)

        // The other side below it.
        viewer.answerConflict(0, .ours, take: true)
        XCTAssertEqual(viewer.document?.right.lines, resolved(["three of theirs", "and more", "three of ours"], ["line 17"]))
        let both = file
        viewer.answerConflict(0, .ours, take: true)
        XCTAssertEqual(file, both, "it has no button any more")

        // Our side of the second has no lines: they go.
        viewer.answerConflict(1, .ours, take: true)
        XCTAssertEqual(file, text(resolved(["three of theirs", "and more", "three of ours"], [])))
        XCTAssertEqual(viewer.conflictCount, 0)
        XCTAssertTrue(viewer.showsConflicts, "Mark as Resolved is still to be clicked")
        XCTAssertEqual(try threeWay(store).bands.filter { $0.look == .settled }.map(\.rows), [2..<5, 19..<19])

        // Each is a step ⌘Z takes back, in the file as well.
        canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 1)
        canvas.undoTyping()
        XCTAssertEqual(try threeWay(store).merge.conflicts[0].addsBelow(.ours), true)
        canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 2)
        XCTAssertEqual(viewer.document?.right.lines, Self.result)
        viewer.saveNow()
        XCTAssertEqual(file, asMerged)
        canvas.redoTyping()
        canvas.redoTyping()
        XCTAssertEqual(viewer.conflictCount, 1)
        viewer.saveNow()
        XCTAssertEqual(file, both)
    }

    /// What is on screen the moment a button is clicked, or a step taken back, is what the comparison that follows gives.
    func testADecisionShowsAtOnceAsItStays() async throws {
        try stopAtTwo()
        let (store, _, container) = try await open()
        let viewer = store.viewer, threeWay = try threeWay(store), document = try XCTUnwrap(viewer.document)
        func shape(_ hunks: [Hunk]) -> [[Int]] { hunks.map { [$0.leftStart, $0.leftCount, $0.rightStart, $0.rightCount] } }
        func check(_ step: String, line: UInt = #line) async throws {
            let shown = (shape(document.hunks), shape(threeWay.incoming.hunks), threeWay.bands)
            let changes = await ThreeWayText.changes(threeWay.versions, result: document.right.lines, merge: threeWay.merge)
            threeWay.place(try XCTUnwrap(changes), in: document)
            XCTAssertEqual(shown.0, shape(document.hunks), step, line: line)
            XCTAssertEqual(shown.1, shape(threeWay.incoming.hunks), step, line: line)
            XCTAssertEqual(shown.2, threeWay.bands, step, line: line)
        }
        for (index, side) in [(0, ConflictSide.theirs), (0, .ours), (1, .ours), (1, .theirs)] {
            viewer.answerConflict(index, side, take: true)
            try await check("\(index) \(side) taken")
        }
        for _ in 0..<4 {
            container.canvas.undoTyping()
            try await check("undone")
        }
        XCTAssertEqual(viewer.conflictCount, 2)
        // Its line typed over, and a line put right below it.
        canvasType("x", at: 2, in: container.canvas)
        try await check("typed")
        canvasType("another\n", at: 3, in: container.canvas)
        try await check("a line below")
    }

    /// With everything deleted, what is taken is all there is.
    func testASideTakenIntoAnEmptiedResult() async throws {
        try stopAtTwo()
        let asMerged = file
        let (store, _, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas, threeWay = try threeWay(store), document = try XCTUnwrap(viewer.document)
        func rows() -> [Range<Int>] { threeWay.merge.conflicts.map(\.rows) }
        /// The comparison that follows, as after a pause in the typing.
        func compare(line: UInt = #line) async throws {
            let changes = await ThreeWayText.changes(threeWay.versions, result: document.right.lines, merge: threeWay.merge)
            threeWay.place(try XCTUnwrap(changes, line: line), in: document)
        }
        func empty(line: UInt = #line) {
            canvas.selectAll(nil)
            canvas.doCommand(by: #selector(NSResponder.deleteBackward(_:)))
            XCTAssertEqual(document.right.lines, [""], line: line)
        }
        empty()
        viewer.answerConflict(1, .theirs, take: true)
        XCTAssertEqual(file, "seventeen of theirs\n")
        XCTAssertEqual(rows(), [0..<0, 0..<1])
        try await compare()
        viewer.answerConflict(0, .theirs, take: true)
        XCTAssertEqual(file, "three of theirs\nand more\nseventeen of theirs\n")
        XCTAssertEqual(rows(), [0..<2, 2..<3])
        try await compare()
        // Emptied again, the other side of one whose lines were in it.
        empty()
        viewer.answerConflict(0, .ours, take: true)
        XCTAssertEqual(file, "three of ours\n")
        XCTAssertEqual(rows(), [0..<1, 1..<1])
        try await compare()
        while viewer.editor?.canUndo == true { canvas.undoTyping() }
        viewer.saveNow()
        XCTAssertEqual(file, asMerged)
        XCTAssertEqual(rows(), [2..<3, 17..<18])
    }

    private func canvasType(_ text: String, at line: Int, in canvas: CodeCanvasView) {
        canvas.placeCaret(line: line)
        canvas.insertText(text, replacementRange: NSRange(location: NSNotFound, length: 0))
    }

    func testASideLeftOut() async throws {
        try stopAtTwo()
        let asMerged = file
        let (store, _, container) = try await open()
        let viewer = store.viewer
        viewer.answerConflict(0, .ours, take: false)
        XCTAssertEqual([viewer.conflictCount, viewer.editor?.canUndo == true ? 1 : 0], [2, 1], "the other side may still be wanted")
        XCTAssertEqual(file, asMerged)
        XCTAssertFalse(viewer.isDirty)
        viewer.answerConflict(0, .theirs, take: false)
        XCTAssertEqual(viewer.conflictCount, 1)
        XCTAssertEqual(viewer.document?.right.lines, Self.result, "with neither, the lines both started from stay")
        XCTAssertEqual(file, text(resolved(["line 3"], ["<<<<<<< HEAD", "=======", "seventeen of theirs", ">>>>>>> other"])))
        container.canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 2)
        XCTAssertEqual(try threeWay(store).merge.conflicts[0].answer(.ours), .dropped)
        viewer.saveNow()
        XCTAssertEqual(file, asMerged)
        container.canvas.undoTyping()
        XCTAssertEqual(try threeWay(store).merge.conflicts[0].answer(.ours), .open)
    }

    func testAllOfThemAtOnce() async throws {
        try stopAtTwo()
        let asMerged = file
        let (store, _, container) = try await open()
        let viewer = store.viewer
        viewer.answerOpenConflicts(.theirs)
        XCTAssertEqual(file, text(resolved(["three of theirs", "and more"], ["seventeen of theirs"])))
        XCTAssertEqual(viewer.conflictCount, 0)
        XCTAssertEqual(container.canvas.editSelection?.head, TextPosition(row: 2, column: 0))
        container.canvas.undoTyping()
        viewer.saveNow()
        XCTAssertEqual(file, asMerged, "one step")
        XCTAssertFalse(viewer.editor?.canUndo ?? true)
        // One already decided is left as it is.
        viewer.answerConflict(1, .theirs, take: true)
        viewer.answerOpenConflicts(.ours)
        XCTAssertEqual(file, text(resolved(["three of ours"], ["seventeen of theirs"])))
        for _ in 0..<2 { container.canvas.undoTyping() }
        // One whose lines were left out is still open: now they are wanted.
        viewer.answerConflict(0, .theirs, take: false)
        viewer.answerOpenConflicts(.theirs)
        XCTAssertEqual(file, text(resolved(["three of theirs", "and more"], ["seventeen of theirs"])))
        XCTAssertEqual(viewer.conflictCount, 0)
        container.canvas.undoTyping()
        XCTAssertEqual(try threeWay(store).merge.conflicts[0].answer(.theirs), .dropped)
        // The one that is left is no other case.
        viewer.answerConflict(1, .ours, take: true)
        viewer.answerOpenConflicts(.theirs)
        XCTAssertEqual(file, text(resolved(["three of theirs", "and more"], [])))
        for _ in 0..<3 { container.canvas.undoTyping() }
        XCTAssertEqual(viewer.conflictCount, 2)
        // What was being composed in one is typed by the click, and stays.
        container.canvas.placeCaret(line: 2, column: 4)
        container.canvas.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(viewer.conflictCount, 2)
        viewer.answerOpenConflicts(.ours)
        XCTAssertEqual(file, text(resolved(["lineni 3"], [])))
    }

    /// Lines beside an open conflict were edited, and the file is read again: what was there before does not come back.
    func testAFileEditedBesideAConflictIsReadAgain() async throws {
        try stopAtTwo()
        let (store, project, container) = try await open()
        let viewer = store.viewer
        for line in [16, 18] {
            container.canvas.placeCaret(line: line, column: 7)
            container.canvas.insertText("x", replacementRange: NSRange(location: NSNotFound, length: 0))
        }
        viewer.saveNow()
        let edited = try XCTUnwrap(viewer.document?.right.lines)
        XCTAssertEqual(Array(edited[15..<19]), ["line 15", "line 16x", "line 17", "line 18x"])
        viewer.reload()
        try await settleMerge(store, project) { true }
        XCTAssertEqual(viewer.document?.right.lines, edited)
        XCTAssertEqual(viewer.conflictCount, 2)
        viewer.answerConflict(1, .ours, take: true)
        XCTAssertTrue(file.hasSuffix("line 15\nline 16x\nline 18x\nline 19\nline 20\n"), file)
    }

    /// Another program changes the file while the incoming version has the keyboard: a space still scrolls.
    func testTheKeyboardStaysWhereItWasWhenTheFileIsReadAgain() async throws {
        try stopAtTwo()
        let (store, project, container) = try await open()
        let incoming = try XCTUnwrap(container.incoming)
        let window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.contentView = container
        for (index, canvas) in [incoming, container.canvas].enumerated() {
            container.canvas.placeCaret(line: 2)
            window.makeFirstResponder(canvas)
            let last = "changed elsewhere \(index)"
            var lines = file.components(separatedBy: "\n")
            lines[lines.count - 2] = last
            try write(lines.joined(separator: "\n"))
            project.refresh()
            try await settleMerge(store, project) { store.viewer.document?.right.lines.last == last }
            XCTAssertTrue(window.firstResponder === canvas)
            XCTAssertTrue(container.activeCanvas === canvas)
            XCTAssertEqual(container.canvas.editSelection?.head, TextPosition(row: 2, column: 0))
        }
    }

    /// Resolved in two panes, where there was no room for more; and in conflict again, where there is.
    func testInConflictAgainItOpensAsTheSettingSays() async throws {
        try stopAtTwo()
        let (store, project, container) = try await open(width: 420)
        let viewer = store.viewer
        XCTAssertNil(viewer.threeWay)
        container.canvas.doCommand(by: #selector(NSResponder.selectAll(_:)))
        container.canvas.insertText("all by hand", replacementRange: NSRange(location: NSNotFound, length: 0))
        viewer.saveNow()
        store.markResolved("story.txt", in: project)
        try await settleMerge(store, project) { viewer.request?.kind != .conflicted }
        container.setFrameSize(NSSize(width: 900, height: container.frame.height))
        container.layoutSubtreeIfNeeded()
        try git("checkout", "-m", "story.txt")
        project.refresh()
        try await settleMerge(store, project) { viewer.request?.kind == .conflicted && viewer.conflictCount == 2 }
        XCTAssertNotNil(viewer.threeWay)
    }

    func testTypingIntoAConflictResolvesIt() async throws {
        try stopAtTwo()
        let (store, _, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas
        func type(_ text: String) { canvas.insertText(text, replacementRange: NSRange(location: NSNotFound, length: 0)) }
        // Beside the conflicts it leaves them alone: they move along.
        canvas.placeCaret(line: 0)
        type("a line above\n")
        XCTAssertEqual(viewer.conflictCount, 2)
        viewer.saveNow()
        XCTAssertTrue(file.hasPrefix("a line above\nline 1\nline 2\n<<<<<<< HEAD\nthree of ours\n=======\nthree of theirs\nand more\n>>>>>>> other\nline 4\n"), file)
        XCTAssertEqual(try threeWay(store).merge.conflicts.map(\.rows), [3..<4, 18..<19])
        canvas.placeCaret(line: 3, column: 5)
        type("and ")
        XCTAssertEqual(viewer.conflictCount, 1)
        viewer.saveNow()
        XCTAssertTrue(file.hasPrefix("a line above\nline 1\nline 2\nline and 3\nline 4\n"), file)
        // A side taken now replaces what was typed.
        viewer.answerConflict(0, .ours, take: true)
        XCTAssertTrue(file.hasPrefix("a line above\nline 1\nline 2\nthree of ours\nline 4\n"), file)
        canvas.undoTyping()
        XCTAssertEqual(viewer.document?.right.lines[3], "line and 3")
        XCTAssertEqual(viewer.conflictCount, 1)
        canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 2)
    }

    /// What an input method shows while it composes is not typed yet: it decides nothing, and leaves nothing behind.
    func testComposingInAConflictDecidesNothing() async throws {
        try stopAtTwo()
        let asMerged = file
        let (store, _, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas, threeWay = try threeWay(store), none = NSRange(location: NSNotFound, length: 0)
        func compose(_ text: String) { canvas.setMarkedText(text, selectedRange: NSRange(location: text.utf16.count, length: 0), replacementRange: none) }
        let bands = threeWay.bands
        canvas.placeCaret(line: 2, column: 4)
        compose("n")
        compose("ni")
        XCTAssertEqual(viewer.document?.right.lines[2], "lineni 3")
        XCTAssertEqual(viewer.conflictCount, 2)
        XCTAssertEqual(threeWay.bands, bands)
        compose("")
        XCTAssertEqual(viewer.conflictCount, 2)
        viewer.saveNow()
        XCTAssertEqual(file, asMerged)
        XCTAssertEqual(viewer.editor?.canUndo, false)
        // What comes of it is typed, and resolves the conflict.
        compose("ni")
        canvas.insertText("你", replacementRange: none)
        XCTAssertEqual(viewer.document?.right.lines[2], "line你 3")
        XCTAssertEqual(viewer.conflictCount, 1)
        viewer.saveNow()
        XCTAssertEqual(file, text(resolved(["line你 3"], ["<<<<<<< HEAD", "=======", "seventeen of theirs", ">>>>>>> other"])))
        canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 2)
        viewer.saveNow()
        XCTAssertEqual(file, asMerged)
        // A button takes in what was being composed first, as a click anywhere does.
        compose("ni")
        viewer.answerConflict(0, .ours, take: true)
        XCTAssertEqual(viewer.document?.right.lines[2], "three of ours")
        canvas.undoTyping()
        XCTAssertEqual(viewer.document?.right.lines[2], "lineni 3")
        XCTAssertEqual(viewer.conflictCount, 1)
        canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 2)
    }

    /// A composition that is given up is no change, nothing to save, and the line is still from the commit it was from.
    func testACompositionGivenUpLeavesNoTrace() async throws {
        try write("one\ntwo\nthree\n", to: "west.txt")
        try stopAtTwo()
        try write("one\ntwo\nthree of mine\n", to: "west.txt")
        let (store, project, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas, threeWay = try threeWay(store), none = NSRange(location: NSNotFound, length: 0)
        func compose(_ text: String) { canvas.setMarkedText(text, selectedRange: NSRange(location: text.utf16.count, length: 0), replacementRange: none) }
        let bands = threeWay.bands
        canvas.placeCaret(line: 0)
        compose("ni")
        XCTAssertNotEqual(threeWay.bands, bands)
        compose("")
        try await settleMerge(store, project) { threeWay.bands == bands && viewer.editor?.isDirty == false }
        // In two panes as well.
        pick("west.txt", store, project)
        try await settleMerge(store, project) { viewer.request?.path == "west.txt" }
        viewer.toggleAnnotate()
        try await settleMerge(store, project) { canvas.annotations != nil }
        let commits = canvas.annotations?.lines
        XCTAssertNotNil(project.previewTab)
        for end in [{ compose("") }, { canvas.insertText("", replacementRange: none) }] {
            canvas.placeCaret(line: 0)
            compose("ni")
            XCTAssertEqual(viewer.document?.hunks.count, 2)
            XCTAssertNotEqual(canvas.annotations?.lines, commits)
            end()
            try await settleMerge(store, project) { viewer.document?.hunks.count == 1 && canvas.annotations?.lines == commits && viewer.editor?.isDirty == false }
        }
        XCTAssertEqual(project.previewTab?.request.path, "west.txt", "still a preview")
        compose("ni")
        canvas.insertText("\u{4f60}", replacementRange: none)
        XCTAssertNil(project.previewTab)
    }

    /// An empty line is a line; only of a result with nothing in it, it is none.
    func testABlankLineThatBothSidesHaveStays() async throws {
        let cases: [(String?, String, String, [ConflictSide], String)] = [
            (nil, "\nfoo\n", "\nbar\n", [.ours], "\nfoo\n"),
            ("\n", "\nfoo\n", "\nbar\n", [.theirs], "\nbar\n"),
            (nil, "foo\n\n", "bar\n\n", [.ours], "foo\n\n"),
            (nil, "\n", "foo\n", [.ours, .theirs], "\nfoo\n"),
            (nil, "\n", "foo\n", [.theirs, .ours], "foo\n\n"),
            ("one\n", "", "foo\n", [.ours, .theirs], "foo\n"),
            (nil, "foo\n", "bar", [.ours, .theirs], "foo\nbar"),
        ]
        for (index, (base, ours, theirs, sides, wanted)) in cases.enumerated() {
            root.appendPathComponent("\(index)")
            defer { root.deleteLastPathComponent() }
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            try merge(base, ours, theirs)
            let (store, _, container) = try await open()
            for side in sides { store.viewer.answerConflict(0, side, take: true) }
            XCTAssertNotNil(container.incoming)
            XCTAssertEqual(file, wanted, "\(String(describing: base)) \(ours) \(theirs) \(sides)")
        }
    }

    /// Whatever is clicked, typed, composed and taken back, in whichever order: the conflicts keep their places in the text, the
    /// file has git's markers for those still open and for no other, and with every step taken back it is as git left it.
    func testAnyOrderOfClicksAndTyping() async throws {
        let six = "one\ntwo\nthree\nfour\nfive\n"
        let versions: [(String?, String, String)] = [
            (text(Self.base), text(Self.ours), text(Self.theirs)),
            (nil, "ours\n", "theirs\nand more\n"),
            ("one\n", "", "theirs\nand more\n"),
            (six + "six\n", "zero\n" + six + "six of ours", "nought\n" + six + "six of theirs\n"),
        ]
        for (index, version) in versions.enumerated() {
            root.appendPathComponent("\(index)")
            defer { root.deleteLastPathComponent() }
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            try merge(version.0, version.1, version.2)
            let asMerged = file
            let (store, _, container) = try await open()
            let viewer = store.viewer, canvas = container.canvas, none = NSRange(location: NSNotFound, length: 0)
            let threeWay = try threeWay(store), document = try XCTUnwrap(viewer.document), editor = try XCTUnwrap(viewer.editor)
            let opened = threeWay.merge
            var seed: UInt64 = 178 + UInt64(index)
            func random(_ n: Int) -> Int {
                seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
                return Int(seed >> 33) % n
            }
            func place() -> TextPosition {
                let row = random(document.right.lines.count)
                return TextPosition(row: row, column: random(document.right.lines[row].utf16.count + 1))
            }
            func step() -> String {
                switch random(12) {
                case 0...3:
                    let conflict = random(opened.conflicts.count), side: ConflictSide = random(2) == 0 ? .ours : .theirs, take = random(3) > 0
                    viewer.answerConflict(conflict, side, take: take)
                    return "\(side) of \(conflict) \(take ? "taken" : "left out")"
                case 4:
                    let side: ConflictSide = random(2) == 0 ? .ours : .theirs
                    viewer.answerOpenConflicts(side)
                    return "all from \(side)"
                case 5, 6:
                    canvas.setCaret(place())
                    let typed = ["x", "\n", "a line\nand another\n"][random(3)]
                    canvas.insertText(typed, replacementRange: none)
                    return "typed \(typed.debugDescription)"
                case 7:
                    canvas.setSelection((place(), place()))
                    canvas.doCommand(by: #selector(NSResponder.deleteBackward(_:)))
                    return "deleted"
                case 8:
                    canvas.selectAll(nil)
                    canvas.doCommand(by: #selector(NSResponder.deleteBackward(_:)))
                    return "all deleted"
                case 9:
                    let before = (threeWay.merge, document.right.lines)
                    canvas.setCaret(place())
                    canvas.setMarkedText("n", selectedRange: NSRange(location: 1, length: 0), replacementRange: none)
                    canvas.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0), replacementRange: none)
                    XCTAssertEqual(threeWay.merge, before.0)
                    let ends = random(2) == 0
                    if ends { canvas.insertText("你", replacementRange: none) } else { canvas.setMarkedText("", selectedRange: NSRange(location: 0, length: 0), replacementRange: none) }
                    if !ends {
                        XCTAssertEqual(threeWay.merge, before.0)
                        XCTAssertEqual(document.right.lines, before.1)
                    }
                    return ends ? "composed" : "composed and given up"
                case 10:
                    canvas.undoTyping()
                    return "undone"
                default:
                    canvas.redoTyping()
                    return "redone"
                }
            }
            var steps: [String] = []
            for _ in 0..<80 {
                steps.append(step())
                let told = "\(index): \(steps.suffix(4))", lines = document.right.lines, conflicts = threeWay.merge.conflicts
                XCTAssertTrue(zip(conflicts, conflicts.dropFirst()).allSatisfy { $0.rows.upperBound <= $1.rows.lowerBound }, told)
                XCTAssertLessThanOrEqual(try XCTUnwrap(conflicts.last).rows.upperBound, lines.count, told)
                XCTAssertEqual(viewer.conflictCount, threeWay.merge.openCount, told)
                viewer.saveNow()
                XCTAssertFalse(viewer.isDirty, told)
                XCTAssertEqual(file.components(separatedBy: "<<<<<<< ").count - 1, viewer.conflictCount, told)
                let compared = await ThreeWayText.changes(threeWay.versions, result: lines, merge: threeWay.merge)
                threeWay.place(try XCTUnwrap(compared, told), in: document)
                if testRun?.failureCount ?? 0 > 0 { return }
            }
            let last = (document.right.lines, threeWay.merge, file)
            var taken = 0
            while editor.canUndo { canvas.undoTyping(); taken += 1 }
            viewer.saveNow()
            XCTAssertEqual(file, asMerged, "\(index)")
            XCTAssertEqual(threeWay.merge, opened, "\(index)")
            for _ in 0..<taken { canvas.redoTyping() }
            viewer.saveNow()
            XCTAssertEqual(document.right.lines, last.0, "\(index)")
            XCTAssertEqual(threeWay.merge, last.1, "\(index)")
            XCTAssertEqual(file, last.2, "\(index)")
            store.closeDown()
        }
    }

    /// At the end of the file, whether it ends with a line break goes with the lines.
    func testTheLastLineEndsAsTheSideTaken() async throws {
        try merge("one\ntwo\nthree\nfour\nfive\nsix\n", "one\ntwo\nthree\nfour\nfive\nsix of ours", "one\ntwo\nthree\nfour\nfive\nsix of theirs\n")
        let (store, _, container) = try await open()
        let viewer = store.viewer
        viewer.answerConflict(0, .ours, take: true)
        XCTAssertEqual(file, "one\ntwo\nthree\nfour\nfive\nsix of ours")
        viewer.answerConflict(0, .theirs, take: true)
        XCTAssertEqual(file, "one\ntwo\nthree\nfour\nfive\nsix of ours\nsix of theirs\n")
        container.canvas.undoTyping()
        viewer.saveNow()
        XCTAssertEqual(file, "one\ntwo\nthree\nfour\nfive\nsix of ours")
    }

    /// Both sides added the file, one of them empty: the result has nothing to start from, and may end as nothing.
    func testAFileBothSidesAdded() async throws {
        try merge(nil, "ours\n", "theirs\nand more\n")
        var (store, _, container) = try await open()
        XCTAssertEqual(store.viewer.document?.right.lines, [""])
        store.viewer.answerConflict(0, .ours, take: true)
        XCTAssertEqual(file, "ours\n")
        store.viewer.answerConflict(0, .theirs, take: true)
        XCTAssertEqual(file, "ours\ntheirs\nand more\n")
        container.canvas.undoTyping()
        container.canvas.undoTyping()
        XCTAssertEqual(store.viewer.document?.right.lines, [""])
        XCTAssertEqual(store.viewer.conflictCount, 1)
        store.closeDown()

        try FileManager.default.removeItem(at: root)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try merge("one\n", "", "theirs\nand more\n")
        (store, _, container) = try await open()
        store.viewer.answerConflict(0, .ours, take: true)
        XCTAssertEqual(file, "")
        store.viewer.answerConflict(0, .theirs, take: true)
        XCTAssertEqual(file, "theirs\nand more\n")
    }

    func testLinesKeepHowTheyEnd() async throws {
        func crlf(_ lines: [String]) -> String { lines.map { $0 + "\r\n" }.joined() }
        try merge(crlf(Self.base), crlf(Self.ours), crlf(Self.theirs))
        let asMerged = file
        let (store, _, container) = try await open()
        store.viewer.answerOpenConflicts(.theirs)
        XCTAssertEqual(file, crlf(resolved(["three of theirs", "and more"], ["seventeen of theirs"])))
        container.canvas.undoTyping()
        store.viewer.saveNow()
        XCTAssertEqual(file, asMerged)
    }

    /// As git sets it up on Windows: the versions have plain line feeds, the file on disk does not.
    func testLinesEndAsOnDiskNotAsInTheRepository() async throws {
        func crlf(_ lines: [String]) -> String { lines.map { $0 + "\r\n" }.joined() }
        try merge(crlf(Self.base), crlf(Self.ours), crlf(Self.theirs), autocrlf: true)
        XCTAssertTrue(file.contains("\r\n<<<<<<< HEAD\r\n"), file)
        let asMerged = file
        let (store, _, container) = try await open()
        XCTAssertEqual(store.viewer.document?.right.lines, Self.result)
        XCTAssertTrue(try threeWay(store).bands.allSatisfy { $0.rows.count < 3 }, "how lines end makes no difference")
        store.viewer.answerConflict(0, .theirs, take: true)
        store.viewer.answerConflict(0, .ours, take: true)
        store.viewer.answerOpenConflicts(.theirs)
        XCTAssertEqual(file, crlf(resolved(["three of theirs", "and more", "three of ours"], ["seventeen of theirs"])))
        for _ in 0..<3 { container.canvas.undoTyping() }
        store.viewer.saveNow()
        XCTAssertEqual(file, asMerged)
    }

    // MARK: Two panes, three panes, and none

    func testTheSwitchKeepsThePlaceAndTheSteps() async throws {
        try stopAtTwo()
        let (store, project, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas
        viewer.answerConflict(0, .theirs, take: true)
        canvas.placeCaret(line: 16)
        XCTAssertEqual(canvas.currentFileLine(), 17)
        store.showThreePanes(false)
        try await settleMerge(store, project) { viewer.threeWay == nil }
        XCTAssertEqual(viewer.document.map { text($0.right.lines) }, file)
        XCTAssertEqual(canvas.editSelection?.head.row, 16, "the same line")
        XCTAssertEqual(canvas.conflicts.count, 1)
        XCTAssertFalse(viewer.editor?.canUndo ?? true, "steps of the other text are none of this one")
        store.showThreePanes(true)
        try await settleMerge(store, project) { viewer.threeWay != nil }
        XCTAssertEqual(canvas.editSelection?.head.row, 16)
        XCTAssertTrue(viewer.editor?.canUndo ?? false, "the steps are back")
        canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 2)
        XCTAssertEqual(viewer.document?.right.lines, Self.result)

        // Resolved in two panes, there is none to open in three.
        store.showThreePanes(false)
        try await settleMerge(store, project) { viewer.threeWay == nil }
        viewer.resolveConflict(0, choice: .ours)
        viewer.resolveConflict(0, choice: .theirs)
        store.showThreePanes(true)
        try await settleMerge(store, project) { viewer.threeWay != nil }
        XCTAssertEqual(viewer.conflictCount, 0)
        XCTAssertEqual(viewer.document.map { text($0.right.lines) }, file)
    }

    func testMarkedAsResolvedItIsADiffAgain() async throws {
        try stopAtTwo()
        let (store, project, container) = try await open()
        let viewer = store.viewer
        viewer.answerOpenConflicts(.theirs)
        store.markResolved("story.txt", in: project)
        try await settleMerge(store, project) { viewer.request?.kind == .modified }
        XCTAssertNil(viewer.threeWay)
        XCTAssertNil(container.incoming)
        XCTAssertFalse(viewer.showsConflicts)
        XCTAssertTrue(viewer.canRevertHunks)
        XCTAssertEqual(viewer.document.map { text($0.right.lines) }, file)
        XCTAssertEqual(try git("ls-files", "--unmerged"), "")
    }

    /// With one left in it, it says so first.
    func testMarkingItAsResolvedWithAConflictOpenAsksFirst() async throws {
        try stopAtTwo()
        let (store, project, _) = try await open()
        store.viewer.answerConflict(0, .ours, take: true)
        let asks = L("A conflict that is still open stays in the file", "还没处理的冲突，会连同 git 的")
        store.markResolved("story.txt", in: project)
        XCTAssertEqual(store.dialog?.message.hasPrefix(asks), true)
        XCTAssertNotEqual(try git("ls-files", "--unmerged"), "")
        // Of a file that is not the one on screen it says what is in it.
        try write(text(["<<<<<<< HEAD", "one", "=======", "two", ">>>>>>> other"]), to: "notes.txt")
        store.markResolved("notes.txt", in: project)
        XCTAssertEqual(store.dialog?.message.hasPrefix(L("Lines starting with <<<<<<<", "文件里还有以 <<<<<<<")), true)
    }

    // MARK: Going through them

    func testF7GoesThroughTheOpenOnesAndThenThroughAllChanges() async throws {
        try stopAtTwo(also: ["zebra.txt"])
        let (store, project, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas
        func row() -> Int? { canvas.editSelection?.head.row }
        XCTAssertEqual(row(), 2)
        viewer.stepDifference(1)
        XCTAssertEqual(row(), 17, "past what git merged by itself")
        viewer.stepDifference(1)
        XCTAssertEqual(row(), 17, "the first press at the end only says so")
        XCTAssertEqual(viewer.request?.path, "story.txt")
        // From below the last, one still open further up comes first.
        canvas.placeCaret(line: 19)
        viewer.stepDifference(1)
        XCTAssertEqual(row(), 2)
        canvas.placeCaret(line: 0)
        viewer.stepDifference(-1)
        XCTAssertEqual(row(), 17)
        viewer.stepDifference(-1)
        XCTAssertEqual(row(), 2)
        viewer.answerOpenConflicts(.ours)
        try await settleMerge(store, project) { viewer.hunkCount == viewer.differenceCount }
        canvas.placeCaret(line: 0)
        var rows: [Int?] = []
        for _ in 0..<4 {
            viewer.stepDifference(1)
            rows.append(row())
        }
        XCTAssertEqual(rows, [2, 7, 12, 17], "with none open, all changes")
        viewer.stepDifference(1)
        viewer.stepDifference(1)
        try await settleMerge(store, project) { viewer.request?.path == "zebra.txt" }
        XCTAssertEqual(row(), 2)
    }

    /// At the end of the file there is no line below the last for the caret to be in.
    func testF7GoesOnFromAConflictAfterTheLastLine() async throws {
        try merge("one\ntwo\n", "one\ntwo\nthree\n", "one\ntwo\nfour\n", also: ["zebra.txt"])
        let (store, project, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas
        XCTAssertEqual(try threeWay(store).merge.conflicts.map(\.rows), [2..<2])
        XCTAssertEqual(canvas.editSelection?.head.row, 1)
        viewer.stepDifference(1)
        XCTAssertEqual(viewer.request?.path, "story.txt", "the first press at the end only says so")
        viewer.stepDifference(1)
        try await settleMerge(store, project) { viewer.request?.path == "zebra.txt" }
        canvas.placeCaret(line: 0)
        viewer.stepDifference(1)
        XCTAssertEqual(canvas.editSelection?.head.row, 1)
        viewer.stepDifference(-1)
        XCTAssertEqual(viewer.request?.path, "zebra.txt")
        viewer.stepDifference(-1)
        try await settleMerge(store, project) { viewer.request?.path == "story.txt" }
    }

    /// Reached from the file after it, it opens at its end.
    func testShiftF7OpensAFileAtItsLastConflict() async throws {
        try stopAtTwo(also: ["apple.txt", "zebra.txt"])
        let (store, project, container) = try await open()
        let viewer = store.viewer
        pick("zebra.txt", store, project)
        try await settleMerge(store, project) { viewer.request?.path == "zebra.txt" }
        viewer.stepDifference(-1)
        XCTAssertEqual(viewer.request?.path, "zebra.txt", "the first press at the start only says so")
        viewer.stepDifference(-1)
        try await settleMerge(store, project) { viewer.request?.path == "story.txt" }
        XCTAssertEqual(container.canvas.editSelection?.head.row, 17)
    }

    /// The file has git's markers where the result still has a conflict: what is said of its lines outside is the file's.
    func testLineNumbersOutsideAreTheFiles() async throws {
        try stopAtTwo()
        let (store, _, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas, merge = try threeWay(store).merge
        let written = file.components(separatedBy: "\n")
        for (row, line) in Self.result.enumerated() where row != 2 && row != 17 {
            XCTAssertEqual(written[merge.fileLine(ofRow: row)], line)
            XCTAssertEqual(merge.row(ofFileLine: merge.fileLine(ofRow: row)), row)
        }
        XCTAssertEqual(written[merge.fileLine(ofRow: 2)], "<<<<<<< HEAD")
        for (line, text) in written.dropLast().enumerated() {
            let row = merge.row(ofFileLine: line)
            XCTAssertTrue(row == 2 || row == 17 || Self.result[row] == text, "\(line) \(text)")
        }
        viewer.reveal(line: 9)
        XCTAssertEqual(canvas.editSelection?.head.row, 3, "line 9 of the file is \(written[8])")
        XCTAssertEqual(canvas.currentFileLine(), 9)
        XCTAssertEqual(canvas.editorLocation().line, 9)
        viewer.reveal(line: 9, asShown: true)
        XCTAssertEqual(canvas.editSelection?.head.row, 8, "Go to Line means the numbers on screen")
        canvas.setSelection((TextPosition(row: 3, column: 0), TextPosition(row: 5, column: 2)))
        XCTAssertEqual(canvas.selectedLineRange(), 9...11)
    }

    /// The result is beside HEAD's version, whichever one two panes would show.
    func testTheHistoryOfLinesIsOfHeads() async throws {
        try stopAtTwo()
        let (store, project, container) = try await open()
        project.conflictBase = .incoming
        store.showThreePanes(false)
        try await settleMerge(store, project) { store.viewer.threeWay == nil && store.viewer.request?.source == .worktree(base: ":3") }
        // In two panes the lines of that version are in no commit to start from.
        let request = try XCTUnwrap(store.viewer.request)
        XCTAssertFalse(store.selectionMayHaveHistory(request, (.left, 0...1), in: project))
        XCTAssertTrue(store.selectionMayHaveHistory(request, (.right, 0...1), in: project))

        store.showThreePanes(true)
        try await settleMerge(store, project) { store.viewer.threeWay != nil }
        container.canvas.setSelection((TextPosition(row: 15, column: 0), TextPosition(row: 16, column: 2)))
        XCTAssertEqual(Array(Self.result[15..<17]), ["line 15", "line 16"])
        store.showHistoryForSelection()
        XCTAssertEqual(project.history?.lines, 15...16)
        XCTAssertEqual(project.history?.rev, "HEAD")

        // Lines of the incoming version are in no commit of this branch: the file's history it is.
        let window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.contentView = container
        container.layoutSubtreeIfNeeded()
        let incoming = try XCTUnwrap(container.incoming), line = incoming.codeFont.lineHeight
        func mouse(_ type: NSEvent.EventType, row: CGFloat) -> NSEvent {
            let point = container.convert(CGPoint(x: incoming.frame.minX + container.canvas.connectorWidth + 60, y: (row + 0.5) * line), to: nil)
            return NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber,
                                      context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        }
        /// The menu's entry for the selected lines, asked for over the incoming version or over the result.
        func item(incoming isIncoming: Bool) -> NSMenuItem? {
            let events = container.subviews.lazy.compactMap { ($0 as? NSScrollView)?.documentView }.first
            let x = isIncoming ? incoming.frame.minX + container.canvas.connectorWidth + 60 : container.strips[0].maxX + 60
            let event = NSEvent.mouseEvent(with: .rightMouseDown, location: container.convert(CGPoint(x: x, y: line / 2), to: nil), modifierFlags: [],
                                           timestamp: 0, windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
            let menu = events?.menu(for: event)
            XCTAssertNotNil(menu)
            return menu?.items.first { $0.title == L("Show History for Selection", "查看所选内容的历史") }
        }
        XCTAssertNotNil(item(incoming: false))
        incoming.handleMouseDown(mouse(.leftMouseDown, row: 0))
        incoming.handleMouseDragged(mouse(.leftMouseDragged, row: 2))
        incoming.handleMouseUp(mouse(.leftMouseUp, row: 2))
        XCTAssertNotNil(incoming.selectedText())
        XCTAssertNil(container.canvas.selectedText(), "one pane has something selected")
        store.showHistoryForSelection()
        XCTAssertNotNil(project.history)
        XCTAssertNil(project.history?.lines)
        XCTAssertNil(item(incoming: true))
    }

    // MARK: Nothing typed is lost

    func testAChangeOnDiskUnderTypingComesInAsAStep() async throws {
        try stopAtTwo()
        let (store, project, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas
        canvas.placeCaret(line: 0)
        canvas.insertText("typed ", replacementRange: NSRange(location: NSNotFound, length: 0))
        let theirs = file.replacingOccurrences(of: "line 20", with: "line 20 by another program")
        try write(theirs)
        viewer.saveNow()
        try await settleMerge(store, project) { viewer.document?.right.lines.last == "line 20 by another program" }
        XCTAssertEqual(file, theirs)
        XCTAssertEqual(viewer.document?.right.lines.first, "line 1")
        XCTAssertEqual(viewer.conflictCount, 2)
        canvas.undoTyping()
        XCTAssertEqual(viewer.document?.right.lines.first, "typed line 1")
        XCTAssertEqual(viewer.conflictCount, 2)
        viewer.saveNow()
        XCTAssertTrue(file.hasPrefix("typed line 1\nline 2\n<<<<<<< HEAD\n"), file)
        XCTAssertTrue(file.hasSuffix("line 20\n"), file)
    }

    func testTypingThatCouldNotBeWrittenComesBack() async throws {
        try stopAtTwo(also: ["zebra.txt"])
        let asMerged = file
        let (store, project, container) = try await open()
        let viewer = store.viewer, canvas = container.canvas, path = root.appendingPathComponent("story.txt").path
        canvas.placeCaret(line: 0)
        canvas.insertText("typed ", replacementRange: NSRange(location: NSNotFound, length: 0))
        try FileManager.default.setAttributes([.posixPermissions: 0o444], ofItemAtPath: path)
        viewer.answerConflict(0, .theirs, take: true)
        XCTAssertTrue(viewer.isDirty)
        pick("zebra.txt", store, project)
        try await settleMerge(store, project) { viewer.request?.path == "zebra.txt" }
        XCTAssertEqual(file, asMerged)
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: path)
        // However files open meanwhile, it comes back as it was typed.
        Settings.shared.threePaneMerge = false
        pick("story.txt", store, project)
        try await settleMerge(store, project) { viewer.request?.path == "story.txt" }
        XCTAssertEqual(viewer.document?.right.lines.prefix(4), ["typed line 1", "line 2", "three of theirs", "and more"])
        XCTAssertEqual(viewer.conflictCount, 1)
        viewer.saveNow()
        XCTAssertTrue(file.hasPrefix("typed line 1\nline 2\nthree of theirs\nand more\nline 4\n"), file)
        canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 2)
    }

    /// Over another merge the text goes on with git's markers in it, in two panes.
    func testTypingOverAnotherMergeComesBackAsTheFileWouldBe() async throws {
        try stopAtTwo(also: ["zebra.txt"])
        let (store, project, container) = try await open()
        let viewer = store.viewer, path = root.appendingPathComponent("story.txt").path
        try FileManager.default.setAttributes([.posixPermissions: 0o444], ofItemAtPath: path)
        viewer.answerConflict(0, .theirs, take: true)
        XCTAssertTrue(viewer.isDirty)
        pick("zebra.txt", store, project)
        try await settleMerge(store, project) { viewer.request?.path == "zebra.txt" }
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: path)
        // Another version of theirs in the index, much shorter than the one the lines were taken from.
        try write("line 1\n", to: "short.txt")
        let blob = try git("hash-object", "-w", "short.txt").trimmingCharacters(in: .newlines)
        let ours = try git("rev-parse", ":2:story.txt").trimmingCharacters(in: .newlines)
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["update-index", "--index-info"]
        process.currentDirectoryURL = root
        process.standardInput = pipe
        try process.run()
        pipe.fileHandleForWriting.write(Data("0 \(String(repeating: "0", count: 40))\tstory.txt\n100644 \(ours) 2\tstory.txt\n100644 \(blob) 3\tstory.txt\n".utf8))
        try pipe.fileHandleForWriting.close()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0)
        pick("story.txt", store, project)
        try await settleMerge(store, project) { viewer.request?.path == "story.txt" && viewer.isDirty }
        XCTAssertNil(viewer.threeWay)
        XCTAssertEqual(container.canvas.conflicts.count, 1)
        viewer.saveNow()
        XCTAssertEqual(file, text(resolved(["three of theirs", "and more"], ["<<<<<<< HEAD", "=======", "seventeen of theirs", ">>>>>>> other"])))
    }

    // MARK: The model

    /// Lines replaced by lines, wherever they are and however few are left.
    func testAnEditThatReplacesLines() {
        var seed: UInt64 = 178
        func random(_ n: Int) -> Int {
            seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int(seed >> 33) % n
        }
        for _ in 0..<2000 {
            let lines = (0..<(1 + random(5))).map { _ in ["", "a", "bc"][random(3)] }
            let from = random(lines.count + 1), to = from + random(lines.count - from + 1)
            let new = (0..<random(4)).map { "new \($0)" }
            var wanted = lines
            wanted.replaceSubrange(from..<to, with: new)
            // A text always has a line, also one with nothing in it.
            let isEmpty = lines == [""] && random(2) == 0
            if isEmpty { wanted = new }
            if wanted.isEmpty { wanted = [""] }
            var after = lines
            if let edit = TextEditing.edit(lines, rows: from..<to, to: new[...], isEmpty: isEmpty) {
                TextEditing.replace(&after, from: edit.from, to: edit.to, with: edit.text)
            } else {
                XCTAssertTrue(from == to && new.isEmpty)
            }
            XCTAssertEqual(after, wanted, "\(lines) \(from)..<\(to) \(new)")
        }
    }
}
