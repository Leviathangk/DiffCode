import AppKit
import XCTest
@testable import DifKit

/// Compare Text (#135): two texts pasted, typed or dropped in, and what differs between them, in a window without a
/// project. Both sides are edited; the diff follows, away from the main thread.
@MainActor
final class TextComparisonTests: XCTestCase {
    private var folder: URL!
    private var suite = ""
    private var window: NSWindow?

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-texts-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        suite = ownDefaultsName()
    }

    override func tearDown() async throws {
        window?.close()
        window = nil
        try? FileManager.default.removeItem(at: folder)
    }

    /// The window as it opens, with settings of the test's own and a clipboard that is not the user's.
    private func open() throws -> (AppStore, CodeCanvasView) {
        let store = AppStore(comparesTexts: true)
        store.viewer.settings = Settings(defaults: try XCTUnwrap(UserDefaults(suiteName: suite)))
        store.bootstrap()
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 1000, height: 500))
        let window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = container
        self.window = window
        store.viewer.attach(container)
        container.layoutSubtreeIfNeeded()
        container.canvas.flush()
        container.canvas.pasteboard = NSPasteboard(name: NSPasteboard.Name(suite))
        return (store, container.canvas)
    }

    private func paste(_ text: String, on side: Side, _ canvas: CodeCanvasView) {
        canvas.takeSide(side)
        canvas.pasteboard.clearContents()
        canvas.pasteboard.setString(text, forType: .string)
        canvas.paste(nil)
        canvas.flush()
    }

    private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("timed out", file: file, line: line)
    }

    /// Waits for the diff that `change` asks for.
    private func compared(_ store: AppStore, file: StaticString = #filePath, line: UInt = #line, after change: () -> Void) async throws {
        let before = store.viewer.diffRevision
        change()
        try await waitUntil({ store.viewer.diffRevision > before }, file: file, line: line)
    }

    private func texts(_ store: AppStore) -> [String] {
        [Side.left, .right].map { store.viewer.document?.buffer($0).lines.joined(separator: "\n") ?? "nil" }
    }

    /// The differences: where on each side, and how many lines.
    private func differences(_ store: AppStore) -> [[Int]] {
        (store.viewer.document?.hunks ?? []).map { [$0.leftStart, $0.leftCount, $0.rightStart, $0.rightCount] }
    }

    func testTypingOnEitherSideComparesAgain() async throws {
        let (store, canvas) = try open()
        XCTAssertTrue(store.projects.isEmpty && store.viewer.request == nil && !store.isMainWindow)
        XCTAssertEqual(store.viewer.textTitles, [TextComparison.defaultTitle(.left), TextComparison.defaultTitle(.right)])
        XCTAssertEqual(canvas.placeholdersShown, [true, true])
        XCTAssertEqual(canvas.editSide, .left, "ready to paste the first text")
        paste("one\ntwo red apples\nthree", on: .left, canvas)
        XCTAssertEqual(canvas.placeholdersShown, [false, true])
        // Nothing to compare with yet, and so nothing marked.
        try await compared(store) {}
        XCTAssertEqual(differences(store), [])
        XCTAssertNil(store.viewer.document?.note)

        try await compared(store) { paste("one\ntwo green apples\nthree", on: .right, canvas) }
        XCTAssertEqual(differences(store), [[1, 1, 1, 1]])
        let changed = try XCTUnwrap(store.viewer.document?.hunks.first)
        XCTAssertEqual(changed.leftInline.flatMap { $0 }, [4..<7], "the words that differ")
        XCTAssertEqual(changed.rightInline.flatMap { $0 }, [4..<9])
        XCTAssertEqual(store.viewer.hunkCount, 1)

        // The left side is typed into the same way; the differences move along before they are worked out again.
        try await compared(store) {
            canvas.takeSide(.left)
            canvas.placeCaret(line: 0)
            paste("zero\n", on: .left, canvas)
            XCTAssertEqual(texts(store)[0], "zero\none\ntwo red apples\nthree")
            XCTAssertTrue(differences(store).contains([2, 1, 1, 1]), "\(differences(store))")
        }
        XCTAssertEqual(differences(store), [[0, 1, 0, 0], [2, 1, 1, 1]])
        // Each side takes back its own typing.
        try await compared(store) { canvas.undoTyping() }
        XCTAssertEqual(texts(store), ["one\ntwo red apples\nthree", "one\ntwo green apples\nthree"])
        XCTAssertEqual(differences(store), [[1, 1, 1, 1]])
        try await compared(store) { canvas.redoTyping() }
        XCTAssertEqual(differences(store).count, 2)
        // Nothing is kept to be saved or asked about.
        XCTAssertTrue(store.viewer.saveEdits() && store.viewer.unsavedTexts.isEmpty && !store.viewer.isDirty)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: folder.path), [])
    }

    func testAnAnswerAboutTextTypedOverSinceIsLetGo() async throws {
        let (store, canvas) = try open()
        paste("a\nb", on: .left, canvas)
        try await compared(store) { paste("a\nc", on: .right, canvas) }
        // Asked, and typed into before the answer is in: the typing's own question is not due yet.
        let revision = store.viewer.diffRevision
        store.viewer.rediffTexts()
        let asked = store.viewer.diffTask
        canvas.insertText("d", replacementRange: NSRange(location: NSNotFound, length: 0))
        store.viewer.diffTimer?.invalidate()
        await asked?.value
        XCTAssertEqual(store.viewer.diffRevision, revision, "the late answer")
        try await compared(store) { store.viewer.scheduleDiff() }
        XCTAssertEqual(texts(store)[1], "a\ncd")
        XCTAssertEqual(differences(store), [[1, 1, 1, 1]])
    }

    func testTheKeyboardGoesToTheSideClickedAndEachKeepsItsCaret() async throws {
        let (store, canvas) = try open()
        paste("left one\nleft two", on: .left, canvas)
        paste("right one\nright two", on: .right, canvas)
        XCTAssertEqual(canvas.selection?.pane, .right)
        XCTAssertEqual(canvas.editSelection?.head, TextPosition(row: 1, column: 9))
        // ⌃⇥, as a key press.
        let tab = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .control, timestamp: 0,
                                                 windowNumber: window?.windowNumber ?? 0, context: nil, characters: "\t",
                                                 charactersIgnoringModifiers: "\t", isARepeat: false, keyCode: 48))
        XCTAssertFalse(canvas.performKeyEquivalent(with: tab), "not without the keyboard")
        window?.makeFirstResponder(canvas)
        XCTAssertTrue(window?.performKeyEquivalent(with: tab) == true)
        XCTAssertEqual(canvas.editSide, .left)
        XCTAssertEqual(canvas.editSelection?.head, TextPosition(row: 1, column: 8))
        canvas.insertText("!", replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(texts(store), ["left one\nleft two!", "right one\nright two"])
        // A press on the other side.
        let right = canvas.sideRect(.right)
        let at = canvas.convert(CGPoint(x: right.maxX - 20, y: right.minY + 4), to: nil)
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: at, modifierFlags: [], timestamp: 0,
                                                         windowNumber: window?.windowNumber ?? 0, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
            if type == .leftMouseDown { canvas.handleMouseDown(event) } else { canvas.handleMouseUp(event) }
        }
        XCTAssertEqual(canvas.editSide, .right)
        XCTAssertEqual(canvas.editSelection?.head, TextPosition(row: 0, column: 9), "the end of the line pressed beside")
        // Select All, and copying, are the side's.
        canvas.selectAll(nil)
        canvas.copy(nil)
        XCTAssertEqual(canvas.pasteboard.string(forType: .string), "right one\nright two")
        XCTAssertEqual(canvas.textSide(at: CGPoint(x: 10, y: 10)), .left)
        XCTAssertEqual(canvas.textSide(at: CGPoint(x: right.midX, y: 10)), .right)
    }

    func testComposingWithAnInputMethodOnEitherSide() async throws {
        let (store, canvas) = try open()
        let nowhere = NSRange(location: NSNotFound, length: 0)
        for side in [Side.left, .right] {
            canvas.takeSide(side)
            canvas.setMarkedText("ni hao", selectedRange: NSRange(location: 6, length: 0), replacementRange: nowhere)
            XCTAssertTrue(canvas.hasMarkedText())
            canvas.setMarkedText("你好", selectedRange: NSRange(location: 2, length: 0), replacementRange: nowhere)
            // Not compared while it is being composed.
            store.viewer.rediffTexts()
            XCTAssertNil(store.viewer.diffTask, "\(side)")
            canvas.insertText("你好", replacementRange: nowhere)
            XCTAssertFalse(canvas.hasMarkedText())
            XCTAssertEqual(store.viewer.document?.buffer(side).lines, ["你好"])
            store.viewer.diffTimer?.invalidate()
        }
        // Left for the other side half way: what was composed so far stays on its side.
        canvas.setMarkedText("ma", selectedRange: NSRange(location: 2, length: 0), replacementRange: nowhere)
        canvas.takeSide(.left)
        XCTAssertFalse(canvas.hasMarkedText())
        XCTAssertEqual(texts(store), ["你好", "你好ma"])
    }

    func testASideEmptiedHasNothingMarkedAndTheSameTextSaysSo() async throws {
        let (store, canvas) = try open()
        paste("same\ntext", on: .left, canvas)
        try await compared(store) { paste("same\ntext", on: .right, canvas) }
        XCTAssertEqual(differences(store), [])
        let note = try XCTUnwrap(store.viewer.document?.note)
        store.viewer.stepDifference(1)
        XCTAssertEqual(store.toast, note)
        try await compared(store) { paste(" here", on: .right, canvas) }
        XCTAssertEqual(differences(store), [[1, 1, 1, 1]])
        XCTAssertNil(store.viewer.document?.note)
        canvas.selectAll(nil)
        canvas.doCommand(by: #selector(NSResponder.deleteBackward(_:)))
        XCTAssertEqual(texts(store), ["same\ntext", ""])
        XCTAssertEqual(differences(store), [], "at once")
        XCTAssertEqual(canvas.placeholdersShown.count, 2)
        canvas.flush()
        XCTAssertEqual(canvas.placeholdersShown, [false, true])
        // With one side alone, all of it can be found.
        store.viewer.findQuery = "same"
        store.viewer.runFind(reveal: false)
        XCTAssertEqual(store.viewer.findCount, 1)
    }

    func testSwappingAndClearing() async throws {
        let (store, canvas) = try open()
        store.clearTexts()
        XCTAssertNil(store.toast, "nothing to clear")
        XCTAssertFalse(store.viewer.hasTexts)
        paste("one\ntwo", on: .left, canvas)
        try await compared(store) { paste("one\ntwo\nthree", on: .right, canvas) }
        XCTAssertEqual(differences(store), [[2, 0, 2, 1]])
        XCTAssertTrue(store.viewer.hasTexts)
        try await compared(store) {
            store.swapTexts()
            // At once, before the diff is worked out again.
            XCTAssertEqual(texts(store), ["one\ntwo\nthree", "one\ntwo"])
            XCTAssertEqual(differences(store), [[2, 1, 2, 0]])
            XCTAssertEqual(canvas.editSide, .left, "the caret goes with its text")
            XCTAssertEqual(canvas.selection?.pane, .left)
        }
        XCTAssertEqual(differences(store), [[2, 1, 2, 0]])
        XCTAssertEqual(store.viewer.textTitles, [TextComparison.defaultTitle(.left), TextComparison.defaultTitle(.right)])
        // The history went along: this takes back what was pasted on the right.
        canvas.undoTyping()
        XCTAssertEqual(texts(store), ["", "one\ntwo"])
        canvas.redoTyping()

        store.clearTexts()
        XCTAssertEqual(texts(store), ["", ""])
        XCTAssertEqual(canvas.document?.left.maxColumns, 0, "nothing to scroll sideways to")
        XCTAssertEqual(differences(store), [])
        XCTAssertEqual(canvas.editSide, .left)
        XCTAssertFalse(store.viewer.hasTexts)
        // The toast brings both back.
        try await compared(store) { store.toastAction?.handler() }
        XCTAssertEqual(texts(store), ["one\ntwo\nthree", "one\ntwo"])
        XCTAssertEqual(differences(store), [[2, 1, 2, 0]])
    }

    func testADroppedFileFillsASide() async throws {
        func write(_ name: String, _ data: Data) throws -> URL {
            let url = folder.appendingPathComponent(name)
            try data.write(to: url)
            return url
        }
        let old = try write("Cart.kt", Data("class Cart\r\nval a = 1\r\n".utf8))
        let new = try write("Order.kt", Data("class Cart\nval a = 2\n".utf8))
        let picture = try write("logo.png", Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0]))
        let (store, canvas) = try open()
        paste("typed", on: .right, canvas)
        // Two together fill both sides, in their order.
        store.dropTexts([old, new], on: .right)
        // How their lines end is no difference between the lines: the titles tell of it (#174).
        try await waitUntil { store.viewer.textTitles == ["Cart.kt · CRLF", "Order.kt · LF"] && differences(store) == [[1, 1, 1, 1]] }
        XCTAssertEqual(texts(store)[0], "class Cart\nval a = 1\n")
        XCTAssertFalse(store.viewer.document?.right.spans(at: 0).isEmpty ?? true, "coloured as its name says")
        // Typed on, it stays coloured.
        canvas.takeSide(.right)
        canvas.placeCaret(line: 0)
        canvas.insertText("open ", replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertGreaterThan(store.viewer.document?.right.spans(at: 0).count ?? 0, 1)
        canvas.undoTyping()
        // Something that is no text says so, and leaves the side as it was.
        store.dropTexts([picture], on: .left)
        try await waitUntil { store.toast != nil }
        XCTAssertEqual(texts(store)[0], "class Cart\nval a = 1\n")
        // Swapped, the names go along; taken back, the side has its usual title.
        store.swapTexts()
        XCTAssertEqual(store.viewer.textTitles, ["Order.kt · LF", "Cart.kt · CRLF"])
        canvas.takeSide(.left)
        canvas.undoTyping()
        XCTAssertEqual(texts(store)[0], "typed")
        XCTAssertEqual(store.viewer.textTitles, [TextComparison.defaultTitle(.left), "Cart.kt"])
        XCTAssertEqual(try Data(contentsOf: old), Data("class Cart\r\nval a = 1\r\n".utf8), "nothing is written")
    }

    private func write(_ name: String, _ text: String) throws -> URL {
        let url = folder.appendingPathComponent(name)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
        return url
    }

    /// Two files (#174): the settings of two projects, say, whose names are the same.
    func testTwoFilesAreShownFromTheirFirstDifference() async throws {
        func lines(_ port: Int) -> String { (0..<60).map { $0 == 45 ? "port: \(port)\n" : "key\($0): \($0)\n" }.joined() }
        let old = try write("harbor/config/app.yml", lines(8080)), new = try write("lantern/config/app.yml", lines(9090))
        let (store, canvas) = try open()
        store.compareFiles(old, new)
        try await waitUntil { store.viewer.focusedHunk == 0 }
        XCTAssertEqual(store.viewer.textTitles, ["harbor/config/app.yml", "lantern/config/app.yml"])
        XCTAssertTrue(store.viewer.comparesFiles)
        XCTAssertEqual(differences(store), [[45, 1, 45, 1]])
        XCTAssertGreaterThan(canvas.scrollOrigin.y, 0, "the change is in sight")
        // Changed here, the side says that nothing of it is saved; taken back, it does not.
        paste("# note\n", on: .right, canvas)
        XCTAssertTrue(store.viewer.textTitles[1].hasPrefix("lantern/config/app.yml · "), store.viewer.textTitles[1])
        XCTAssertEqual(store.viewer.comparedFiles, ["harbor/config/app.yml", "lantern/config/app.yml"], "what the window goes by")
        canvas.undoTyping()
        XCTAssertEqual(store.viewer.textTitles[1], "lantern/config/app.yml")
        XCTAssertEqual(try String(contentsOf: new, encoding: .utf8), lines(9090), "nothing is written")
        store.swapTexts()
        XCTAssertEqual(store.viewer.textTitles, ["lantern/config/app.yml", "harbor/config/app.yml"])
    }

    /// Read before the window has a canvas to put them in, they are not lost.
    func testFilesReadBeforeTheWindowIsBuiltWait() async throws {
        let old = try write("old.yml", "a: 1\n"), new = try write("new.yml", "a: 2\n")
        let store = AppStore(comparesTexts: true)
        store.viewer.settings = Settings(defaults: try XCTUnwrap(UserDefaults(suiteName: suite)))
        store.bootstrap()
        store.readTexts([(old, .left), (new, .right)])
        try await waitUntil { store.viewer.texts?.waiting.count == 2 }
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 1000, height: 500))
        store.viewer.attach(container)
        XCTAssertEqual(texts(store), ["a: 1\n", "a: 2\n"])
        try await waitUntil { differences(store) == [[0, 1, 0, 1]] }
        XCTAssertEqual(container.canvas.editSide, .left)
    }

    /// Edited in an editor beside the window, a file is read again on the way back.
    func testAFileWrittenMeanwhileIsReadAgain() async throws {
        let old = try write("old.yml", "a: 1\nb: 2\n"), new = try write("new.yml", "a: 1\nb: 3\n")
        let (store, canvas) = try open()
        store.readTexts([(old, .left), (new, .right)])
        try await waitUntil { differences(store) == [[1, 1, 1, 1]] }
        canvas.takeSide(.left)
        canvas.placeCaret(line: 1, column: 2)
        // Nothing was written: nothing is read.
        let revision = store.viewer.diffRevision
        store.readWrittenTexts()
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(store.viewer.diffRevision, revision)

        _ = try write("new.yml", "a: 1\nb: 2\nc: 30\n")
        store.readWrittenTexts()
        try await waitUntil { differences(store) == [[2, 0, 2, 1]] }
        XCTAssertEqual(texts(store)[1], "a: 1\nb: 2\nc: 30\n")
        XCTAssertEqual(store.viewer.textTitles, ["old.yml", "new.yml"], "as it is on disk")
        XCTAssertEqual(canvas.editSide, .left)
        XCTAssertEqual(canvas.editSelection?.head, TextPosition(row: 1, column: 2), "the caret stays")

        // Changed here, it stays as it was made; the other side still follows its file.
        paste("# mine\n", on: .right, canvas)
        let mine = texts(store)[1]
        _ = try write("new.yml", "written over")
        _ = try write("old.yml", "a: 100\n")
        store.readWrittenTexts()
        try await waitUntil { texts(store)[0] == "a: 100\n" }
        XCTAssertEqual(texts(store)[1], mine)
        // Gone, the last text of it stays.
        try FileManager.default.removeItem(at: old)
        store.readWrittenTexts()
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(texts(store)[0], "a: 100\n")
        XCTAssertNil(store.toast)
    }

    func testFilesThatOnlyEndTheirLinesOtherwiseSaySo() async throws {
        let unix = try write("unix.txt", "one\ntwo\n"), dos = try write("dos.txt", "one\r\ntwo\r\n"), empty = try write("empty.txt", "")
        let (store, canvas) = try open()
        store.readTexts([(unix, .left), (dos, .right)])
        try await waitUntil { store.viewer.document?.note != nil }
        XCTAssertEqual(store.viewer.document?.note, DiffLoader.onlyBytesDiffer)
        XCTAssertEqual(store.viewer.textTitles, ["unix.txt · LF", "dos.txt · CRLF"])
        XCTAssertEqual(differences(store), [])
        // An empty file is a file: what the other has is all new, and it goes by its name.
        store.readTexts([(empty, .left), (unix, .right)])
        try await waitUntil { differences(store) == [[0, 0, 0, 2]] }
        XCTAssertEqual(store.viewer.textTitles, ["empty.txt", "unix.txt"])
        XCTAssertNil(store.viewer.document?.note)
        // Taken back, the side is a text again.
        canvas.takeSide(.left)
        for _ in 0..<2 { canvas.undoTyping() }
        XCTAssertFalse(store.viewer.comparesFiles)
        XCTAssertEqual(store.viewer.textTitles, [TextComparison.defaultTitle(.left), "unix.txt"])
    }

    func testFilesOfTheSameNameAreToldApartByTheirFolders() {
        func titles(_ left: String, _ right: String) -> [String?] {
            TextComparison.titles([URL(fileURLWithPath: left), URL(fileURLWithPath: right)])
        }
        XCTAssertEqual(titles("/work/a.yml", "/other/b.yml"), ["a.yml", "b.yml"])
        XCTAssertEqual(titles("/work/harbor/config/app.yml", "/work/lantern/config/app.yml"), ["harbor/config/app.yml", "lantern/config/app.yml"])
        // One in a folder beside the other: the folder both are in is named as well.
        XCTAssertEqual(titles("/work/app.yml", "/work/test/app.yml"), ["work/app.yml", "work/test/app.yml"])
        XCTAssertEqual(titles("/work/app.yml", "/work/app.yml"), ["app.yml", "app.yml"], "the same file")
        XCTAssertEqual(TextComparison.titles([nil, URL(fileURLWithPath: "/work/app.yml")]), [nil, "app.yml"])
    }

    /// Two rows picked in the file tree: two files, or two folders, that are there and on this computer.
    func testTwoRowsOfTheTreeAreCompared() throws {
        let store = AppStore()
        let here = Project(url: folder.appendingPathComponent("shop"))
        let there = Project(url: try XCTUnwrap(URL(string: "ssh://build@example.com/srv/shop")))
        func row(_ path: String, directory: Bool = false, _ kind: FileChange.Kind? = nil) -> TreeRow {
            TreeRow(id: path, path: path, name: path, depth: 0, isDirectory: directory, change: kind.map { FileChange(path: path, oldPath: nil, kind: $0) })
        }
        let one = row("one.yml"), two = row("two.yml", .modified), gone = row("gone.yml", .deleted)
        let dev = row("dev", directory: true), prod = row("prod", directory: true)
        XCTAssertEqual(store.compareItem(for: [one, two], in: here)?.title, L("Compare These Two Files", "比较这两个文件"))
        XCTAssertEqual(store.compareItem(for: [dev, prod], in: here)?.title, L("Compare These Two Folders", "比较这两个文件夹"))
        for rows in [[dev, one], [gone, one], [one], [one, two, gone]] { XCTAssertNil(store.compareItem(for: rows, in: here)) }
        XCTAssertEqual(store.compareItem(for: [one, two], in: there)?.title, L("Compare These Two Files", "比较这两个文件"), "a server's files too (#197)")
        XCTAssertNil(store.compareItem(for: [dev, prod], in: there), "folders are read from this computer's disk")
    }

    func testAFileThatIsNoTextIsRefused() throws {
        func reason(_ url: URL) -> String? {
            if case .failure(let refusal) = TextComparison.read(url) { return refusal.reason }
            return nil
        }
        XCTAssertNotNil(reason(folder), "a folder")
        XCTAssertNotNil(reason(folder.appendingPathComponent("gone.txt")))
        let big = folder.appendingPathComponent("big.txt"), fine = folder.appendingPathComponent("fine.txt")
        try Data(repeating: 0x61, count: TextEditing.maxEditableBytes + 1).write(to: big)
        XCTAssertTrue(reason(big)?.contains("4 MB") == true)
        try Data("fine\n".utf8).write(to: fine)
        XCTAssertNil(reason(fine))
    }

    func testWhitespaceAndGoingRoundTheDifferences() async throws {
        let (store, canvas) = try open()
        paste("a  b\nsame\nold\nsame\nlast 1", on: .left, canvas)
        try await compared(store) { paste("a b\nsame\nnew\nsame\nlast 2", on: .right, canvas) }
        XCTAssertEqual(differences(store).count, 3)
        // The first press goes to the first one, though it is on the first line and the caret at the end.
        store.viewer.stepDifference(1)
        XCTAssertEqual(store.viewer.focusedHunk, 0)
        XCTAssertEqual(canvas.editSelection?.head.row, 0)
        try await compared(store) { store.viewer.toggleWhitespace() }
        XCTAssertEqual(differences(store), [[2, 1, 2, 1], [4, 1, 4, 1]])
        store.viewer.focus(hunk: 1, animated: false)
        store.viewer.stepDifference(1)
        XCTAssertEqual(store.viewer.focusedHunk, 1, "the first press only says so")
        XCTAssertNotNil(store.toast)
        store.viewer.stepDifference(1)
        XCTAssertEqual(store.viewer.focusedHunk, 0)
        store.viewer.stepDifference(-1)
        store.viewer.stepDifference(-1)
        XCTAssertEqual(store.viewer.focusedHunk, 1)
    }

    /// Wrapped lines, folded ones and the caret are the edited side's own.
    func testTheLeftSideWrapsAndFoldsAsItIsTypedIn() async throws {
        let (store, canvas) = try open()
        let lines = (1...60).map { "line \($0)" }
        paste(lines.joined(separator: "\n"), on: .left, canvas)
        try await compared(store) { paste((["the first"] + lines[1..<59] + ["the last"]).joined(separator: "\n"), on: .right, canvas) }
        canvas.wrapsLines = true
        canvas.foldsUnchanged = true
        canvas.flush()
        canvas.takeSide(.left)
        canvas.placeCaret(line: 59)
        try await compared(store) {
            canvas.insertText(String(repeating: "long words ", count: 30), replacementRange: NSRange(location: NSNotFound, length: 0))
        }
        canvas.flush()
        XCTAssertEqual(differences(store), [[0, 1, 0, 1], [59, 1, 59, 1]])
        // Up from the change, over the lines that are folded away.
        canvas.placeCaret(line: 59)
        for _ in 0..<5 { canvas.doCommand(by: #selector(NSResponder.moveUp(_:))) }
        XCTAssertEqual(canvas.editSelection?.head.row, 2)
        XCTAssertEqual(canvas.editSide, .left)
        canvas.placeCaret(line: 0)
        paste("top\n", on: .left, canvas)
        XCTAssertEqual(store.viewer.document?.left.lines.count, 61)
        XCTAssertEqual(store.viewer.document?.right.lines.count, 60)
    }

    func testTheCommandOpensAWindowAndTheWindowHasItsOwn() throws {
        let main = AppStore()
        let command = try XCTUnwrap(main.defaultCommands.first { $0.id == "file.compareText" })
        XCTAssertEqual(command.shortcut, "⌥⌘N")
        XCTAssertEqual(command.group, .file)
        XCTAssertEqual(main.defaultCommands.filter { $0.matches(key: "n", modifiers: [.command, .option]) }.count, 1, "nobody else's key")
        XCTAssertNil(Keymap.refusal(key: "n", modifiers: [.command, .option]))
        // Changed like any other (#74).
        XCTAssertEqual(Keymap.apply(["file.compareText": "F9"], to: main.defaultCommands).first { $0.id == "file.compareText" }?.shortcut, "F9")

        let store = AppStore(comparesTexts: true)
        let known = Set(store.defaultCommands.map(\.id))
        XCTAssertEqual(AppStore.textComparisonCommands.subtracting(known), [])
        XCTAssertTrue(store.offers("nav.nextDiff") && !store.offers("git.commit"))
        XCTAssertEqual(Set(store.offeredCommands.map(\.id)), AppStore.textComparisonCommands)
        XCTAssertTrue(main.offers("git.commit") && main.isMainWindow && !store.isMainWindow)
        // Files are not looked for, and the lists' keys do nothing.
        store.showQuickOpen(.all)
        XCTAssertNil(store.popup)
        store.showQuickOpen(.actions)
        XCTAssertEqual(store.popup, .quickOpen)
        XCTAssertEqual(store.quickOpen.items.count, AppStore.textComparisonCommands.count)
    }
}
