import AppKit
import XCTest
@testable import DifKit

/// The three panes themselves (#178): how they share the room, scroll together, and what a press in each of them does. The
/// same cases as in `canvas/three_panes.rs`.
@MainActor final class ThreePaneCanvasTests: XCTestCase {
    private final class Recorder: CodeCanvasDelegate {
        struct Answer: Equatable { var conflict: Int, side: ConflictSide, take: Bool }
        var answers: [Answer] = []
        var moves = 0
        func canvas(_ canvas: CodeCanvasView, answerConflict index: Int, side: ConflictSide, take: Bool) { answers.append(Answer(conflict: index, side: side, take: take)) }
        func canvas(_ canvas: CodeCanvasView, didMoveDividerTo fraction: CGFloat?) { moves += 1 }
        func canvasDidRequestRun(_ canvas: CodeCanvasView) {}
        func canvasDidRequestExit(_ canvas: CodeCanvasView) {}
        func canvasContextMenu(_ canvas: CodeCanvasView) -> NSMenu? { nil }
        func canvasDidMagnify(_ canvas: CodeCanvasView, by delta: CGFloat) {}
        func canvas(_ canvas: CodeCanvasView, revertHunk index: Int) {}
        func canvas(_ canvas: CodeCanvasView, resolveConflict index: Int, choice: ConflictChoice) {}
        func canvas(_ canvas: CodeCanvasView, toggleCommitHunk index: Int) {}
        func canvasDidEdit(_ canvas: CodeCanvasView) {}
        func canvasDidDropComposition(_ canvas: CodeCanvasView) {}
        func canvas(_ canvas: CodeCanvasView, hoverAnnotation entry: LineAnnotations.Entry?, anchor: CGPoint) {}
        func canvas(_ canvas: CodeCanvasView, openAnnotation entry: LineAnnotations.Entry) {}
    }

    /// Two conflicts, the first with more lines on the right, the second with none on the left, in a window never shown.
    @MainActor private final class Harness {
        let window: NSWindow
        let container: CodeScrollContainer
        let recorder = Recorder()
        let document: DiffDocument
        /// The conflicts as they were at first.
        let opened: ThreeWayMerge
        var canvas: CodeCanvasView { container.canvas }
        var incoming: CodeCanvasView { container.incoming! }
        /// What the three share.
        var room: CGFloat { container.bounds.width - canvas.rulerWidth - 2 * canvas.connectorWidth }
        /// How wide the panes are, from left to right.
        var widths: [CGFloat] {
            let strips = container.strips
            return [strips[0].minX, strips[1].minX - strips[0].maxX, container.bounds.width - canvas.rulerWidth - strips[1].maxX]
        }

