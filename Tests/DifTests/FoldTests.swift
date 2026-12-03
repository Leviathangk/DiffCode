import AppKit
import XCTest
@testable import DifKit

/// Folding unchanged code (#22): which runs fold, how a fold takes one row, and how the canvas unfolds them.
final class FoldTests: XCTestCase {
    private func document(left: Int, right: Int, hunks: [Hunk]) -> DiffDocument {
        DiffDocument(left: TextBuffer(lines: (0..<left).map { "old \($0)" }),
                     right: TextBuffer(lines: (0..<right).map { "new \($0)" }),
                     hunks: hunks, language: .detect(path: "a.txt"))
    }

    /// 100 lines on the left, 101 on the right: line 40 became two lines.
    private var oneChange: DiffDocument {
        document(left: 100, right: 101, hunks: [Hunk(leftStart: 40, leftCount: 1, rightStart: 40, rightCount: 2)])
    }

    func testUnchangedRunsFoldLeavingContextAroundTheChanges() {
        let folds = Fold.folds(oneChange, mode: .sideBySide, context: 3, expanded: [])
        XCTAssertEqual(folds, [
            Fold(rows: [0..<37, 0..<37], lines: 0..<37),
            Fold(rows: [44..<100, 45..<101], lines: 45..<101),
        ])
        let none = Fold.folds(oneChange, mode: .sideBySide, context: 0, expanded: [])
        XCTAssertEqual(none.map(\.lines), [0..<40, 42..<101])
    }

    func testShortRunsStayUnfolded() {
        // Seven unchanged lines between two changes: three of context on each side leave one, not worth a bar.
        let seven = document(left: 30, right: 30, hunks: [Hunk(leftStart: 10, leftCount: 1, rightStart: 10, rightCount: 1),
                                                          Hunk(leftStart: 18, leftCount: 1, rightStart: 18, rightCount: 1)])
        XCTAssertEqual(Fold.folds(seven, mode: .sideBySide, context: 3, expanded: []).map(\.lines), [0..<7, 22..<30])
        let eight = document(left: 30, right: 30, hunks: [Hunk(leftStart: 10, leftCount: 1, rightStart: 10, rightCount: 1),
                                                          Hunk(leftStart: 19, leftCount: 1, rightStart: 19, rightCount: 1)])
        XCTAssertEqual(Fold.folds(eight, mode: .sideBySide, context: 3, expanded: []).map(\.lines), [0..<7, 14..<16, 23..<30])
    }

    func testUnfoldedLinesStayUnfolded() {
        let folds = Fold.folds(oneChange, mode: .sideBySide, context: 3, expanded: [50..<51])
        XCTAssertEqual(folds.map(\.lines), [0..<37])
    }

    func testUnifiedRowsFold() {
        // Unified rows: 40 context, 1 removed, 2 added, 59 context.
        let folds = Fold.folds(oneChange, mode: .unified, context: 3, expanded: [])
        XCTAssertEqual(folds, [
            Fold(rows: [0..<37, 0..<37], lines: 0..<37),
            Fold(rows: [46..<102, 46..<102], lines: 45..<101),
        ])
        XCTAssertEqual(Fold.folds(oneChange, mode: .single, context: 3, expanded: []), [])
    }

    func testAFileWithoutChangesFoldsWhole() {
        let same = document(left: 10, right: 10, hunks: [])
        XCTAssertEqual(Fold.folds(same, mode: .sideBySide, context: 3, expanded: []).map(\.lines), [0..<10])
        let plain = DiffDocument(left: .empty, right: TextBuffer(lines: (0..<10).map(String.init)), hunks: [],
                                 language: .detect(path: "a.txt"), isPlainFile: true)
        XCTAssertEqual(Fold.folds(plain, mode: .sideBySide, context: 3, expanded: []), [])
    }

