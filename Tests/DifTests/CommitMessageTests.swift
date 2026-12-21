import XCTest
@testable import DifKit

/// A commit's message as it reads in its card and the 信息 tab (#129); the same cases as
/// `windows/crates/ui/src/commit_message.rs`.
final class CommitMessageTests: XCTestCase {
    /// The reporter's message, its title line left out as the card's body is.
    private let body = "1. Driver layer\n   - reuse the TCP check\n   - split UDP and TCP\n2. IP layer\n\nResults:\n- 12 packets"

    /// Each line as `level marker|text`, with the styled stretches in brackets: `*b*` bold, `/i/` italic, `` `c` ``
    /// code, `<l>` link.
    private func shown(_ message: String) -> [String] {
        CommitMessage.render(message).map { line in
            let units = Array(line.text.utf16)
            var text = ""
            for p in line.pieces {
                let s = String(decoding: units[p.shown], as: UTF16.self)
                if p.style.contains(.bold) { text += "*\(s)*" }
                else if p.style.contains(.italic) { text += "/\(s)/" }
                else if p.style.contains(.code) { text += "`\(s)`" }
                else if p.style.contains(.link) { text += "<\(s)>" }
                else { text += s }
            }
            let heading = line.heading > 0 ? "h\(line.heading) " : ""
            return "\(line.level) \(line.marker ?? "")|\(heading)\(text)"
        }
    }

    func testListsNestByTheirIndentation() {
        XCTAssertEqual(shown(body), ["1 1.|Driver layer", "2 ◦|reuse the TCP check", "2 ◦|split UDP and TCP", "1 2.|IP layer",
                                     "0 |", "0 |Results:", "1 •|12 packets"])
        XCTAssertEqual(shown("- one\n  carried on\n    - two\n      - three"), ["1 •|one", "1 |carried on", "2 ◦|two", "3 ▪|three"])
        XCTAssertEqual(shown("* star\n+ plus\n3) third"), ["1 •|star", "1 •|plus", "1 3)|third"])
        // A task's box shows as written.
        XCTAssertEqual(shown("- [x] done"), ["1 •|[x] done"])
    }

    func testBoldItalicCodeLinksAndHeadingsShowAsSuch() {
        XCTAssertEqual(shown("**bold** and *italic* or _this_"), ["0 |*bold* and /italic/ or /this/"])
        XCTAssertEqual(shown("run `cargo test` now"), ["0 |run `cargo test` now"])
        XCTAssertEqual(shown("see [the guide](https://example.com/guide) first"), ["0 |see <the guide> first"])
        XCTAssertEqual(shown("# Title\n### Smaller ###"), ["0 |h1 Title", "0 |h3 Smaller"])
        XCTAssertEqual(shown("- **bold** in a list"), ["1 •|*bold* in a list"])
    }

    func testWhatIsNotMarkdownStaysAsWritten() {
        // Underscores inside a word and lone asterisks are text, as CommonMark has them.
        XCTAssertEqual(shown("rename snake_case_name and a * b * c"), ["0 |rename snake_case_name and a * b * c"])
        XCTAssertEqual(shown("2 * 3 = 6, file_name_here.rs"), ["0 |2 * 3 = 6, file_name_here.rs"])
        // Indentation, quotes, code, tables, pictures and HTML.
        XCTAssertEqual(shown("  two spaces in"), ["0 |  two spaces in"])
        XCTAssertEqual(shown("> quoted **text**"), ["0 |> quoted **text**"])
        XCTAssertEqual(shown("Text\n\n    indented code :bug:"), ["0 |Text", "0 |", "0 |    indented code :bug:"])
        XCTAssertEqual(shown("```\n**not bold**\n```"), ["0 |```", "0 |**not bold**", "0 |```"])
        XCTAssertEqual(shown("| a | b |\n|---|---|\n| 1 | 2 |"), ["0 || a | b |", "0 ||---|---|", "0 || 1 | 2 |"])
        XCTAssertEqual(shown("![a picture](p.png) and <b>html</b>"), ["0 |![a picture](p.png) and <b>html</b>"])
        // Underlined headings and rules are lines as written.
        XCTAssertEqual(shown("Title\n=====\n\n---"), ["0 |Title", "0 |=====", "0 |", "0 |---"])
    }

