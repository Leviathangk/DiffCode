import AppKit
import XCTest
@testable import DifKit

/// Markdown shown as it reads and edited in place (#42).
final class MarkdownViewTests: XCTestCase {
    /// The rendered view in a window that is never shown.
    @MainActor
    final class Harness {
        let window: NSWindow
        let view: MarkdownView
        var text: MarkdownTextView { view.textView }

        init(_ source: String, width: CGFloat = 860, height: CGFloat = 900, dark: Bool = true, base: URL? = nil, root: URL? = nil,
             focused: Bool = false) {
            view = MarkdownView(theme: MarkdownTheme(dark: dark), metrics: MarkdownMetrics(codeSize: 12, codeFamily: nil))
            view.frame = NSRect(x: 0, y: 0, width: width, height: height)
            window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: true)
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            window.contentView = view
            view.layoutSubtreeIfNeeded()
            text.setSource(source, base: base, root: root)
            if focused {
                window.makeFirstResponder(text)
                text.updateReveal()
            }
            view.layoutSubtreeIfNeeded()
        }

        /// Writes what the view shows to `$DIF_MD_SNAPSHOTS/<name>.png`, when that folder is given.
        func snapshot(_ name: String) {
            guard let folder = ProcessInfo.processInfo.environment["DIF_MD_SNAPSHOTS"] else { return }
            text.layoutManager?.ensureLayout(for: text.textContainer!)
            view.layoutSubtreeIfNeeded()
            guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
            view.cacheDisplay(in: view.bounds, to: rep)
            let url = URL(fileURLWithPath: folder).appendingPathComponent(name + ".png")
            try? rep.representation(using: .png, properties: [:])?.write(to: url)
        }

        func scroll(to y: CGFloat) {
            view.scrollView.contentView.scroll(to: NSPoint(x: 0, y: y))
            view.scrollView.reflectScrolledClipView(view.scrollView.contentView)
        }

