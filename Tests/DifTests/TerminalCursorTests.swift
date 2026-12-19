import XCTest
import SwiftTerm
@testable import DifKit

/// The cursor's shape in terminals (#121): the one chosen in Settings, unless the program chooses its own.
final class TerminalCursorTests: XCTestCase {
    private func read(_ watch: inout TerminalCursorWatch, _ text: String) -> [Int] { watch.read(Array(text.utf8)[...]) }

    func testAProgramChoosesAShapeAndGivesItBack() {
        var watch = TerminalCursorWatch()
        XCTAssertEqual(read(&watch, "plain text \u{1b}[31mred\u{1b}[0m"), [])
        XCTAssertFalse(watch.isChosen)
        XCTAssertEqual(read(&watch, "\u{1b}[6 q"), [])
        XCTAssertTrue(watch.isChosen)
        // Nothing to do with the shape: colors, a query of the terminal's version, a block of text.
        XCTAssertEqual(read(&watch, "\u{1b}[0m\u{1b}[>0q\u{1b}[0q q \u{1b}]0;c\u{7}c"), [])
        XCTAssertTrue(watch.isChosen)
        XCTAssertEqual(read(&watch, "ab\u{1b}[0 qcd"), [7])
        XCTAssertFalse(watch.isChosen)
        _ = read(&watch, "\u{1b}[2 q")
        XCTAssertEqual(read(&watch, "\u{1b}[ q"), [4], "no number is 0")
        _ = read(&watch, "\u{1b}[4 q")
        XCTAssertEqual(read(&watch, "\u{1b}cx"), [2], "a full reset")
        XCTAssertFalse(watch.isChosen)
    }

    func testSequencesCutAcrossPiecesOfOutput() {
        var watch = TerminalCursorWatch()
        for byte in "\u{1b}[5 q".utf8 { XCTAssertEqual(watch.read([byte][...]), []) }
        XCTAssertTrue(watch.isChosen)
        XCTAssertEqual(read(&watch, "text\u{1b}["), [])
        XCTAssertEqual(read(&watch, "0 "), [])
        XCTAssertEqual(read(&watch, "q$ "), [1])
        XCTAssertFalse(watch.isChosen)
        // A slice of a larger buffer: the places are the slice's own.
        let bytes = Array("\u{1b}[3 q....\u{1b}[0 q".utf8)
        XCTAssertEqual(watch.read(bytes[5...]), [14])
    }

    @MainActor func testTheSettingReachesOpenTerminalsExceptWhereAProgramChose() {
        let store = AppStore()
        let project = Project(url: FileManager.default.temporaryDirectory)
        store.projects = [project]
        defer { store.terminals.terminateAll() }
        let saved = store.settings.terminalCursor
        defer { store.setTerminalCursor(saved) }
        store.setTerminalCursor(.block)
        let session = store.terminals.open(in: project, takeFocus: false)!
        func style() -> CursorStyle { session.view.getTerminal().options.cursorStyle }
        XCTAssertEqual(style(), .blinkBlock)
        store.setTerminalCursor(.bar)
        XCTAssertEqual(style(), .blinkBar)
        session.receive("\u{1b}[4 q")
        XCTAssertEqual(style(), .steadyUnderline)
        store.setTerminalCursor(.underline)
        XCTAssertEqual(style(), .steadyUnderline, "the program's own shape stays")
        session.receive("\u{1b}[1 q")
        XCTAssertEqual(style(), .blinkBlock)
        session.receive("\u{1b}[0 q")
        XCTAssertEqual(style(), .blinkUnderline, "given back to the setting")
        session.receive("\u{1b}[2 qmore\u{1b}c$ ")
        XCTAssertEqual(style(), .blinkUnderline)
    }
}
