import AppKit
import XCTest
@testable import DifKit

/// The line between the sides of the side-by-side view (#31): the strip with the connectors drags it, a double click
/// puts it back in the middle, and the owner hears of both to keep it.
final class CanvasDividerTests: XCTestCase {
    private final class Recorder: CodeCanvasDelegate {
        var moves: [CGFloat?] = []
        func canvasDidRequestExit(_ canvas: CodeCanvasView) {}
        func canvasDidRequestRun(_ canvas: CodeCanvasView) {}
        func canvasContextMenu(_ canvas: CodeCanvasView) -> NSMenu? { nil }
        func canvasDidMagnify(_ canvas: CodeCanvasView, by delta: CGFloat) {}
        func canvas(_ canvas: CodeCanvasView, revertHunk index: Int) {}
        func canvas(_ canvas: CodeCanvasView, resolveConflict index: Int, choice: ConflictChoice) {}
        func canvas(_ canvas: CodeCanvasView, answerConflict index: Int, side: ConflictSide, take: Bool) {}
        func canvas(_ canvas: CodeCanvasView, toggleCommitHunk index: Int) {}
        func canvasDidEdit(_ canvas: CodeCanvasView) {}
        func canvasDidDropComposition(_ canvas: CodeCanvasView) {}
        func canvas(_ canvas: CodeCanvasView, hoverAnnotation entry: LineAnnotations.Entry?, anchor: CGPoint) {}
        func canvas(_ canvas: CodeCanvasView, openAnnotation entry: LineAnnotations.Entry) {}
        func canvas(_ canvas: CodeCanvasView, didMoveDividerTo fraction: CGFloat?) { moves.append(fraction) }
    }

