import AppKit
import XCTest
@testable import DifKit

/// Chinese input method composition in the terminal: the marked text is tracked and shown at the cursor instead of
/// being lost, and no key is sent to the program until the composition is committed.
final class TerminalIMETests: XCTestCase {
    private func composing(_ text: String, selected: NSRange = NSRange(location: 0, length: 0)) -> TerminalMarkedText {
        var marked = TerminalMarkedText()
        marked.setText(text, selectedRange: selected)
        return marked
    }

    func testNothingIsMarkedAtFirst() {
        let marked = TerminalMarkedText()
        XCTAssertFalse(marked.hasText)
        XCTAssertEqual(marked.markedRange, NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(marked.text, "")
    }

    func testSetMarkedTextKeepsTheCompositionAndItsRange() {
        let pinyin = composing("nihao", selected: NSRange(location: 5, length: 0))
        XCTAssertTrue(pinyin.hasText)
        XCTAssertEqual(pinyin.text, "nihao")
        XCTAssertEqual(pinyin.selectedRange, NSRange(location: 5, length: 0))
        // The marked range covers the UTF-16 length of what is composed.
        XCTAssertEqual(pinyin.markedRange, NSRange(location: 0, length: 5))

        // An input method that selects part of the composition keeps that selection.
        let selected = composing("中文", selected: NSRange(location: 1, length: 1))
        XCTAssertEqual(selected.markedRange, NSRange(location: 0, length: 2))
        XCTAssertEqual(selected.selectedRange, NSRange(location: 1, length: 1))
    }

    func testEmptyMarkedTextEndsTheComposition() {
        var marked = composing("ni")
        marked.setText("", selectedRange: NSRange(location: 0, length: 0))
        XCTAssertFalse(marked.hasText)
        XCTAssertEqual(marked.text, "")
        XCTAssertEqual(marked.markedRange, NSRange(location: NSNotFound, length: 0))
    }

    func testClearEndsTheComposition() {
        var marked = composing("ni")
        marked.clear()
        XCTAssertEqual(marked, TerminalMarkedText())
        XCTAssertFalse(marked.hasText)
    }

    func testSelectedRangeIsKeptInsideTheComposition() {
        XCTAssertEqual(composing("ni", selected: NSRange(location: 10, length: 0)).selectedRange,
                       NSRange(location: 2, length: 0))
        XCTAssertEqual(composing("ni", selected: NSRange(location: 1, length: 9)).selectedRange,
                       NSRange(location: 1, length: 1))
        XCTAssertEqual(composing("ni", selected: NSRange(location: NSNotFound, length: 0)).selectedRange,
                       NSRange(location: 2, length: 0))
    }

    func testPlainTextReadsAttributedAndPlainStrings() {
        let attributed = NSAttributedString(string: "拼音", attributes: [.underlineStyle: NSUnderlineStyle.single.rawValue])
        XCTAssertEqual(TerminalMarkedText.plainText(attributed), "拼音")
        XCTAssertEqual(TerminalMarkedText.plainText("nihao"), "nihao")
        XCTAssertEqual(TerminalMarkedText.plainText(NSString(string: "ni")), "ni")
        XCTAssertEqual(TerminalMarkedText.plainText(42), "")
    }

    func testCellOriginFollowsTheTerminalGrid() {
        let cell = CGSize(width: 8, height: 16)
        // The first row's cell starts just above the bottom of the view.
        XCTAssertEqual(DifTerminalView.cellOrigin(column: 3, row: 0, cell: cell, boundsHeight: 160, rows: 10),
                       CGPoint(x: 24, y: 144))
        XCTAssertEqual(DifTerminalView.cellOrigin(column: 0, row: 9, cell: cell, boundsHeight: 160, rows: 10),
                       CGPoint(x: 0, y: 0))
        // A cursor off the visible grid has no place to draw the composition.
        XCTAssertNil(DifTerminalView.cellOrigin(column: 0, row: -1, cell: cell, boundsHeight: 160, rows: 10))
        XCTAssertNil(DifTerminalView.cellOrigin(column: 0, row: 10, cell: cell, boundsHeight: 160, rows: 10))
        XCTAssertNil(DifTerminalView.cellOrigin(column: -1, row: 0, cell: cell, boundsHeight: 160, rows: 10))
    }

    func testTheKeyMonitorLetsCompositionKeysThrough() {
        let left = String(UnicodeScalar(UInt32(NSLeftArrowFunctionKey))!)
        let flags: NSEvent.ModifierFlags = [.shift, .function, .numericPad]
        // With no composition, ⇧← is still the terminal's modified key.
        XCTAssertEqual(DifTerminalView.monitoredKey(left, flags: flags, keyCode: 123, optionAsMeta: true, isComposing: false),
                       .send(Array("\u{1b}[1;2D".utf8)))
        // While composing, the same key belongs to the input method.
        XCTAssertEqual(DifTerminalView.monitoredKey(left, flags: flags, keyCode: 123, optionAsMeta: true, isComposing: true),
                       .compose)
        // Escape goes to the input method, which cancels the composition; it is not sent to the program, and ⌘ shortcuts still pass.
        XCTAssertEqual(DifTerminalView.monitoredKey("\u{1b}", flags: [], keyCode: 53, optionAsMeta: true, isComposing: true),
                       .compose)
        XCTAssertEqual(DifTerminalView.monitoredKey("c", flags: .command, keyCode: 8, optionAsMeta: true, isComposing: true),
                       .pass)
        // Ordinary keys are not the monitor's in either case.
        XCTAssertEqual(DifTerminalView.monitoredKey("a", flags: [], keyCode: 0, optionAsMeta: true, isComposing: false),
                       .pass)
        XCTAssertEqual(DifTerminalView.monitoredKey("a", flags: [], keyCode: 0, optionAsMeta: true, isComposing: true),
                       .compose)
    }
}