    func testAFoldTakesOneRow() {
        let doc = oneChange
        let layout = WrapLayout()
        let folds = Fold.folds(doc, mode: .sideBySide, context: 3, expanded: [])
        layout.build(doc, mode: .sideBySide, folds: folds)
        // Left: a bar, 3 + 1 + 3 lines, a bar. Right: a bar, 3 + 2 + 3 lines, a bar.
        XCTAssertEqual(layout.paneTotal(.left), 9)
        XCTAssertEqual(layout.paneTotal(.right), 10)
        XCTAssertEqual(layout.total, 10)
        XCTAssertEqual(layout.top(.right, 0), 0)
        XCTAssertEqual(layout.top(.right, 36), 1)
        XCTAssertEqual(layout.top(.right, 37), 1)
        XCTAssertEqual(layout.top(.right, 45), 9)
        XCTAssertEqual(layout.row(.right, atUnit: 0), 0)
        XCTAssertEqual(layout.row(.right, atUnit: 1), 37)
        XCTAssertEqual(layout.row(.right, atUnit: 9), 45)
        XCTAssertEqual(layout.foldBar(.right, row: 0), 0)
        XCTAssertNil(layout.foldBar(.right, row: 5))
        XCTAssertEqual(layout.fold(.right, row: 5), 0)
        XCTAssertNil(layout.fold(.right, row: 37))
        XCTAssertEqual(layout.foldBar(.left, row: 44), 1)
        XCTAssertEqual(layout.fold(rightLine: 100), 1)
        XCTAssertNil(layout.fold(rightLine: 44))
        // Unchanged code stays level across the divider: both sides' second bars are at the same height.
        XCTAssertEqual(layout.panePositions(doc, forUnit: 9).left, 8)
        XCTAssertEqual(layout.panePositions(doc, forUnit: 9).right, 9)
    }

    func testUnfoldedRangesMoveWithEdits() {
        // Two lines put in at line 10: what was below moves down, what was above stays.
        let insert = LineEdit(start: 10, removed: 0, inserted: 2)
        XCTAssertEqual(CodeCanvasView.shift(20..<30, by: insert), 22..<32)
        XCTAssertEqual(CodeCanvasView.shift(0..<5, by: insert), 0..<5)
        // Lines 12 to 15 taken out: a range across them shrinks.
        let remove = LineEdit(start: 12, removed: 4, inserted: 0)
        XCTAssertEqual(CodeCanvasView.shift(10..<20, by: remove), 10..<16)
        XCTAssertEqual(CodeCanvasView.shift(13..<14, by: remove), 12..<12)
    }

    @MainActor
    func testTheCanvasFoldsAndUnfolds() {
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 900, height: 400))
        let window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = container
        container.layoutSubtreeIfNeeded()
        let canvas = container.canvas
        container.show(oneChange, mode: .sideBySide, preserveScroll: false)
        let full = canvas.documentSize(viewport: CGSize(width: 900, height: 10)).height

        canvas.foldsUnchanged = true
        XCTAssertEqual(canvas.folds.map(\.lines), [0..<37, 45..<101])
        XCTAssertLessThan(canvas.documentSize(viewport: CGSize(width: 900, height: 10)).height, full / 5)
        // Up and down pass over a fold, and stop short of one that runs to the end of the file.
        XCTAssertEqual(canvas.lineStepping(from: 37, by: -1), 37)
        XCTAssertEqual(canvas.lineStepping(from: 44, by: 1), 44)
        XCTAssertEqual(canvas.lineStepping(from: 38, by: 2), 40)

        canvas.unfold(1)
        XCTAssertEqual(canvas.folds.map(\.lines), [0..<37])
        // A selection that ends in a fold opens it.
        canvas.selection = TextSelection(pane: .right, anchor: TextPosition(row: 3, column: 0), head: TextPosition(row: 3, column: 0))
        XCTAssertEqual(canvas.folds, [])

        // The same file again keeps what was unfolded; another file starts folded.
        container.show(oneChange, mode: .sideBySide, preserveScroll: true)
        canvas.selection = nil
        XCTAssertEqual(canvas.folds, [])
        container.show(oneChange, mode: .sideBySide, preserveScroll: false)
        XCTAssertEqual(canvas.folds.map(\.lines), [0..<37, 45..<101])
        canvas.foldsUnchanged = false
        XCTAssertEqual(canvas.folds, [])
        XCTAssertEqual(canvas.documentSize(viewport: CGSize(width: 900, height: 10)).height, full)
    }
}