    /// A side-by-side diff in a window that is never shown.
    @MainActor
    private final class Harness {
        let window: NSWindow
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 1056, height: 400))
        let recorder = Recorder()
        var canvas: CodeCanvasView { container.canvas }
        /// The room both sides share: the canvas less the overview ruler and the strip between them.
        var room: CGFloat { canvas.bounds.width - canvas.rulerWidth - canvas.connectorWidth }

        init() {
            window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
            window.isReleasedWhenClosed = false
            window.contentView = container
            container.layoutSubtreeIfNeeded()
            container.canvas.delegate = recorder
            let left = TextBuffer(lines: (0..<20).map { "old \($0)" })
            let right = TextBuffer(lines: (0..<21).map { "new \($0)" })
            let doc = DiffDocument(left: left, right: right, hunks: [Hunk(leftStart: 4, leftCount: 1, rightStart: 4, rightCount: 2)],
                                   language: .detect(path: "a.txt"))
            container.show(doc, mode: .sideBySide, preserveScroll: false)
        }

        func mouse(_ type: NSEvent.EventType, x: CGFloat, clicks: Int = 1) -> NSEvent {
            let point = canvas.convert(CGPoint(x: x, y: 100), to: nil)
            return NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber,
                                      context: nil, eventNumber: 0, clickCount: clicks, pressure: 1)!
        }

        deinit { MainActor.assumeIsolated { window.close() } }
    }

    @MainActor
    func testTheSidesShareTheRoomEvenlyAtFirst() throws {
        let h = Harness(), canvas = h.canvas
        let strip = try XCTUnwrap(canvas.dividerRect)
        XCTAssertEqual(strip.minX, floor(h.room / 2))
        XCTAssertEqual(strip.width, canvas.connectorWidth)
    }

    @MainActor
    func testDraggingTheStripMovesTheLineAndTellsTheOwnerOnRelease() throws {
        let h = Harness(), canvas = h.canvas
        let strip = try XCTUnwrap(canvas.dividerRect)
        let grab = strip.minX + 10
        canvas.handleMouseDown(h.mouse(.leftMouseDown, x: grab))
        canvas.handleMouseDragged(h.mouse(.leftMouseDragged, x: grab - 200))
        XCTAssertEqual(try XCTUnwrap(canvas.dividerRect).minX, strip.minX - 200, accuracy: 1)
        XCTAssertTrue(h.recorder.moves.isEmpty, "nothing is kept until the button is let go")
        canvas.handleMouseUp(h.mouse(.leftMouseUp, x: grab - 200))
        let kept = try XCTUnwrap(h.recorder.moves.last ?? nil)
        XCTAssertEqual(kept, (strip.minX - 200) / h.room, accuracy: 0.002)
        XCTAssertNil(canvas.selection, "dragging the line selects no text")
    }

    @MainActor
    func testEachSideKeepsRoomForItsNumbersAndSomeText() throws {
        let h = Harness(), canvas = h.canvas
        let strip = try XCTUnwrap(canvas.dividerRect)
        canvas.handleMouseDown(h.mouse(.leftMouseDown, x: strip.midX))
        canvas.handleMouseDragged(h.mouse(.leftMouseDragged, x: -500))
        let leftEnd = try XCTUnwrap(canvas.dividerRect).minX
        XCTAssertGreaterThan(leftEnd, 80)
        canvas.handleMouseDragged(h.mouse(.leftMouseDragged, x: 5000))
        let rightStart = try XCTUnwrap(canvas.dividerRect).maxX
        XCTAssertLessThan(rightStart, canvas.bounds.width - canvas.rulerWidth - 80)
        canvas.handleMouseUp(h.mouse(.leftMouseUp, x: 5000))
    }

    @MainActor
    func testADoubleClickPutsTheLineBackInTheMiddle() throws {
        let h = Harness(), canvas = h.canvas
        canvas.splitFraction = 0.3
        let strip = try XCTUnwrap(canvas.dividerRect)
        XCTAssertEqual(strip.minX, floor(h.room * 0.3))
        canvas.handleMouseDown(h.mouse(.leftMouseDown, x: strip.midX, clicks: 2))
        canvas.handleMouseUp(h.mouse(.leftMouseUp, x: strip.midX, clicks: 2))
        XCTAssertEqual(canvas.splitFraction, 0.5)
        XCTAssertEqual(h.recorder.moves.count, 1)
        XCTAssertNil(h.recorder.moves[0])
    }

    @MainActor
    func testAClickBesideTheStripStillSelectsText() throws {
        let h = Harness(), canvas = h.canvas
        let strip = try XCTUnwrap(canvas.dividerRect)
        canvas.handleMouseDown(h.mouse(.leftMouseDown, x: strip.minX - 40))
        canvas.handleMouseDragged(h.mouse(.leftMouseDragged, x: strip.minX - 20))
        canvas.handleMouseUp(h.mouse(.leftMouseUp, x: strip.minX - 20))
        XCTAssertEqual(canvas.splitFraction, 0.5)
        XCTAssertTrue(h.recorder.moves.isEmpty)
    }

    /// The titles above the sides are told where the left side ends, while it is dragged and after.
    @MainActor
    func testTheTitlesAreToldWhereTheLeftSideEnds() throws {
        let h = Harness(), canvas = h.canvas
        var placed: [CGFloat?] = []
        h.container.onDividerPlaced = { placed.append($0) }
        let strip = try XCTUnwrap(canvas.dividerRect)
        canvas.handleMouseDown(h.mouse(.leftMouseDown, x: strip.midX))
        canvas.handleMouseDragged(h.mouse(.leftMouseDragged, x: strip.midX + 150))
        XCTAssertEqual(placed.last ?? nil, try XCTUnwrap(canvas.dividerRect).minX)
        canvas.handleMouseUp(h.mouse(.leftMouseUp, x: strip.midX + 150))
        h.container.show(canvas.document, mode: .unified, preserveScroll: true)
        XCTAssertEqual(placed.last, .some(nil), "no line between sides in the unified view")
    }

    @MainActor
    func testOnlyTheSideBySideViewHasTheStrip() {
        let h = Harness(), canvas = h.canvas
        canvas.setMode(.unified)
        XCTAssertNil(canvas.dividerRect)
    }
}
