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
        suite = "dif-texts-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        window?.close()
        window = nil
        UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite)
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
        try await waitUntil { store.viewer.textTitles == ["Cart.kt", "Order.kt"] && differences(store) == [[1, 1, 1, 1]] }
        // Not the line endings: those are no difference.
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
        XCTAssertEqual(store.viewer.textTitles, ["Order.kt", "Cart.kt"])
        canvas.takeSide(.left)
        canvas.undoTyping()
        XCTAssertEqual(texts(store)[0], "typed")
        XCTAssertEqual(store.viewer.textTitles, [TextComparison.defaultTitle(.left), "Cart.kt"])
        XCTAssertEqual(try Data(contentsOf: old), Data("class Cart\r\nval a = 1\r\n".utf8), "nothing is written")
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