        init(width: CGFloat = 1002, editable: Bool = true) async throws {
            container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: width, height: 500))
            window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
            window.isReleasedWhenClosed = false
            window.contentView = container
            container.layoutSubtreeIfNeeded()
            container.canvas.delegate = recorder
            let base = (0..<60).map { "line \($0)" }
            var ours = base, theirs = base
            ours.removeSubrange(20..<21)
            ours[4] = "four of ours"
            theirs[20] = "twenty of theirs"
            theirs.replaceSubrange(4..<5, with: ["four of theirs", "four and a third", "four and two thirds"])
            let versions = ThreeWayMerge.Versions(base: base, ours: ours, theirs: theirs)
            var file = base
            file.replaceSubrange(20..<21, with: ["<<<<<<< HEAD", "=======", "twenty of theirs", ">>>>>>> other"])
            file.replaceSubrange(4..<5, with: ["<<<<<<< HEAD", "four of ours", "=======", "four of theirs", "four and a third", "four and two thirds", ">>>>>>> other"])
            let read = await ThreeWayMerge.open(file, crlf: nil, versions: versions, compare: ThreeWayText.compare)
            let opened = try XCTUnwrap(read)
            document = DiffDocument(left: TextBuffer(lines: ours), right: TextBuffer(lines: opened.lines), hunks: [], language: .detect(path: "a.txt"))
            self.opened = opened.merge
            let threeWay = ThreeWayText(versions: versions, incoming: DiffDocument(left: document.right, right: TextBuffer(lines: theirs), hunks: [], language: .detect(path: "a.txt")),
                                        merge: opened.merge, names: ("HEAD", "other"))
            let compared = await ThreeWayText.changes(versions, result: opened.lines, merge: opened.merge)
            document.threeWay = threeWay
            document.editing = EditInfo()
            threeWay.place(try XCTUnwrap(compared), in: document)
            container.show(document, mode: .sideBySide, preserveScroll: false)
            if editable { canvas.editor = EditorSession(document: document, root: URL(fileURLWithPath: "/"), path: "a.txt", ignoreWhitespace: false) }
            flush()
        }

        func flush() {
            canvas.flush()
            container.incoming?.flush()
        }

        /// The mouse at a point of the container, as the view that takes the events passes it on.
        func mouse(_ type: NSEvent.EventType, _ point: CGPoint, clicks: Int = 1, on canvas: CodeCanvasView) {
            let event = NSEvent.mouseEvent(with: type, location: container.convert(point, to: nil), modifierFlags: [], timestamp: 0,
                                           windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: clicks, pressure: 1)!
            switch type {
            case .leftMouseDown: canvas.handleMouseDown(event)
            case .leftMouseDragged: canvas.handleMouseDragged(event)
            case .leftMouseUp: canvas.handleMouseUp(event)
            default: canvas.handleMouseMoved(event)
            }
        }

        func drag(from: CGPoint, to: CGPoint, clicks: Int = 1) {
            let canvas = container.canvas(at: container.convert(from, to: nil))
            mouse(.leftMouseDown, from, clicks: clicks, on: canvas)
            mouse(.leftMouseDragged, to, on: canvas)
            mouse(.leftMouseUp, to, clicks: clicks, on: canvas)
        }

        /// Where a button is, in the container.
        func button(_ conflict: Int, _ side: ConflictSide, takes: Bool) -> CGPoint? {
            let canvas = side == .ours ? canvas : incoming
            return canvas.mergeButtonRect(conflict, takes: takes).map { CGPoint(x: $0.midX + canvas.frame.minX, y: $0.midY) }
        }

        deinit { MainActor.assumeIsolated { window.close() } }
    }

    func testThePanesShareTheRoomEvenly() async throws {
        let h = try await Harness()
        for width in h.widths { XCTAssertEqual(width, h.room / 3, accuracy: 1) }
        XCTAssertEqual(h.canvas.frame.maxX, h.incoming.frame.minX, "side by side, over no part of each other")
        XCTAssertEqual(h.incoming.frame.maxX, h.container.bounds.width)
        // Wide or narrow, they keep to it.
        for width in [1500.0, 700, 300] as [CGFloat] {
            h.container.setFrameSize(NSSize(width: width, height: 500))
            h.container.layoutSubtreeIfNeeded()
            for pane in h.widths { XCTAssertEqual(pane, h.room / 3, accuracy: 1, "\(width)") }
        }
        h.container.show(nil, mode: .sideBySide, preserveScroll: false)
        XCTAssertNil(h.container.incoming)
        XCTAssertEqual(h.canvas.frame, h.container.bounds)
    }

    func testDraggingALineBetweenThem() async throws {
        let h = try await Harness()
        var placed: [CGFloat?] = [], incoming: [CGFloat?] = []
        h.container.onDividerPlaced = { placed.append($0) }
        h.container.onIncomingPlaced = { incoming.append($0) }
        let even = h.widths, strips = h.container.strips
        h.drag(from: CGPoint(x: strips[0].midX, y: 300), to: CGPoint(x: strips[0].midX + 60, y: 300))
        XCTAssertEqual(h.widths[0], even[0] + 60, accuracy: 1)
        XCTAssertEqual(h.widths[1], even[1] - 60, accuracy: 1)
        XCTAssertEqual(h.widths[2], even[2], accuracy: 1, "the one beyond the result stays as it is")
        h.drag(from: CGPoint(x: strips[1].midX, y: 300), to: CGPoint(x: strips[1].midX + 50, y: 300))
        XCTAssertEqual(h.widths[0], even[0] + 60, accuracy: 1)
        XCTAssertEqual(h.widths[1], even[1] - 10, accuracy: 1)
        XCTAssertEqual(h.widths[2], even[2] - 50, accuracy: 1)
        // The titles above them follow.
        XCTAssertEqual(placed.last ?? nil, h.container.strips[0].minX)
        XCTAssertEqual(incoming.last ?? nil, h.container.strips[1].minX)
        // As far as it goes, each keeps its line numbers and some text.
        for (strip, x) in [(0, -500), (0, 5000), (1, -500), (1, 5000)] as [(Int, CGFloat)] {
            h.drag(from: CGPoint(x: h.container.strips[strip].midX, y: 300), to: CGPoint(x: x, y: 300))
            for width in h.widths { XCTAssertGreaterThan(width, 100, "\(strip) \(x)") }
            XCTAssertEqual(h.widths.reduce(0, +), h.room, accuracy: 1)
        }
        // In less room, too.
        h.container.setFrameSize(NSSize(width: 600, height: 500))
        h.container.layoutSubtreeIfNeeded()
        for width in h.widths { XCTAssertGreaterThan(width, 100) }
        XCTAssertEqual(h.widths.reduce(0, +), h.room, accuracy: 1)
        h.drag(from: CGPoint(x: h.container.strips[1].midX, y: 300), to: CGPoint(x: h.container.strips[1].midX, y: 300), clicks: 2)
        for width in h.widths { XCTAssertEqual(width, h.room / 3, accuracy: 1, "a double click evens them out") }
        XCTAssertEqual(h.recorder.moves, 0, "the line two sides have is another one")
        XCTAssertNil(h.canvas.selection)
    }

    func testTheButtonsBesideAConflict() async throws {
        let h = try await Harness()
        let strips = h.container.strips
        // Each on its strip; the one that takes the lines is next to the result.
        for conflict in 0..<2 {
            let left = try [false, true].map { try XCTUnwrap(h.button(conflict, .ours, takes: $0)) }
            let right = try [true, false].map { try XCTUnwrap(h.button(conflict, .theirs, takes: $0)) }
            XCTAssertLessThan(left[0].x, left[1].x)
            XCTAssertLessThan(right[0].x, right[1].x)
            for point in left { XCTAssertTrue(strips[0].contains(point), "\(conflict) \(strips[0]) \(point)") }
            for point in right { XCTAssertTrue(strips[1].contains(point), "\(conflict) \(strips[1]) \(point)") }
        }
        for (conflict, side, takes) in [(0, .ours, true), (1, .theirs, false), (0, .theirs, true), (1, .ours, false)] as [(Int, ConflictSide, Bool)] {
            h.recorder.answers = []
            let point = try XCTUnwrap(h.button(conflict, side, takes: takes))
            h.drag(from: point, to: point)
            XCTAssertEqual(h.recorder.answers, [.init(conflict: conflict, side: side, take: takes)])
        }
        // Each says what it does.
        func hint(_ side: ConflictSide, takes: Bool) throws -> String {
            h.container.view(h.container, stringForToolTip: 0, point: try XCTUnwrap(h.button(0, side, takes: takes)), userData: nil)
        }
        h.container.placeHints()
        XCTAssertEqual([try hint(.ours, takes: true), try hint(.theirs, takes: false)], [L("Take these lines", "采用这一侧的内容"), L("Leave these lines out", "不要这一侧的内容")])
        XCTAssertEqual(h.container.view(h.container, stringForToolTip: 0, point: CGPoint(x: 5, y: 5), userData: nil), "")
        // Let go elsewhere it does nothing, and it drags no line.
        h.recorder.answers = []
        let point = try XCTUnwrap(h.button(0, .theirs, takes: true)), widths = h.widths
        h.drag(from: point, to: CGPoint(x: point.x - 100, y: point.y + 80))
        XCTAssertEqual(h.recorder.answers, [])
        XCTAssertEqual(h.widths, widths)
        XCTAssertNil(h.incoming.selection)

        // Once a side is in the result, or out of it, its buttons are gone.
        let threeWay = try XCTUnwrap(h.document.threeWay)
        var merge = threeWay.merge
        merge.take(0, .ours, count: 1)
        threeWay.restore(merge, in: h.document)
        h.canvas.mergeChanged()
        h.flush()
        XCTAssertEqual(try hint(.theirs, takes: true), L("Add these lines below the other side’s", "加到另一侧内容的下面"))
        merge = h.opened
        merge.drop(0, .ours)
        merge.drop(1, .theirs)
        threeWay.restore(merge, in: h.document)
        h.canvas.mergeChanged()
        h.flush()
        XCTAssertNil(h.button(0, .ours, takes: true))
        XCTAssertNil(h.button(0, .ours, takes: false))
        XCTAssertNotNil(h.button(0, .theirs, takes: true))
        XCTAssertNotNil(h.button(1, .ours, takes: true))
        XCTAssertNil(h.button(1, .theirs, takes: true))
    }

    /// They stay in sight for as long as their end of the ribbon does.
    func testTheButtonsStayInSight() async throws {
        let h = try await Harness()
        let line = h.canvas.codeFont.lineHeight
        // The right side of the first conflict has three lines, 4 to 6: the second of them at the top.
        h.container.scroll(toY: 5 * line, animated: false)
        h.flush()
        let button = try XCTUnwrap(h.button(0, .theirs, takes: false))
        XCTAssertGreaterThan(button.y, 0)
        XCTAssertLessThan(button.y, 2 * line)
        h.container.scroll(toY: 12 * line, animated: false)
        h.flush()
        XCTAssertNil(h.button(0, .theirs, takes: false))
        XCTAssertNotNil(h.button(1, .theirs, takes: false))
    }

    func testNoButtonsInAResultThatCannotBeTypedIn() async throws {
        let h = try await Harness(editable: false)
        XCTAssertNil(h.button(0, .ours, takes: true))
        XCTAssertNil(h.button(0, .theirs, takes: true))
    }

    /// What is typed goes into the result, unless text of the incoming version was clicked last.
    func testTheKeyboardStaysWithTheResult() async throws {
        let h = try await Harness()
        func press(_ point: CGPoint, to: CGPoint? = nil) { h.drag(from: point, to: to ?? point) }
        let second = CGPoint(x: h.container.strips[1].midX, y: 300), text = CGPoint(x: h.container.strips[1].maxX + 70, y: 300)
        for side in [ConflictSide.ours, .theirs] {
            h.window.makeFirstResponder(nil)
            press(try XCTUnwrap(h.button(0, side, takes: true)))
            XCTAssertTrue(h.window.firstResponder === h.canvas, "\(side)")
        }
        h.window.makeFirstResponder(nil)
        press(second, to: CGPoint(x: second.x + 20, y: 300))
        XCTAssertTrue(h.window.firstResponder === h.canvas, "a line dragged")
        // In the incoming version until something is done to the result.
        press(text)
        XCTAssertTrue(h.window.firstResponder === h.incoming)
        press(try XCTUnwrap(h.button(0, .theirs, takes: true)))
        XCTAssertTrue(h.window.firstResponder === h.incoming)
        // With text selected there, also when the keyboard was somewhere else in the window meanwhile.
        press(text, to: CGPoint(x: text.x + 60, y: 300))
        h.window.makeFirstResponder(nil)
        let moved = CGPoint(x: h.container.strips[1].midX, y: 300)
        press(moved, to: CGPoint(x: moved.x - 20, y: 300))
        XCTAssertTrue(h.window.firstResponder === h.incoming && h.container.activeCanvas === h.incoming)
        h.canvas.setCaret(TextPosition(row: 4, column: 0))
        XCTAssertTrue(h.window.firstResponder === h.canvas)
        // A press on a button ends a composition, too.
        h.canvas.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertNotNil(h.canvas.editor?.marked)
        press(try XCTUnwrap(h.button(1, .theirs, takes: true)))
        XCTAssertNil(h.canvas.editor?.marked)
        XCTAssertEqual(h.document.right.lines[4], "niline 4")
    }

    /// The incoming version is a canvas of its own; to the user it is a pane like the others.
    func testSelectingInEachPane() async throws {
        let h = try await Harness()
        let line = h.canvas.codeFont.lineHeight, strips = h.container.strips
        func y(_ row: Int) -> CGFloat { (CGFloat(row) + 0.5) * line }
        func select(_ row: Int, from x: CGFloat) {
            h.drag(from: CGPoint(x: x, y: y(row)), to: CGPoint(x: x + 60, y: y(row)))
        }
        select(1, from: strips[1].maxX + 70)
        XCTAssertTrue(h.window.firstResponder === h.incoming)
        XCTAssertTrue(h.container.activeCanvas === h.incoming)
        let selected = try XCTUnwrap(h.incoming.selectedText())
        XCTAssertTrue("line 1".hasSuffix(selected) || "line 1".hasPrefix(selected), selected)
        select(2, from: 12)
        XCTAssertTrue(h.container.activeCanvas === h.canvas)
        XCTAssertEqual(h.canvas.selection?.pane, .left)
        XCTAssertNil(h.incoming.selection, "one pane has something selected")
        select(1, from: strips[1].maxX + 70)
        XCTAssertNil(h.canvas.selection)
        // The caret stays in the result, whatever is selected beside it.
        h.canvas.placeCaret(line: 9, column: 2)
        select(1, from: strips[1].maxX + 70)
        XCTAssertEqual(h.canvas.editSelection?.head, TextPosition(row: 9, column: 2))
        // Of a selection there, that is all that is left.
        select(8, from: strips[0].maxX + 70)
        XCTAssertNotNil(h.canvas.selectedText())
        let caret = try XCTUnwrap(h.canvas.editSelection?.head)
        select(1, from: strips[1].maxX + 70)
        XCTAssertNil(h.canvas.selectedText())
        XCTAssertEqual(h.canvas.editSelection?.head, caret)
        // Away with the pane goes its keyboard.
        h.document.threeWay = nil
        h.container.show(h.document, mode: .sideBySide, preserveScroll: true)
        XCTAssertTrue(h.window.firstResponder === h.canvas)
    }

    /// The same row of the result is beside the same place on either side, wherever they are scrolled to; and sideways they
    /// move together.
    func testTheyScrollTogether() async throws {
        let h = try await Harness(width: 500)
        let threeWay = try XCTUnwrap(h.document.threeWay), line = h.canvas.codeFont.lineHeight
        XCTAssertEqual(h.document.virtualLineCount, threeWay.incoming.virtualLineCount)
        for y in stride(from: 0, through: 30 * line, by: 7) {
            h.container.scroll(toY: y, animated: false)
            XCTAssertEqual(h.canvas.scrollOrigin, h.incoming.scrollOrigin)
            let row = Double(y / line)
            XCTAssertEqual(h.document.panePositions(forVirtual: row).right, threeWay.incoming.panePositions(forVirtual: row).left, accuracy: 0.0001)
        }
        XCTAssertGreaterThan(h.container.sidewaysRoom, 0)
        h.container.scroll(toX: 40)
        XCTAssertEqual([h.canvas.scrollOrigin.x, h.incoming.scrollOrigin.x], [40, 40])
        // Dragged out of one of them at the bottom, a selection takes all along.
        let y = h.canvas.scrollOrigin.y
        h.drag(from: CGPoint(x: h.container.strips[1].maxX + 60, y: 300), to: CGPoint(x: h.container.strips[1].maxX + 60, y: 530))
        XCTAssertGreaterThan(h.canvas.scrollOrigin.y, y)
        XCTAssertEqual(h.canvas.scrollOrigin, h.incoming.scrollOrigin)
        XCTAssertNotNil(h.incoming.selection)
    }

    /// What is typed in the result shows on both sides at once, before git has compared them again.
    func testTypingMovesBothSidesAlong() async throws {
        let h = try await Harness()
        let threeWay = try XCTUnwrap(h.document.threeWay)
        h.canvas.placeCaret(line: 0)
        h.canvas.insertText("one\ntwo\n", replacementRange: NSRange(location: NSNotFound, length: 0))
        h.flush()
        XCTAssertEqual(threeWay.incoming.left.lines.prefix(3), ["one", "two", "line 0"])
        XCTAssertEqual(threeWay.merge.conflicts.map(\.rows), [6..<7, 22..<23])
        for (document, side) in [(h.document, Side.right), (threeWay.incoming, .left)] {
            XCTAssertEqual(document.segments.last.map { side == .right ? $0.rightStart + $0.rightCount : $0.leftStart + $0.leftCount }, 62)
        }
        XCTAssertNotNil(h.button(0, .ours, takes: true))
        XCTAssertNotNil(h.button(0, .theirs, takes: true))
    }

    /// Settings of the two-sided view leave it alone, and are there again after it.
    func testNoFoldsNoWrappingNoMinimap() async throws {
        let h = try await Harness()
        h.canvas.wrapsLines = true
        h.canvas.foldsUnchanged = true
        h.canvas.showsMinimap = true
        h.canvas.setMode(.unified)
        XCTAssertEqual([h.canvas.wrapsLines, h.canvas.foldsUnchanged, h.canvas.showsMinimap], [false, false, false])
        XCTAssertEqual(h.canvas.mode, .sideBySide)
        XCTAssertEqual(h.canvas.rowCount, h.document.virtualLineCount)
        let threeWay = h.document.threeWay
        h.document.threeWay = nil
        h.container.show(h.document, mode: .unified, preserveScroll: false)
        XCTAssertEqual([h.canvas.wrapsLines, h.canvas.foldsUnchanged, h.canvas.showsMinimap], [true, true, true])
        XCTAssertEqual(h.canvas.mode, .unified)
        h.document.threeWay = threeWay
        h.container.show(h.document, mode: .unified, preserveScroll: false)
        XCTAssertFalse(h.canvas.wrapsLines)
        XCTAssertEqual(h.canvas.mode, .sideBySide)
    }
}
