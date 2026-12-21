import AppKit
import XCTest
@testable import DifKit

/// The editing caret's shape in code (#128): Settings › Fonts › Code cursor, a bar as it always was, a block that shows
/// the character it covers inverted, or an underline.
final class CodeCursorTests: XCTestCase {
    @MainActor
    func testTheCodeCursorIsABarUntilAnotherIsPickedAndIsKept() {
        let suite = "dif-codecursor-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = Settings(defaults: defaults)
        XCTAssertEqual(settings.codeCursor, .bar)
        settings.codeCursor = .block
        settings.save()
        XCTAssertEqual(Settings(defaults: defaults).codeCursor, .block)
        XCTAssertEqual(defaults.string(forKey: "codeCursor"), "block")
        defaults.set("star", forKey: "codeCursor")
        XCTAssertEqual(Settings(defaults: defaults).codeCursor, .bar, "a shape Settings does not offer")
        XCTAssertEqual(CodeCursor.allCases.map(\.title), TerminalCursor.allCases.map(\.title), "lined up with the terminal's")
    }

    /// A file that can be edited: a line with a wide character and a tab in it, and an empty one.
    @MainActor
    private func canvas() throws -> (CodeCanvasView, NSWindow) {
        let lines = ["a中\tb", ""]
        let doc = DiffDocument(left: .empty, right: TextBuffer(lines: lines), hunks: [], language: .detect(path: "a.txt"), isPlainFile: true)
        doc.editing = EditInfo(fingerprint: TextCodec.fingerprint(Data((lines.joined(separator: "\n") + "\n").utf8)))
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 900, height: 400))
        let window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = container
        container.layoutSubtreeIfNeeded()
        container.show(doc, mode: .single, preserveScroll: false)
        container.canvas.flush()
        container.canvas.editor = try XCTUnwrap(EditorSession(document: doc, root: URL(fileURLWithPath: "/tmp"), path: "a.txt", ignoreWhitespace: false))
        return (container.canvas, window)
    }

    /// The bar as it always was; a block over the character after the caret, as wide as it is laid out (a wide one two
    /// cells), with that character to show; one cell on a tab, at the end of the line and on an empty one; an underline
    /// along the bottom of that cell.
    @MainActor
    func testTheCaretIsABarABlockOrAnUnderline() throws {
        let (canvas, window) = try canvas()
        defer { window.close() }
        let font = canvas.codeFont
        let lh = font.lineHeight, cell = font.charWidth
        let top: CGFloat = 40
        XCTAssertEqual(canvas.caretStyle, .bar)
        let bar = canvas.caretShape(line: 0, column: 1, top: top)
        XCTAssertEqual(bar.rect.width, 2)
        XCTAssertEqual(bar.rect.height, lh)
        XCTAssertEqual(bar.rect.minY, top)
        XCTAssertNil(bar.glyph)
        // Just before the wide character, as it always was: centred on where the "a" ends.
        XCTAssertEqual(bar.rect.midX, bar.glyphX, accuracy: 0.5)

        canvas.caretStyle = .block
        let a = canvas.caretShape(line: 0, column: 0, top: top)
        XCTAssertEqual(a.glyph, NSRange(location: 0, length: 1))
        XCTAssertEqual(a.rect.minX, 10)
        // As far as the "a" goes, as laid out (beside a wide character the system may space it a little wider).
        XCTAssertEqual(a.rect.maxX, bar.glyphX, accuracy: 0.5)
        XCTAssertGreaterThanOrEqual(a.rect.width, cell - 0.5)
        XCTAssertLessThan(a.rect.width, cell * 1.5)
        XCTAssertEqual(a.rect.height, lh)
        let wide = canvas.caretShape(line: 0, column: 1, top: top)
        XCTAssertEqual(wide.glyph, NSRange(location: 1, length: 1))
        XCTAssertEqual(wide.rect.minX, a.rect.maxX, accuracy: 0.5)
        XCTAssertGreaterThan(wide.rect.width, cell * 1.5, "the wide character's two cells")
        XCTAssertEqual(wide.rect.minX, bar.rect.midX, accuracy: 0.5, "where the bar was")
        let tab = canvas.caretShape(line: 0, column: 2, top: top)
        XCTAssertNil(tab.glyph, "a tab: nothing to show")
        XCTAssertEqual(tab.rect.minX, wide.rect.maxX, accuracy: 0.5)
        XCTAssertEqual(tab.rect.width, cell, accuracy: 0.5)
        let b = canvas.caretShape(line: 0, column: 3, top: top)
        XCTAssertEqual(b.glyph, NSRange(location: 3, length: 1))
        let end = canvas.caretShape(line: 0, column: 4, top: top)
        XCTAssertNil(end.glyph, "the end of the line")
        XCTAssertEqual(end.rect.minX, b.rect.maxX, accuracy: 0.5)
        XCTAssertEqual(end.rect.width, cell, accuracy: 0.5)
        let empty = canvas.caretShape(line: 1, column: 0, top: top + lh)
        XCTAssertNil(empty.glyph)
        XCTAssertEqual(empty.rect, CGRect(x: 10, y: top + lh, width: end.rect.width, height: lh), "an empty line")

        canvas.caretStyle = .underline
        let under = canvas.caretShape(line: 0, column: 1, top: top)
        XCTAssertNil(under.glyph)
        XCTAssertEqual(under.rect, CGRect(x: wide.rect.minX, y: top + lh - 2, width: wide.rect.width, height: 2))
        XCTAssertEqual(canvas.caretShape(line: 0, column: 4, top: top).rect.width, end.rect.width)
    }

    /// As the canvas shows it: the block where the caret is, the character under it drawn again (in the background's
    /// colour) where it is in the line; the bar alone.
    @MainActor
    func testABlockCaretShowsItsCharacter() throws {
        let (canvas, window) = try canvas()
        CodeCanvasView.assumeKeyWindow = true
        defer {
            CodeCanvasView.assumeKeyWindow = false
            window.close()
        }
        window.makeFirstResponder(canvas)
        canvas.placeCaret(line: 0, column: 1)
        canvas.flush()
        XCTAssertTrue(canvas.isCaretShown)
        XCTAssertEqual(canvas.caretRect.width, 2)
        XCTAssertNil(canvas.caretCharacter)

        canvas.caretStyle = .block
        canvas.flush()
        let shape = canvas.caretShape(line: 0, column: 1, top: 0)
        XCTAssertEqual(canvas.caretRect, shape.rect)
        let character = try XCTUnwrap(canvas.caretCharacter)
        XCTAssertEqual(character.text, "中")
        XCTAssertEqual(character.x, shape.glyphX - shape.rect.minX, accuracy: 0.001)
        // It follows the caret, and goes at the end of the line.
        canvas.placeCaret(line: 0, column: 3)
        canvas.flush()
        XCTAssertEqual(canvas.caretCharacter?.text, "b")
        canvas.placeCaret(line: 0, column: 4)
        canvas.flush()
        XCTAssertNil(canvas.caretCharacter)
        XCTAssertTrue(canvas.isCaretShown)

        canvas.caretStyle = .bar
        canvas.placeCaret(line: 0, column: 1)
        canvas.flush()
        XCTAssertEqual(canvas.caretRect.width, 2)
        XCTAssertNil(canvas.caretCharacter)
    }
}