        deinit { MainActor.assumeIsolated { window.close() } }
    }

    // MARK: Helpers

    /// A focused view on `source`, the caret where `|` stands in it.
    @MainActor
    private func editor(_ marked: String) -> Harness {
        let caret = (marked as NSString).range(of: "|").location
        let source = marked.replacingOccurrences(of: "|", with: "")
        let harness = Harness(source, height: 400, focused: true)
        if caret != NSNotFound { harness.text.setSelectedRange(NSRange(location: caret, length: 0)) }
        return harness
    }

    /// The text with `|` where the caret is (or around what is selected).
    @MainActor
    private func state(_ harness: Harness) -> String {
        let selection = harness.text.selectedRange()
        let result = NSMutableString(string: harness.text.source)
        if selection.length > 0 { result.insert("|", at: NSMaxRange(selection)) }
        result.insert("|", at: selection.location)
        return result as String
    }

    @MainActor
    private func type(_ string: String, in harness: Harness) {
        harness.text.insertText(string, replacementRange: NSRange(location: NSNotFound, length: 0))
    }

    @MainActor
    private func isHidden(_ needle: String, in harness: Harness) -> Bool {
        let range = (harness.text.source as NSString).range(of: needle)
        XCTAssertNotEqual(range.location, NSNotFound, "no \(needle) in the text")
        let storage = harness.text.textStorage!
        return (range.location..<NSMaxRange(range)).allSatisfy {
            storage.attribute(.markdownHidden, at: $0, effectiveRange: nil) != nil || storage.attribute(.markdownBox, at: $0, effectiveRange: nil) != nil
        }
    }

    // MARK: Showing

    /// Showing a text never changes it, whatever it holds and wherever the caret goes.
    @MainActor
    func testShowingNeverChangesTheText() throws {
        for source in try MarkdownTests.loadCases().map({ $0.source }) + [Self.sample] {
            let harness = Harness(source, height: 300, focused: true)
            XCTAssertEqual(harness.text.source, source)
            let length = (source as NSString).length
            for offset in stride(from: 0, through: length, by: max(1, length / 40)) {
                harness.text.setSelectedRange(NSRange(location: offset, length: 0))
            }
            harness.text.selectAll(nil)
            harness.text.layoutManager?.ensureLayout(for: harness.text.textContainer!)
            XCTAssertEqual(harness.text.source, source)
        }
    }

    @MainActor
    func testMarkersShowOnlyWhileTheCaretIsInWhatTheyMake() {
        let harness = editor("|Plain start.\n\nSome **bold** text and a [link](https://example.com).\n\n## Heading\n")
        XCTAssertTrue(isHidden("**", in: harness))
        XCTAssertTrue(isHidden("](https://example.com)", in: harness))
        XCTAssertTrue(isHidden("## ", in: harness))
        let source = harness.text.source as NSString
        harness.text.setSelectedRange(NSRange(location: source.range(of: "bold").location + 2, length: 0))
        XCTAssertFalse(isHidden("**", in: harness), "the caret is in the bold text")
        XCTAssertTrue(isHidden("](https://example.com)", in: harness))
        harness.text.setSelectedRange(NSRange(location: source.range(of: "link").location + 1, length: 0))
        XCTAssertTrue(isHidden("**", in: harness))
        XCTAssertFalse(isHidden("](https://example.com)", in: harness))
        harness.text.setSelectedRange(NSRange(location: source.range(of: "Heading").location, length: 0))
        XCTAssertFalse(isHidden("## ", in: harness))
        // A selection that reaches past a thing does not open it.
        harness.text.selectAll(nil)
        XCTAssertTrue(isHidden("**", in: harness))
        XCTAssertTrue(isHidden("## ", in: harness))
    }

    @MainActor
    func testCodeARowStartsWithKeepsItsBackgroundInTheColumn() {
        // Code long enough to go on for several rows. Where it starts, the mark before it (not shown) leaves the
        // room its background takes; a row it carries on in starts as far in.
        let code = Array(repeating: "word", count: 60).joined(separator: " ")
        let harness = Harness("`\(code)` and the end.\n\nPlain\n", height: 400)
        let manager = harness.text.layoutManager!
        manager.ensureLayout(for: harness.text.textContainer!)
        let source = harness.text.source as NSString
        let plain = manager.lineFragmentRect(forGlyphAt: manager.glyphIndexForCharacter(at: source.range(of: "Plain").location), effectiveRange: nil)
        var first = NSRange()
        let start = manager.lineFragmentRect(forGlyphAt: 0, effectiveRange: &first)
        let next = manager.lineFragmentRect(forGlyphAt: NSMaxRange(first), effectiveRange: nil)
        XCTAssertGreaterThan(next.minY, start.minY)
        XCTAssertEqual(start.minX, plain.minX)
        XCTAssertEqual(next.minX, plain.minX + MarkdownTextView.chipPadding)
        harness.snapshot("code-wrap")
    }

    @MainActor
    func testAFileJustOpenedReadsAsAPageUntilTheCaretIsPutSomewhere() {
        // The caret is at the start, in the bold words, and nobody put it there.
        let harness = Harness("**Bold** start.\n\n- [ ] task\n", height: 300, focused: true)
        XCTAssertEqual(harness.text.selectedRange(), NSRange(location: 0, length: 0))
        XCTAssertTrue(isHidden("**", in: harness))
        // A box ticked is not the caret put anywhere.
        harness.text.toggleTask(line: 2)
        XCTAssertEqual(harness.text.source, "**Bold** start.\n\n- [x] task\n")
        XCTAssertTrue(isHidden("**", in: harness))
        // A key that moves it is.
        harness.text.moveRight(nil)
        XCTAssertFalse(isHidden("**", in: harness))
        // Another file starts as a page again.
        harness.text.setSource("**Other** text.\n", base: nil, root: nil)
        XCTAssertTrue(isHidden("**", in: harness))
    }

    @MainActor
    func testNothingShowsAsWrittenWithoutTheKeyboard() {
        let harness = Harness("Some **bold** text.\n", height: 300)
        harness.text.setSelectedRange(NSRange(location: 8, length: 0))
        XCTAssertTrue(isHidden("**", in: harness))
    }

    @MainActor
    func testTheCaretStaysOutOfTheMarkersBeforeALine() {
        let harness = editor("Above\n- item|\n> quote\n")
        let source = harness.text.source as NSString
        let item = source.range(of: "item").location
        harness.text.setSelectedRange(NSRange(location: item - 1, length: 0))
        XCTAssertEqual(harness.text.selectedRange().location, item, "between the bullet and the text is no place for the caret")
        harness.text.moveLeft(nil)
        XCTAssertEqual(harness.text.selectedRange().location, source.range(of: "Above").length, "left of the text is the end of the line above")
        harness.text.moveRight(nil)
        XCTAssertEqual(harness.text.selectedRange().location, item)
        harness.text.setSelectedRange(NSRange(location: item + 2, length: 0))
        harness.text.moveToBeginningOfLine(nil)
        XCTAssertEqual(harness.text.selectedRange().location, item, "the start of the line is the start of its text")
        harness.text.moveToBeginningOfLine(nil)
        XCTAssertEqual(harness.text.selectedRange().location, item)
    }

    // MARK: Typing

    @MainActor
    func testReturnCarriesOnListsAndQuotes() {
        var harness = editor("- one|")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "- one\n- |")
        harness = editor("3. three|")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "3. three\n4. |")
        harness = editor("- [x] done|")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "- [x] done\n- [ ] |")
        harness = editor("> quoted|")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "> quoted\n> |")
        harness = editor("- one\n  - two|")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "- one\n  - two\n  - |")
        harness = editor("- be|fore")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "- be\n- |fore")
        harness = editor("Plain|")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "Plain\n|")
    }

    @MainActor
    func testReturnInAnEmptyItemStepsOut() {
        var harness = editor("- one\n- |")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "- one\n\n|", "an empty line stays above: right under the item, what is typed next would be read as the item going on")
        harness = editor("- one\n\n- |")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "- one\n\n|")
        harness = editor("# Title\n- |")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "# Title\n|")
        harness = editor("1. one\n   - two\n   - |")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "1. one\n   - two\n2. |", "an item inside another becomes the next item of the list around it")
        harness = editor("> quoted\n> |")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "> quoted\n\n|")
        harness = editor("- one\n- |")
        harness.text.insertLineBreak(nil)
        XCTAssertEqual(state(harness), "- one\n- \n- |", "with shift the list goes on")
    }

    @MainActor
    func testReturnAfterAFenceClosesIt() {
        var harness = editor("```swift|")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "```swift\n|\n```")
        harness = editor("```swift\n    let x = 1|\n```")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "```swift\n    let x = 1\n    |\n```", "code keeps its indentation")
        harness = editor("- item\n  ```|")
        harness.text.insertNewline(nil)
        XCTAssertEqual(state(harness), "- item\n  ```\n  |\n  ```")
    }

    @MainActor
    func testDeleteAtTheStartOfTheTextTakesTheMarkerAway() {
        var harness = editor("- [ ] |task")
        harness.text.deleteBackward(nil)
        XCTAssertEqual(state(harness), "- |task", "first the tick box")
        harness.text.deleteBackward(nil)
        XCTAssertEqual(state(harness), "|task", "then the bullet")
        harness = editor("> |quoted")
        harness.text.deleteBackward(nil)
        XCTAssertEqual(state(harness), "|quoted")
        harness = editor("- one\n  |more")
        harness.text.deleteBackward(nil)
        XCTAssertEqual(state(harness), "- one|more", "a line that carries on an item joins the line above")
        harness = editor("- one\n  - |two")
        harness.text.deleteBackward(nil)
        XCTAssertEqual(state(harness), "- one\n  |two")
        harness = editor("- on|e")
        harness.text.deleteBackward(nil)
        XCTAssertEqual(state(harness), "- o|e")
    }

    @MainActor
    func testTabMovesItemsInAndOut() {
        var harness = editor("- one\n- tw|o\n  more\n- three")
        harness.text.insertTab(nil)
        XCTAssertEqual(state(harness), "- one\n  - tw|o\n    more\n- three", "what is inside the item moves with it")
        harness.text.insertBacktab(nil)
        XCTAssertEqual(state(harness), "- one\n- tw|o\n  more\n- three")
        harness = editor("1. one\n2. tw|o")
        harness.text.insertTab(nil)
        XCTAssertEqual(state(harness), "1. one\n   2. tw|o", "under the text of the item above")
        harness = editor("- on|e\n- two")
        harness.text.insertTab(nil)
        XCTAssertEqual(state(harness), "- on|e\n- two", "the first item has nothing to go inside")
        harness = editor("```\nco|de\n```")
        harness.text.insertTab(nil)
        XCTAssertEqual(state(harness), "```\nco    |de\n```")
    }

    @MainActor
    func testEmphasisGoesAroundTheSelectionAndComesOffAgain() {
        let harness = editor("Some words here.")
        harness.text.setSelectedRange(NSRange(location: 5, length: 5))
        harness.text.toggle(.strong, marker: "**")
        XCTAssertEqual(state(harness), "Some **|words|** here.")
        harness.text.toggle(.strong, marker: "**")
        XCTAssertEqual(state(harness), "Some |words| here.")
        harness.text.toggle(.emphasis, marker: "*")
        XCTAssertEqual(state(harness), "Some *|words|* here.")
        type("`", in: harness)
        XCTAssertEqual(state(harness), "Some *`|words|`* here.", "a marker typed over a selection goes around it")
        harness.text.setSelectedRange(NSRange(location: 0, length: 0))
        harness.text.toggle(.strong, marker: "**")
        XCTAssertEqual(state(harness), "**|**Some *`words`* here.")
        harness.text.toggle(.strong, marker: "**")
        XCTAssertEqual(state(harness), "|Some *`words`* here.", "a pair with nothing in it yet comes out again")
    }

    @MainActor
    func testTheKeyThatBeganBoldEndsIt() {
        let harness = editor("A |")
        harness.text.toggle(.strong, marker: "**")
        type("bold", in: harness)
        XCTAssertEqual(state(harness), "A **bold|**")
        harness.text.toggle(.strong, marker: "**")
        XCTAssertEqual(state(harness), "A **bold**|", "the caret steps out; what is typed next is plain")
        type(" word", in: harness)
        XCTAssertEqual(state(harness), "A **bold** word|")
        // Anywhere else in it, the key takes the bold away.
        harness.text.setSelectedRange(NSRange(location: 6, length: 0))
        harness.text.toggle(.strong, marker: "**")
        XCTAssertEqual(state(harness), "A bo|ld word")
        // Inside a marker the pair is not one that was just put in.
        let inside = editor("*|*bold**")
        inside.text.toggle(.emphasis, marker: "*")
        XCTAssertEqual(state(inside), "**|**bold**")
    }

    @MainActor
    func testTickingATask() {
        let harness = editor("- [ ] one\n- [x] two|")
        harness.text.toggleTask(line: 0)
        XCTAssertEqual(state(harness), "- [x] one\n- [x] two|")
        harness.text.toggleTask(line: 1)
        XCTAssertEqual(state(harness), "- [x] one\n- [ ] two|")
    }

    // MARK: Reporting

    @MainActor
    func testChangesAreReportedAsTheyAreMade() {
        let harness = editor("Hello|")
        var edits: [MarkdownEdit] = []
        harness.text.onEdit = { edits.append($0); return true }
        type(" world", in: harness)
        XCTAssertEqual(edits.count, 1)
        XCTAssertEqual(edits.last?.range, NSRange(location: 5, length: 0))
        XCTAssertEqual(edits.last?.replacement, " world")
        XCTAssertEqual(edits.last?.before, NSRange(location: 5, length: 0))
        XCTAssertEqual(edits.last?.after, NSRange(location: 11, length: 0))
        harness.text.deleteBackward(nil)
        XCTAssertEqual(edits.last?.range, NSRange(location: 10, length: 1))
        XCTAssertEqual(edits.last?.replacement, "")
        // A composition is not text until it is taken.
        harness.text.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        harness.text.setMarkedText("ni h", selectedRange: NSRange(location: 4, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(edits.count, 2)
        type("你好", in: harness)
        XCTAssertEqual(edits.count, 3)
        XCTAssertEqual(edits.last?.range, NSRange(location: 10, length: 0))
        XCTAssertEqual(edits.last?.replacement, "你好")
        XCTAssertEqual(harness.text.source, "Hello worl你好")
    }

    @MainActor
    func testARefusedChangeIsTakenBack() {
        let harness = editor("Hello|")
        harness.text.onEdit = { _ in false }
        type("!", in: harness)
        XCTAssertEqual(harness.text.source, "Hello")
    }

    @MainActor
    func testTextChangedElsewhereKeepsTheCaretWithItsText() {
        let harness = editor("First line\nSecond| line\nThird line")
        var edits = 0
        harness.text.onEdit = { _ in edits += 1; return true }
        harness.text.syncSource("A new first line\nSecond line\nThird line")
        XCTAssertEqual(state(harness), "A new first line\nSecond| line\nThird line")
        harness.text.syncSource("A new first line\nSecond line\nThird")
        XCTAssertEqual(state(harness), "A new first line\nSecond| line\nThird")
        XCTAssertEqual(edits, 0, "what comes from outside is not reported back")
    }

    static let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    static let figures = #"""
    # Formulas and diagrams

    Euler's identity $e^{i\pi} + 1 = 0$ sits in the line, and so does $\sqrt{x^2+y^2}$.

    $$
    \int_0^1 x^2\,dx = \frac{1}{3} \approx 0.333 \tag{1}
    $$

    ```math
    \sum_{k=1}^{n} k = \frac{n(n+1)}{2}
    ```

    ```mermaid
    flowchart LR
      A[Write] --> B{Review}
      B -->|ok| C[Ship]
      B -->|changes| A
      C --> D[Celebrate]
    ```

    ```mermaid
    classDiagram
      class Page {
        +String source
        +render() Figure
      }
      Page <|-- Diagram
    ```

    ```mermaid
    sequenceDiagram
      Alice->>Bob: Hello
      Bob-->>Alice: Hi
    ```

    A broken one: $\frac{a}{b$ and

    ```mermaid
    mindmap
      root
    ```

    End.
    """#

    static let sample = """
    # Heading one

    Some **bold** text, *italic*, ~~struck~~ and `code` here, with a [link](https://example.com) inside. 中文也可以，**注意：**这里是*斜体*。

    ## Lists

    - A bullet
    - Another with `code`
      - Nested bullet
        - Third level
    1. First
    2. Second
       continues here
    - [ ] a task
    - [x] done task

    > A quote that says something
    > over two lines.
    > > And one inside it.

    ```swift
    struct Point {
        var x = 0  // a comment
        let name = "p"
    }
    ```

    | Name | Value | Notes |
    |------|:-----:|------:|
    | a    | **1** | first |
    | b    | `x`   | second row with longer text |

    ---

    Text with <b>bold</b> and <kbd>⌘</kbd><kbd>K</kbd>, a footnote[^1] and a bare https://example.com link.

    Setext heading
    --------------

    [^1]: The footnote.
    """

    @MainActor
    func testTheCaretIsAsTallAsItsTextAndNotAsItsLine() throws {
        let source = "# Heading\n\nA paragraph of text.\n"
        let h = Harness(source, height: 400, focused: true)
        let manager = try XCTUnwrap(h.text.layoutManager)
        let origin = h.text.textContainerOrigin
        for needle in ["Head", "parag"] {
            let at = (source as NSString).range(of: needle).location + 2
            h.text.setSelectedRange(NSRange(location: at, length: 0))
            let fragment = manager.lineFragmentRect(forGlyphAt: manager.glyphIndexForCharacter(at: at), effectiveRange: nil)
                .offsetBy(dx: origin.x, dy: origin.y)
            // What the text system asks for: the whole line, with the room above and below the text.
            let caret = h.text.caretRect(for: NSRect(x: 100, y: fragment.minY, width: 1, height: fragment.height))
            XCTAssertLessThan(caret.height, fragment.height, needle)
            XCTAssertGreaterThan(caret.height, 12, needle)
            XCTAssertGreaterThanOrEqual(caret.minY, fragment.minY, needle)
            XCTAssertLessThanOrEqual(caret.maxY, fragment.maxY, needle)
        }
        // A heading's line is taller than a paragraph's, and so is its caret.
        h.text.setSelectedRange(NSRange(location: 4, length: 0))
        let first = manager.lineFragmentRect(forGlyphAt: manager.glyphIndexForCharacter(at: 4), effectiveRange: nil).offsetBy(dx: origin.x, dy: origin.y)
        let heading = h.text.caretRect(for: first)
        let at = (source as NSString).range(of: "parag").location
        h.text.setSelectedRange(NSRange(location: at, length: 0))
        let second = manager.lineFragmentRect(forGlyphAt: manager.glyphIndexForCharacter(at: at), effectiveRange: nil).offsetBy(dx: origin.x, dy: origin.y)
        XCTAssertGreaterThan(heading.height, h.text.caretRect(for: second).height + 6)
    }

    /// How long a long document takes to show and to type in: `DIF_MD_PERF=<lines>` (meaningful on a release build).
    /// What the view draws in `rect` (view points from the top left), as bytes to compare.
    @MainActor
    private func pixels(_ harness: Harness, in rect: NSRect) -> Data {
        harness.text.layoutManager?.ensureLayout(for: harness.text.textContainer!)
        harness.view.layoutSubtreeIfNeeded()
        guard let rep = harness.view.bitmapImageRepForCachingDisplay(in: rect) else { return Data() }
        harness.view.cacheDisplay(in: rect, to: rep)
        return rep.tiffRepresentation ?? Data()
    }

    /// The table box on the line that starts with `header`.
    @MainActor
    private func tableBox(_ harness: Harness, header: String) -> MarkdownBox? {
        let location = (harness.text.source as NSString).range(of: header).location
        guard location != NSNotFound else { return nil }
        return harness.text.textStorage?.attribute(.markdownBox, at: location, effectiveRange: nil) as? MarkdownBox
    }

    @MainActor
    func testThePageIsAsWideAsTheViewAndItsColumnIsInTheMiddle() {
        // Made at one width and shown at another, as the viewer's panel does.
        let harness = Harness("# Title\n\nSome text.", width: 860)
        XCTAssertEqual(harness.text.frame.width, harness.view.scrollView.contentSize.width, accuracy: 0.5)
        let column = harness.text.textContainer!.size.width
        XCTAssertEqual(harness.text.textContainerInset.width * 2 + column, 860, accuracy: 1.5, "the column is centred")
        harness.view.frame.size.width = 1300
        harness.view.layoutSubtreeIfNeeded()
        XCTAssertEqual(harness.text.frame.width, 1300, accuracy: 0.5)
        XCTAssertEqual(harness.text.textContainerInset.width * 2 + harness.text.textContainer!.size.width, 1300, accuracy: 1.5)
        harness.view.frame.size.width = 500
        harness.view.layoutSubtreeIfNeeded()
        XCTAssertEqual(harness.text.frame.width, 500, accuracy: 0.5)
        XCTAssertEqual(harness.text.textContainerInset.width, MarkdownTextView.margin, accuracy: 0.5)
    }

    /// SwiftUI gives a view it has just been handed no room at all for a moment: nothing is laid out for that.
    @MainActor
    func testAPageThatLosesItsRoomForAMomentKeepsItsLayout() throws {
        let view = MarkdownView(theme: MarkdownTheme(dark: true), metrics: MarkdownMetrics(codeSize: 12, codeFamily: "Menlo"), width: 700)
        view.textView.setSource("| A | B |\n|---|---|\n| some words that need a good part of the line | and as many again beside them |\n", base: nil, root: nil)
        let container = try XCTUnwrap(view.textView.textContainer)
        XCTAssertEqual(container.size.width, 700 - MarkdownTextView.margin * 2, "laid out for the room it is going to have")
        let table = try XCTUnwrap(view.textView.styler?.layout(ofTable: 0)), size = table.size
        view.setFrameSize(.zero)
        view.layoutSubtreeIfNeeded()
        XCTAssertEqual(container.size.width, 700 - MarkdownTextView.margin * 2)
        XCTAssertEqual(table.size, size)
        view.setFrameSize(NSSize(width: 400, height: 300))
        view.layoutSubtreeIfNeeded()
        XCTAssertEqual(container.size.width, 400 - MarkdownTextView.margin * 2)
        XCTAssertEqual(table.size.width, 400 - MarkdownTextView.margin * 2)
        XCTAssertGreaterThan(table.size.height, size.height)
    }

    @MainActor
    func testATableIsStillDrawnAfterTypingElsewhere() {
        let source = "| Platform | Language |\n|---|---|\n| macOS | Swift |\n| Linux | Rust |\n\nA paragraph."
        let harness = Harness(source, height: 500, focused: true)
        // The table, not the paragraph under it.
        let top = NSRect(x: 0, y: 0, width: 860, height: 140)
        let before = pixels(harness, in: top)
        harness.text.setSelectedRange(NSRange(location: (source as NSString).length, length: 0))
        type(" More.", in: harness)
        XCTAssertEqual(harness.text.source, source + " More.")
        XCTAssertEqual(pixels(harness, in: top), before, "the table looks as it did")
    }

    @MainActor
    func testATableKeptAcrossAnEditIsLaidOutAgainWhenTheWidthChanges() {
        let wide = (1...6).map { "A long heading number \($0)" }.joined(separator: " | ")
        let source = "| \(wide) |\n|" + String(repeating: "---|", count: 6) + "\n| " + (1...6).map { "cell \($0)" }.joined(separator: " | ") + " |\n\nA paragraph."
        let harness = Harness(source, width: 1200, height: 500, focused: true)
        harness.text.setSelectedRange(NSRange(location: (source as NSString).length, length: 0))
        type(" More.", in: harness)
        guard let wideBox = tableBox(harness, header: "| A long") else { return XCTFail("no table") }
        harness.view.frame.size.width = 600
        harness.view.layoutSubtreeIfNeeded()
        guard let narrowBox = tableBox(harness, header: "| A long") else { return XCTFail("no table") }
        let column = harness.text.textContainer!.size.width
        XCTAssertLessThan(narrowBox.size.width, wideBox.size.width, "laid out again")
        XCTAssertLessThanOrEqual(narrowBox.size.width, column + 0.5, "within the column")
    }

    @MainActor
    func testWhatChangedIsMarkedLeftOfTheColumn() {
        let harness = Harness("# Title\n\nKept.\n\nChanged.\n\nAdded.", width: 860, height: 400)
        let margin = NSRect(x: harness.text.textContainerInset.width - 20, y: 0, width: 16, height: 400)
        let plain = pixels(harness, in: margin)
        harness.text.changes = [MarkdownChange(lines: 4..<5, kind: .modified), MarkdownChange(lines: 6..<7, kind: .added)]
        harness.snapshot("changes")
        XCTAssertNotEqual(pixels(harness, in: margin), plain, "bars beside the changed blocks")
    }

    /// A table drawn as one hides its own lines: what changed in it is marked beside its row.
    @MainActor
    func testAChangedTableRowIsMarkedBesideItsRow() {
        let source = "Above.\n\n| Platform | Language |\n|---|---|\n| macOS | Swift |\n| Linux | Rust |\n| Windows | Rust |\n\nBelow."
        let harness = Harness(source, height: 500)
        guard let header = harness.text.markRect(2), let first = harness.text.markRect(4), let second = harness.text.markRect(5),
              let third = harness.text.markRect(6), let below = harness.text.lineRect(8) else { return XCTFail("no rows") }
        XCTAssertEqual(harness.text.markRect(3), header, "the delimiter is the header's")
        XCTAssertGreaterThan(header.height, 10)
        XCTAssertEqual(first.minY, header.maxY, accuracy: 0.5)
        XCTAssertEqual(second.minY, first.maxY, accuracy: 0.5)
        XCTAssertEqual(third.minY, second.maxY, accuracy: 0.5)
        XCTAssertLessThan(third.maxY, below.minY, "above what follows the table")

        func beside(_ row: NSRect) -> NSRect {
            let origin = harness.text.textContainerOrigin
            return harness.view.convert(NSRect(x: origin.x - 20, y: origin.y + row.minY + 2, width: 16, height: row.height - 4), from: harness.text)
        }
        let plain = [first, second, third].map { pixels(harness, in: beside($0)) }
        harness.text.changes = [MarkdownChange(lines: 5..<6, kind: .modified)]
        harness.snapshot("table-row-change")
        XCTAssertEqual(pixels(harness, in: beside(first)), plain[0])
        XCTAssertNotEqual(pixels(harness, in: beside(second)), plain[1], "a bar beside the changed row")
        XCTAssertEqual(pixels(harness, in: beside(third)), plain[2])

        // With a cell of it open, the table is still drawn, and its rows are marked beside them.
        harness.window.makeFirstResponder(harness.text)
        harness.text.editCell(table: 0, row: 2, column: 0, at: .end)
        XCTAssertNotNil(harness.text.cellEditor)
        XCTAssertEqual(harness.text.markRect(5)?.minY ?? 0, second.minY, accuracy: 0.5)
        // Opened by a match find is at, it shows as written and its lines are marked as any others.
        harness.window.makeFirstResponder(nil)
        settle()
        let match = (source as NSString).range(of: "Linux")
        harness.text.showMatches([match], current: match, reveal: true)
        XCTAssertNil(harness.text.cellEditor)
        XCTAssertEqual(harness.text.markRect(5), harness.text.lineRect(5))
    }

    @MainActor
    func testScrollingToALineKeepsItClearOfWhatCoversTheTop() {
        let source = (1...80).map { "Paragraph \($0)." }.joined(separator: "\n\n")
        let harness = Harness(source, height: 500)
        // In the window, the title bar and the viewer's header cover the top of the scroll view.
        harness.view.scrollView.automaticallyAdjustsContentInsets = false
        harness.view.scrollView.contentInsets = NSEdgeInsets(top: 60, left: 0, bottom: 0, right: 0)
        harness.view.layoutSubtreeIfNeeded()
        harness.text.scroll(toLine: 0, fraction: 0)
        XCTAssertEqual(harness.view.scrollView.contentView.bounds.minY, -60, accuracy: 0.5, "the top of the page, not 60 points into it")
        XCTAssertEqual(harness.text.topLinePosition().line, 0)
        harness.text.scroll(toLine: 40, fraction: 0)
        XCTAssertEqual(harness.text.topLinePosition().line, 40, "the line is the first that shows")
        let rect = harness.text.lineRect(40)!
        XCTAssertEqual(harness.view.scrollView.contentView.bounds.minY + 60, harness.text.textContainerOrigin.y + rect.minY, accuracy: 0.5)
    }

    @MainActor
    func testAPageScrolledToItsTopShowsItsStart() {
        // As the viewer's panel makes it: at one size, then put in a window and laid out at another.
        let view = MarkdownView(theme: MarkdownTheme(dark: true), metrics: MarkdownMetrics(codeSize: 12, codeFamily: nil))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 859, height: 861), styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.contentView = NSView(frame: NSRect(x: 0, y: 0, width: 859, height: 861))
        window.contentView?.addSubview(view)
        view.frame = NSRect(x: 0, y: 0, width: 859, height: 861)
        view.layoutSubtreeIfNeeded()
        view.textView.setSource("# Guide\n\nFirst paragraph.", base: nil, root: nil)
        view.textView.scroll(toLine: 0, fraction: 0)
        XCTAssertEqual(view.textView.frame.origin, .zero, "the text starts at the top of the clip view")
        XCTAssertEqual(view.scrollView.contentView.bounds.minY, 0)
        let heading = view.textView.lineRect(0)!.offsetBy(dx: 0, dy: view.textView.textContainerOrigin.y)
        XCTAssertTrue(view.scrollView.documentVisibleRect.contains(heading), "the heading shows")
    }

    /// The system shows the caret with a view of its own. An override of drawInsertionPoint(in:color:turnedOn:) makes
    /// AppKit draw it into the page on every blink instead, which held about 115 MB of graphics memory on macOS 27.
    @MainActor
    func testTheCaretIsTheSystemsOwnView() {
        let selector = #selector(NSTextView.drawInsertionPoint(in:color:turnedOn:))
        XCTAssertEqual(class_getMethodImplementation(MarkdownTextView.self, selector), class_getMethodImplementation(NSTextView.self, selector))
    }

    /// Nothing offers text to accept or rewrites what was typed: Tab moves list items here.
    @MainActor
    func testNothingSuggestsOrRewritesText() {
        let text = Harness("Some words").text
        XCTAssertEqual(text.inlinePredictionType, .no)
        XCTAssertFalse(text.isAutomaticTextCompletionEnabled)
        if #available(macOS 15.0, *) {
            XCTAssertEqual(text.writingToolsBehavior, .none)
            XCTAssertEqual(text.mathExpressionCompletionType, .no)
        }
    }

    @MainActor
    func testTheMatchFindIsAtOpensWhatHidesIt() {
        let source = "See [the guide](https://example.com/DiffCode) and DiffCode."
        let harness = Harness(source)
        XCTAssertTrue(isHidden("https://", in: harness))
        // Find is at a word in the link's address: the link shows as written, so the match can be seen.
        let inAddress = (source as NSString).range(of: "DiffCode")
        let inText = (source as NSString).range(of: "DiffCode", options: .backwards)
        harness.text.showMatches([inAddress, inText], current: inAddress, reveal: false)
        XCTAssertFalse(isHidden("https://", in: harness))
        // At a word in plain text: nothing to open.
        harness.text.showMatches([inAddress, inText], current: inText, reveal: false)
        XCTAssertTrue(isHidden("https://", in: harness))
        harness.text.showMatches([], current: nil, reveal: false)
        XCTAssertTrue(isHidden("https://", in: harness))
    }

    @MainActor
    func testTimings() throws {
        guard let wanted = ProcessInfo.processInfo.environment["DIF_MD_PERF"], let lines = Int(wanted) else {
            throw XCTSkip("set DIF_MD_PERF to a number of lines")
        }
        let block = """
        ## Section %d

        A paragraph with **bold**, *emphasis*, `code` and a [link](https://example.com/%d) that runs on for a while so \
        that it wraps over more than one line of the column it is shown in.

        - an item with `code`
        - [ ] a task
          1. nested one
          2. nested two

        ```swift
        let value = %d
        print(value)
        ```

        | Name | Value |
        |------|------:|
        | a    | %d    |

        > A quote of one line.

        """
        var source = ""
        var number = 0
        while source.split(separator: "\n", omittingEmptySubsequences: false).count < lines {
            number += 1
            source += block.replacingOccurrences(of: "%d", with: String(number)) + "\n"
        }
        func time(_ body: () -> Void) -> Double {
            let started = CACurrentMediaTime()
            body()
            return (CACurrentMediaTime() - started) * 1000
        }
        var harness: Harness!
        let shown = time {
            harness = Harness(source, height: 900, focused: true)
            harness.text.layoutManager?.ensureLayout(for: harness.text.textContainer!)
        }
        let h = harness!
        let length = (h.text.source as NSString).length
        func typing(at offset: Int) -> (mean: Double, slowest: Double) {
            h.text.setSelectedRange(NSRange(location: offset, length: 0))
            h.text.scrollRangeToVisible(h.text.selectedRange())
            var total = 0.0, slowest = 0.0
            for character in "typed here" {
                let taken = time {
                    h.text.insertText(String(character), replacementRange: NSRange(location: NSNotFound, length: 0))
                    h.text.layoutManager?.ensureLayout(forBoundingRect: h.text.visibleRect, in: h.text.textContainer!)
                    h.text.displayIfNeeded()
                }
                total += taken
                slowest = max(slowest, taken)
            }
            return (total / 10, slowest)
        }
        let middle = (h.text.source as NSString).range(of: "A paragraph", options: [], range: NSRange(location: length / 2, length: length / 2)).location
        let start = typing(at: (h.text.source as NSString).range(of: "A paragraph").location)
        let mid = typing(at: middle)
        let caret = time { h.text.setSelectedRange(NSRange(location: middle + 40, length: 0)) }
        print(String(format: "MDPERF lines=%d chars=%d show=%.0fms type@start mean=%.2f slowest=%.2f type@middle mean=%.2f slowest=%.2f caretmove=%.2f",
                     h.text.document.lines.count, length, shown, start.mean, start.slowest, mid.mean, mid.slowest, caret))
    }

    @MainActor
    func testSnapshots() throws {
        guard ProcessInfo.processInfo.environment["DIF_MD_SNAPSHOTS"] != nil else { throw XCTSkip("no snapshot folder given") }
        Harness(Self.sample).snapshot("sample-dark")
        Harness(Self.sample, dark: false).snapshot("sample-light")
        let readme = try String(contentsOf: Self.root.appendingPathComponent("README.md"), encoding: .utf8)
        let h = Harness(readme, width: 980, height: 1100, dark: false, base: Self.root, root: Self.root)
        h.snapshot("readme-1")
        h.scroll(to: 1000)
        h.snapshot("readme-2")
        h.scroll(to: 2000)
        h.snapshot("readme-3")
        h.scroll(to: 2900)
        h.snapshot("readme-4")
        Harness(readme, width: 980, height: 1100, dark: true, base: Self.root, root: Self.root).snapshot("readme-dark")
        // Formulas and diagrams (#42), and the source of one with the caret in it.
        Harness(Self.figures, width: 900, height: 1500, dark: false).snapshot("figures-light")
        Harness(Self.figures, width: 900, height: 1500, dark: true).snapshot("figures-dark")
        let inDiagram = Harness(Self.figures, width: 900, height: 900, focused: true)
        inDiagram.text.setSelectedRange(NSRange(location: (Self.figures as NSString).range(of: "[Ship]").location, length: 0))
        inDiagram.snapshot("figures-caret-diagram")
        // The caret in different things: what it is in shows as written.
        let source = Self.sample as NSString
        for (name, needle) in [("bold", "bold** text"), ("heading", "Lists"), ("code", "var x"), ("table", "| a "), ("link", "link](")] {
            let focused = Harness(Self.sample, height: 620, focused: true)
            focused.text.setSelectedRange(NSRange(location: source.range(of: needle).location + 2, length: 0))
            if name == "table" || name == "code" { focused.scroll(to: 480) }
            focused.snapshot("caret-" + name)
        }
    }

    @MainActor
    func testTheContextMenuLeadsWithTheLinkAndMarkdownsOwnItems() {
        let harness = editor("A [link](https://example.com) and more words.|")
        let text = harness.text
        text.onOutline = {}
        var opened: String?
        text.onOpenLink = { opened = $0 }
        let manager = text.layoutManager!, container = text.textContainer!
        manager.ensureLayout(for: container)
        let glyphs = manager.glyphRange(forCharacterRange: NSRange(location: 3, length: 4), actualCharacterRange: nil)
        let rect = manager.boundingRect(forGlyphRange: glyphs, in: container)
        let point = text.convert(NSPoint(x: rect.midX + text.textContainerOrigin.x, y: rect.midY + text.textContainerOrigin.y), to: nil)
        let event = NSEvent.mouseEvent(with: .rightMouseDown, location: point, modifierFlags: [], timestamp: 0,
                                       windowNumber: harness.window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        let items = Array((text.menu(for: event)?.items ?? []).prefix(10))
        XCTAssertEqual(items.map { $0.isSeparatorItem ? "-" : $0.title },
                       [L("Open Link", "打开链接"), L("Copy Link Address", "复制链接地址"), "-", L("Bold", "加粗"), L("Italic", "斜体"),
                        L("Strikethrough", "删除线"), L("Inline Code", "行内代码"), "-", L("Outline…", "大纲…"), "-"])
        func fire(_ index: Int) { _ = (items[index].target as AnyObject?)?.perform(items[index].action, with: items[index]) }
        fire(0)
        XCTAssertEqual(opened, "https://example.com")
        text.setSelectedRange(NSRange(location: 34, length: 4))
        fire(3)
        XCTAssertEqual(text.source, "A [link](https://example.com) and **more** words.")
    }

    @MainActor
    func testAPictureWrittenIntoItsReferenceShowsAndPathsStayInTheRepository() throws {
        XCTAssertEqual(MarkdownImages.repositoryPath("img/a.png", folder: "docs"), "docs/img/a.png")
        XCTAssertEqual(MarkdownImages.repositoryPath("./../a.png", folder: "docs"), "a.png")
        XCTAssertEqual(MarkdownImages.repositoryPath("/x//y.png", folder: "docs"), "x/y.png")
        XCTAssertNil(MarkdownImages.repositoryPath("../../a.png", folder: "docs"))

        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 3, pixelsHigh: 2, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                   isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:])).base64EncodedString()
        let harness = Harness("![dot](data:image/png;base64,\(png)) and ![web](https://example.com/a.png)")
        var sizes: [NSSize] = []
        var names: [String] = []
        harness.text.textStorage?.enumerateAttribute(.markdownBox, in: NSRange(location: 0, length: harness.text.textStorage?.length ?? 0)) { value, _, _ in
            guard let box = value as? MarkdownBox else { return }
            if case .image = box.content { sizes.append(box.size) }
            if case .placeholder(let name) = box.content { names.append(name) }
        }
        XCTAssertEqual(sizes, [NSSize(width: 3, height: 2)])
        // Pictures on the web are not fetched unless Settings says so: the name shows.
        XCTAssertEqual(names, ["web"])
    }

    // MARK: Formulas and diagrams (#42)

    /// The formulas the page draws, in order: the TeX, in brackets for one on its own.
    @MainActor
    private func formulas(_ harness: Harness) -> [String] {
        let storage = harness.text.textStorage!
        var found: [String] = []
        storage.enumerateAttribute(.markdownBox, in: NSRange(location: 0, length: storage.length)) { value, _, _ in
            guard let box = value as? MarkdownBox, case .formula(let tex, _, let block) = box.content else { return }
            found.append(block ? "[\(tex)]" : tex)
        }
        return found
    }

    @MainActor
    func testAFormulaIsDrawnUntilTheCaretGoesIntoItsSource() throws {
        let source = "Top $x^2$ and $e^{i\\pi}$\n\n$$\nx^2 \\tag{1}\n$$\n\n```math\n\\frac{a}{b}\n```\n\nEnd"
        let harness = Harness(source, height: 500, dark: false, focused: true)
        let text = harness.text
        text.setSelectedRange(NSRange(location: 0, length: 0))
        XCTAssertEqual(formulas(harness), ["x^2", "e^{i\\pi}", "[x^2 \\tag{1}]", "[\\frac{a}{b}]"])
        harness.snapshot("math")
        // A formula on its own is as wide as the column, so that its tag can stand at the right end.
        let storage = text.textStorage!
        let open = (source as NSString).range(of: "$$").location
        let box = try XCTUnwrap(storage.attribute(.markdownBox, at: open, effectiveRange: nil) as? MarkdownBox)
        XCTAssertEqual(box.size.width, text.textContainer!.size.width, accuracy: 1)
        // Down from above: the start of the formula's source, which shows, the formula drawn under it as it is typed.
        text.moveDown(nil)
        text.moveDown(nil)
        XCTAssertEqual(state(harness), "Top $x^2$ and $e^{i\\pi}$\n\n$$\n|x^2 \\tag{1}\n$$\n\n```math\n\\frac{a}{b}\n```\n\nEnd")
        XCTAssertEqual(formulas(harness), ["x^2", "e^{i\\pi}", "[\\frac{a}{b}]"])
        let preview = try XCTUnwrap(text.previewRect(4), "the formula under its source")
        let panel = try XCTUnwrap(text.lineRect(4))
        XCTAssertGreaterThan(preview.minY, panel.minY + 10, "under the closing fence, outside the panel")
        type("y+", in: harness)
        XCTAssertEqual(state(harness), "Top $x^2$ and $e^{i\\pi}$\n\n$$\ny+|x^2 \\tag{1}\n$$\n\n```math\n\\frac{a}{b}\n```\n\nEnd")
        harness.snapshot("math-preview")
        // Out of it, it is drawn again.
        text.moveDown(nil)
        text.moveDown(nil)
        XCTAssertEqual(formulas(harness), ["x^2", "e^{i\\pi}", "[y+x^2 \\tag{1}]", "[\\frac{a}{b}]"])
        // Up from below: the end of the fence's source.
        text.setSelectedRange(NSRange(location: (text.source as NSString).length, length: 0))
        text.moveUp(nil)
        text.moveUp(nil)
        XCTAssertTrue(state(harness).hasSuffix("```math\n\\frac{a}{b}|\n```\n\nEnd"), state(harness))
        // A formula in a line shows as written while the caret is in it.
        text.setSelectedRange(NSRange(location: 5, length: 0))
        XCTAssertEqual(formulas(harness), ["e^{i\\pi}", "[y+x^2 \\tag{1}]", "[\\frac{a}{b}]"])
    }

    @MainActor
    func testAChangedLineOfAFormulaIsMarkedBesideIt() throws {
        let harness = Harness("Above.\n\n$$\nx^2\n$$\n\nBelow.", height: 300, dark: false)
        let text = harness.text
        text.layoutManager?.ensureLayout(for: text.textContainer!)
        let figure = try XCTUnwrap(text.lineRect(2))
        XCTAssertGreaterThan(figure.height, 20)
        for line in 2..<5 { XCTAssertEqual(text.markRect(line), figure, "line \(line)") }
        XCTAssertEqual(text.markRect(6), text.lineRect(6))
    }

    @MainActor
    func testAFormulaThatCannotBeReadSaysWhy() throws {
        let harness = Harness("A $\\frac{a}{b$ b\n\n$$\n\\left( x\n$$", height: 300, dark: false)
        let storage = harness.text.textStorage!
        var errors: [String] = []
        storage.enumerateAttribute(.markdownBox, in: NSRange(location: 0, length: storage.length)) { value, _, _ in
            guard let figure = (value as? MarkdownBox)?.figure, case .error(let message, let source, let block) = figure.kind else { return }
            errors.append("\(block) \(source) \(!message.isEmpty)")
        }
        XCTAssertEqual(errors, ["false $\\frac{a}{b$ true", "true \\left( x true"])
        harness.snapshot("math-errors")
    }

    // MARK: Tables edited where they are drawn (#42)

    /// The middle of a cell's text, in the view.
    @MainActor
    private func cellPoint(_ harness: Harness, row: Int, column: Int, table: Int = 0) -> NSPoint? {
        let text = harness.text
        text.layoutManager?.ensureLayout(for: text.textContainer!)
        guard let (rect, layout) = text.tableFrame(table) else { return nil }
        let cell = layout.textRect(.init(row: row, column: column))
        return NSPoint(x: rect.minX + cell.midX, y: rect.minY + cell.midY)
    }

    @MainActor
    private func click(_ harness: Harness, at point: NSPoint, right: Bool = false) -> NSEvent {
        let location = harness.text.convert(point, to: nil)
        return NSEvent.mouseEvent(with: right ? .rightMouseDown : .leftMouseDown, location: location, modifierFlags: [], timestamp: 0,
                                  windowNumber: harness.window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
    }

    @MainActor
    private func typeInCell(_ string: String, in harness: Harness) {
        guard let editor = harness.text.cellEditor else { return XCTFail("no cell open") }
        for character in string { editor.insertText(String(character), replacementRange: NSRange(location: NSNotFound, length: 0)) }
    }

    /// Lets what the page does after a key (opening the cell the caret went into) happen.
    @MainActor
    private func settle() { RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.05)) }

    @MainActor
    func testACellIsTypedInWhereTheTableIsDrawn() throws {
        let source = "| Name | Count |\n|---|---|\n| apple | 3 |\n\nAfter."
        let harness = Harness(source, height: 400, focused: true)
        let text = harness.text
        let point = try XCTUnwrap(cellPoint(harness, row: 1, column: 0))
        text.mouseDown(with: click(harness, at: point))
        let editor = try XCTUnwrap(text.cellEditor, "a click in a cell opens it")
        XCTAssertTrue(harness.window.firstResponder === editor)
        XCTAssertNotNil(tableBox(harness, header: "| Name"), "the table is still drawn as a table")
        XCTAssertEqual(editor.string, "apple")
        editor.setSelectedRange(NSRange(location: 5, length: 0))
        // A space and then a word: the space stays, though the cell leaves out spaces at its ends.
        typeInCell("s pie", in: harness)
        XCTAssertEqual(text.source, "| Name | Count |\n|---|---|\n| apples pie | 3 |\n\nAfter.")
        // A pipe stays in the cell.
        typeInCell("|", in: harness)
        XCTAssertEqual(text.source, "| Name | Count |\n|---|---|\n| apples pie\\| | 3 |\n\nAfter.")
        XCTAssertEqual(editor.string, "apples pie\\|")
        // The field stands over the cell, inside the table.
        let (table, _) = try XCTUnwrap(text.tableFrame(0))
        XCTAssertTrue(table.contains(editor.frame), "\(editor.frame) in \(table)")
        harness.snapshot("table-cell-editing")
        // Backspace at the start takes nothing: cells are not joined.
        editor.setSelectedRange(NSRange(location: 0, length: 0))
        editor.deleteBackward(nil)
        XCTAssertEqual(text.source, "| Name | Count |\n|---|---|\n| apples pie\\| | 3 |\n\nAfter.")
    }

    @MainActor
    func testAnEmptyCellTakesTextWithASpaceEitherSide() throws {
        let harness = Harness("| A | B |\n|---|---|\n| 1 ||", height: 400, focused: true)
        harness.text.editCell(table: 0, row: 1, column: 1, at: .end)
        typeInCell("x", in: harness)
        XCTAssertEqual(harness.text.source, "| A | B |\n|---|---|\n| 1 | x |")
        typeInCell("y", in: harness)
        XCTAssertEqual(harness.text.source, "| A | B |\n|---|---|\n| 1 | xy |")
        XCTAssertEqual(harness.text.cellEditor?.string, "xy")
    }

    @MainActor
    func testTabAndReturnGoFromCellToCellAndMakeRowsPastTheLast() throws {
        let harness = Harness("| Fruit | Count |\n|---|---|\n| apple | 3 |\n\nAfter.", height: 400, focused: true)
        let text = harness.text
        text.editCell(table: 0, row: 1, column: 1, at: .end)
        let editor = try XCTUnwrap(text.cellEditor)
        editor.insertTab(nil)
        XCTAssertEqual(text.source, "| Fruit | Count |\n|---|---|\n| apple | 3 |\n|       |       |\n\nAfter.", "a row past the last")
        typeInCell("kiwi", in: harness)
        editor.insertTab(nil)
        typeInCell("7", in: harness)
        // Into the cells of spaces, a space after the pipe; the rest of the spaces stay.
        XCTAssertEqual(text.source, "| Fruit | Count |\n|---|---|\n| apple | 3 |\n| kiwi      | 7      |\n\nAfter.")
        // Shift-Tab: the cell before, its caret at the end.
        editor.insertBacktab(nil)
        XCTAssertEqual(text.cellEditor?.string, "kiwi")
        XCTAssertEqual(text.editedCell?.row, 2)
        XCTAssertEqual(text.editedCell?.column, 0)
        // Return: the cell below; past the last row, a new row in the same column.
        text.editCell(table: 0, row: 0, column: 1, at: .end)
        editor.insertNewline(nil)
        XCTAssertEqual(text.editedCell?.row, 1)
        XCTAssertEqual(text.cellEditor?.string, "3")
    }

    @MainActor
    func testTheArrowsGoIntoATableAndOutOfIt() throws {
        let source = "Above\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\nBelow"
        let harness = Harness(source, height: 400, focused: true)
        let text = harness.text
        text.setSelectedRange(NSRange(location: 5, length: 0))
        for _ in 0..<3 where text.cellEditor == nil {
            text.moveDown(nil)
            settle()
        }
        let editor = try XCTUnwrap(text.cellEditor, "down from above opens the first row")
        XCTAssertEqual(text.editedCell?.row, 0)
        XCTAssertTrue(harness.window.firstResponder === editor)
        XCTAssertNotNil(tableBox(harness, header: "| A"), "still drawn as a table")
        editor.moveDown(nil)
        XCTAssertEqual(text.editedCell?.row, 1)
        // Out of the last row: onto the line with text below, not the blank line (text there would be a row).
        text.cellEditor?.moveDown(nil)
        XCTAssertNil(text.cellEditor)
        XCTAssertTrue(harness.window.firstResponder === text)
        let below = (source as NSString).range(of: "Below").location
        XCTAssertEqual(text.document.lineIndex(at: text.selectedRange().location), text.document.lineIndex(at: below))
        // And back up: the last row.
        for _ in 0..<3 where text.cellEditor == nil {
            text.moveUp(nil)
            settle()
        }
        XCTAssertEqual(text.editedCell?.row, 1)
        // Right at the end of the last cell: out after the table; left at the start of the first: out before it.
        text.editCell(table: 0, row: 0, column: 0, at: .start)
        text.cellEditor?.moveLeft(nil)
        XCTAssertNil(text.cellEditor)
        XCTAssertEqual(text.selectedRange().location, 5, "the end of the line above")
        XCTAssertEqual(text.source, source)
    }

    @MainActor
    func testDownFromATableAtTheEndMakesRoomForAParagraph() throws {
        let harness = Harness("| A |\n|---|\n| 1 |", height: 400, focused: true)
        let text = harness.text
        text.editCell(table: 0, row: 1, column: 0, at: .end)
        text.cellEditor?.moveDown(nil)
        XCTAssertNil(text.cellEditor)
        XCTAssertEqual(text.source, "| A |\n|---|\n| 1 |\n\n")
        XCTAssertEqual(text.selectedRange(), NSRange(location: (text.source as NSString).length, length: 0))
        XCTAssertTrue(harness.window.firstResponder === text)
    }

    @MainActor
    func testReturnInTheSourceOfADiagramOrAFormulaStaysThere() throws {
        // Found in the app: Return mid-source sent the caret to the end of the source, and what was typed next went there.
        for (source, line, typed, expected) in [
            ("Top\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\nEnd", "flowchart LR", "  B --> C", "flowchart LR\n  B --> C\n  A --> B\n```"),
            ("Top\n\n$$\na = b \\\\\nc = d\n$$\n\nEnd", "a = b \\\\", "x = y \\\\", "a = b \\\\\nx = y \\\\\nc = d\n$$"),
        ] {
            let harness = Harness(source, height: 600, focused: true)
            let text = harness.text
            let found = (source as NSString).range(of: line)
            text.setSelectedRange(NSRange(location: found.location, length: 0))
            text.setSelectedRange(NSRange(location: NSMaxRange(found), length: 0))
            XCTAssertEqual(text.selectedRange().location, NSMaxRange(found), "the caret is in the source, which shows")
            text.insertNewline(nil)
            XCTAssertEqual(text.selectedRange().location, NSMaxRange(found) + 1, source)
            text.insertText(typed, replacementRange: NSRange(location: NSNotFound, length: 0))
            XCTAssertTrue(text.source.contains(expected), text.source)
        }
    }

    @MainActor
    func testOutOfATableIntoTheNextTableOrAFormula() throws {
        // As `left_and_right_out_of_a_table_go_past_its_blank_lines_or_make_room` in the Rust view.
        let harness = Harness("| A |\n|---|\n| 1 |\n\n$$\nx^2\n$$", height: 400, focused: true)
        let text = harness.text
        text.editCell(table: 0, row: 1, column: 0, at: .end)
        text.cellEditor?.moveRight(nil)
        XCTAssertNil(text.cellEditor)
        let formula = (text.source as NSString).range(of: "x^2").location
        XCTAssertEqual(text.selectedRange(), NSRange(location: formula, length: 0), "the formula's source, from its start")
        let two = Harness("| A |\n|---|\n| 1 |\n\n| B |\n|---|\n| 2 |", height: 400, focused: true)
        two.text.editCell(table: 0, row: 1, column: 0, at: .end)
        two.text.cellEditor?.moveRight(nil)
        settle()
        XCTAssertEqual(two.text.editedCell.map { [$0.table, $0.row, $0.column] }, [1, 0, 0], "the next table's first cell")
        two.text.cellEditor?.moveLeft(nil)
        settle()
        XCTAssertEqual(two.text.editedCell.map { [$0.table, $0.row, $0.column] }, [0, 1, 0], "back into the last cell of the first")
    }

    @MainActor
    func testTheMenuOfACellPutsInAndTakesOutRowsAndColumns() throws {
        let harness = Harness("| N | C |\n|---|---|\n| a | 1 |", height: 400, focused: true)
        let text = harness.text
        let point = try XCTUnwrap(cellPoint(harness, row: 1, column: 0))
        let menu = try XCTUnwrap(text.menu(for: click(harness, at: point, right: true)))
        XCTAssertEqual(text.cellEditor?.string, "a", "a right click opens the cell")
        let titles = menu.items.map { $0.isSeparatorItem ? "-" : $0.title }
        XCTAssertEqual(Array(titles.prefix(16)), [
            L("Bold", "加粗"), L("Italic", "斜体"), L("Strikethrough", "删除线"), L("Inline Code", "行内代码"), "-",
            L("Insert Row Above", "在上方插入行"), L("Insert Row Below", "在下方插入行"), L("Insert Column Left", "在左侧插入列"),
            L("Insert Column Right", "在右侧插入列"), L("Delete Row", "删除行"), L("Delete Column", "删除列"), "-",
            L("Align Left", "左对齐"), L("Align Center", "居中对齐"), L("Align Right", "右对齐"), "-",
        ])
        func fire(_ title: String) {
            guard let item = text.cellMenu(base: nil).items.first(where: { $0.title == title }) else { return XCTFail("no \(title)") }
            _ = (item.target as AnyObject?)?.perform(item.action, with: item)
        }
        fire(L("Insert Column Right", "在右侧插入列"))
        XCTAssertEqual(text.source, "| N |  | C |\n|---| --- |---|\n| a |  | 1 |")
        XCTAssertEqual(text.editedCell?.column, 1, "the field went into the new cell")
        typeInCell("z", in: harness)
        XCTAssertEqual(text.source, "| N |  | C |\n|---| --- |---|\n| a | z | 1 |")
        fire(L("Align Center", "居中对齐"))
        XCTAssertEqual(text.source, "| N |  | C |\n|---| :-: |---|\n| a | z | 1 |", "as long as the delimiter cell was")
        fire(L("Delete Column", "删除列"))
        XCTAssertEqual(text.source, "| N | C |\n|---|---|\n| a | 1 |")
        text.cellEditor?.selectAll(nil)
        fire(L("Bold", "加粗"))
        XCTAssertEqual(text.source, "| N | C |\n|---|---|\n| **a** | 1 |")
        XCTAssertEqual(text.cellEditor?.string, "**a**", "the field shows the markers")
    }

    @MainActor
    func testTheFieldFollowsItsTextWhenItChangesElsewhere() throws {
        let harness = Harness("| N | C |\n|---|---|\n| a | 1 |", height: 400, focused: true)
        let text = harness.text
        text.editCell(table: 0, row: 1, column: 1, at: .end)
        // An undo, say: the text of the cell comes back changed.
        text.syncSource("| N | C |\n|---|---|\n| a | 12 |")
        XCTAssertEqual(text.cellEditor?.string, "12")
        // The cell taken away: the field closes and the page has the keyboard.
        text.syncSource("Plain text")
        XCTAssertNil(text.cellEditor)
        XCTAssertTrue(harness.window.firstResponder === text)
    }
}