    func testEmojiShortcodesShowAsEmojiButInCode() {
        XCTAssertEqual(shown(":sparkles: **new** :bug: `:bug:`"), ["0 |✨ *new* 🐛 `:bug:`"])
        XCTAssertEqual(shown("- :white_check_mark: done"), ["1 •|✅ done"])
    }

    func testWhatIsSelectedIsCopiedAsWritten() {
        let message = "Fix **the** `parser` :bug:\n- [a link](https://example.com) here\n\n## Notes"
        let lines = CommitMessage.render(message)
        func copy(_ from: (Int, Int), _ to: (Int, Int)) -> String { CommitMessage.sourceText(message, lines: lines, from: from, to: to) }
        func offset(_ line: Int, _ of: String) -> Int {
            let text = lines[line].text
            return text.utf16.distance(from: text.utf16.startIndex, to: text.range(of: of)!.lowerBound.samePosition(in: text.utf16)!)
        }
        // All of it.
        let last = lines.count - 1
        XCTAssertEqual(copy((0, 0), (last, lines[last].length)), message)
        // A bold word whole comes with its markers; part of it without.
        let bold = offset(0, "the")
        XCTAssertEqual(copy((0, bold), (0, bold + 3)), "**the**")
        XCTAssertEqual(copy((0, bold + 1), (0, bold + 3)), "he**")
        XCTAssertEqual(copy((0, bold + 1), (0, bold + 2)), "h")
        // The emoji is its shortcode.
        let emoji = offset(0, "🐛")
        XCTAssertEqual(copy((0, emoji), (0, lines[0].length)), ":bug:")
        // A whole line comes with its list marker; the link's address comes with the link's text.
        XCTAssertEqual(copy((1, 0), (1, lines[1].length)), "- [a link](https://example.com) here")
        XCTAssertEqual(copy((1, 0), (1, 6)), "[a link](https://example.com)")
        XCTAssertEqual(copy((1, 0), (2, 0)), "- [a link](https://example.com) here\n")
        XCTAssertEqual(copy((0, emoji), (1, 1)), ":bug:\n- [a")
        // Backwards is the same.
        XCTAssertEqual(copy((1, 1), (0, emoji)), ":bug:\n- [a")
        XCTAssertEqual(copy((3, 0), (3, 5)), "## Notes")
    }

    /// What the text view puts on the pasteboard: the selection as written, the markers of whole lines included.
    @MainActor
    func testTheTextViewCopiesTheMessageAsWritten() {
        let message = "perf(net): faster checks\n" + body
        let view = CommitMessageTextView.make(selectable: true)
        XCTAssertTrue(view.show(message, size: 12))
        let shown = view.string as NSString
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("DiffCode-test-\(UUID().uuidString)"))
        defer { pasteboard.releaseGlobally() }
        func copied(_ range: NSRange) -> String? {
            view.setSelectedRange(range)
            XCTAssertTrue(view.writeSelection(to: pasteboard, types: [.string]))
            return pasteboard.string(forType: .string)
        }
        // A word: just it. From "Driver" to the end of "split UDP and TCP": whole lines, with their markers.
        XCTAssertEqual(copied(shown.range(of: "Driver")), "Driver")
        let start = shown.range(of: "Driver").location
        let end = NSMaxRange(shown.range(of: "split UDP and TCP"))
        XCTAssertEqual(copied(NSRange(location: start, length: end - start)), "1. Driver layer\n   - reuse the TCP check\n   - split UDP and TCP")
        XCTAssertEqual(copied(shown.range(of: "UDP and TCP\n")), "UDP and TCP\n")
        // The whole of it, as Select All and Copy give it.
        view.selectAll(nil)
        XCTAssertTrue(view.writeSelection(to: pasteboard, types: [.string]))
        XCTAssertEqual(pasteboard.string(forType: .string), message)
        // Shown again, the same message lays nothing out again; another one does.
        XCTAssertFalse(view.show(message, size: 12))
        XCTAssertTrue(view.show("Other", size: 12))
    }

    func testALongMessageIsReadInOnePass() {
        let message = String(repeating: "- **point** with `code`\n", count: 20_000)
        let start = Date()
        XCTAssertEqual(CommitMessage.render(message).count, 20_001)
        XCTAssertLessThan(Date().timeIntervalSince(start), 5)
    }
}
