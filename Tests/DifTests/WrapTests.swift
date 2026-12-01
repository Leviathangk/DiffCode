import XCTest
@testable import DifKit

/// Where soft wrapping breaks a line, in a face whose characters are one unit wide and CJK ones two.
final class WrapTests: XCTestCase {
    private func breaks(_ text: String, width: CGFloat, indent: CGFloat = 0) -> [Int] {
        let units = Array(text.utf16)
        let found = WrapLayout.breaks(
            count: units.count, width: width, indent: indent, unit: { units[$0] }, boundary: { _ in true },
            advance: { i, x in units[i] == 9 ? WrapLayout.tabAdvance(at: x, interval: 4) : units[i] >= 0x2E80 ? 2 : 1 })
        return (found ?? []).map(Int.init)
    }

    func testALineThatFitsDoesNotBreak() {
        XCTAssertEqual(breaks("alpha beta", width: 10), [])
    }

    /// The spaces at a break stay at the end of the row, however many there are.
    func testBreaksAfterTheSpacesThatEndARow() {
        XCTAssertEqual(breaks("alpha beta gamma", width: 11), [11])
        XCTAssertEqual(breaks("alpha beta gamma", width: 10), [11])
        XCTAssertEqual(breaks("alpha     beta", width: 7), [10])
    }

    func testAWordMovesDownWhole() {
        XCTAssertEqual(breaks("ab cdefg", width: 5), [3])
    }

    func testAWordLongerThanARowBreaksBetweenCharacters() {
        XCTAssertEqual(breaks("abcdefghij", width: 4), [4, 8])
    }

    func testCJKBreaksBetweenCharacters() {
        XCTAssertEqual(breaks("中文中文中文", width: 5), [2, 4])
        XCTAssertEqual(breaks("ab中文", width: 5), [3])
    }

    /// A closing mark takes the character before it to the next row rather than start one.
    func testClosingPunctuationDoesNotStartARow() {
        XCTAssertEqual(breaks("中文中，文", width: 6), [2])
        XCTAssertEqual(breaks("中文。」文", width: 6), [1, 4])
    }

    func testOpeningPunctuationDoesNotEndARow() {
        XCTAssertEqual(breaks("中文（中文", width: 6), [2])
    }

    func testRowsAfterTheFirstAreNarrowerByTheIndent() {
        XCTAssertEqual(breaks("    aaa bbb ccc ddd eee", width: 12), [12])
        XCTAssertEqual(breaks("    aaa bbb ccc ddd eee", width: 12, indent: 4), [12, 20])
    }

    func testTabsGoToTheNextStop() {
        XCTAssertEqual(WrapLayout.tabAdvance(at: 0, interval: 4), 4)
        XCTAssertEqual(WrapLayout.tabAdvance(at: 5, interval: 4), 3)
        XCTAssertEqual(WrapLayout.tabAdvance(at: 8, interval: 4), 4)
        XCTAssertEqual(breaks("\tab\tcd", width: 7), [4])
    }

    /// The rows of an indented line line up under its text, unless that leaves them less than half the width.
    func testTheIndentIsTheLinesOwn() {
        XCTAssertEqual(WrapLayout.indent(of: "    let x = 1", width: 80, charWidth: 1), 4)
        XCTAssertEqual(WrapLayout.indent(of: "\t\tif err != nil {", width: 80, charWidth: 1), 8)
        XCTAssertEqual(WrapLayout.indent(of: "  \tx", width: 80, charWidth: 2), 8)
        XCTAssertEqual(WrapLayout.indent(of: "func f() {}", width: 80, charWidth: 1), 0)
        XCTAssertEqual(WrapLayout.indent(of: String(repeating: " ", count: 41) + "x", width: 80, charWidth: 1), 0)
    }
}
