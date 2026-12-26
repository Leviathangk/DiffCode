import AppKit
import XCTest
@testable import DifKit

/// What a page that is only read does not hold: data written into references, and the rest of lines far too long.
final class MarkdownExcerptTests: XCTestCase {
    /// Letters of base64, other ones for another `seed`, after a start they all have in common, as pictures have.
    private func data(_ length: Int, seed: UInt64 = 1) -> String {
        let letters = Array("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".utf8)
        var state = seed &* 0x9E37_79B9_7F4A_7C15 | 1
        var result = Array("iVBORw0KGgoAAAANSUhEUgAA".utf8)
        while result.count < length {
            state ^= state << 13
            state ^= state >> 7
            state ^= state << 17
            result.append(letters[Int(state % 64)])
        }
        return String(decoding: result.prefix(length), as: UTF8.self)
    }

    private func whole(_ excerpt: MarkdownExcerpt, _ part: NSRange? = nil) -> String {
        let page = excerpt.text as NSString
        return excerpt.whole(part ?? NSRange(location: 0, length: page.length), of: page)
    }

    func testWhatIsNotFarTooLongStaysAsItIs() {
        XCTAssertNil(MarkdownExcerpt([]))
        XCTAssertNil(MarkdownExcerpt(["# Title", "", "Text."]))
        // The longest line of a file that can be edited, all data.
        let head = "![a](data:image/png;base64,"
        let editable = head + data(TextEditing.maxLineBytes - head.count - 1) + ")"
        XCTAssertEqual(editable.utf8.count, TextEditing.maxLineBytes)
        XCTAssertNil(MarkdownExcerpt([editable]))
        // Long, but no longer than the page can show.
        XCTAssertNil(MarkdownExcerpt([String(repeating: "长 line ", count: 7000)]))
        // An icon's few bytes are no reason to touch a line either.
        XCTAssertNil(MarkdownExcerpt(["![a](data:image/png;base64,\(data(900))) " + String(repeating: "word ", count: 2000)]))
    }

    func testDataHasANameAndTheRestStays() throws {
        let picture = data(20_000)
        let lines = ["# 标题", "", "前 ![图](data:image/png;base64,\(picture)) 后", "", "- end"]
        let excerpt = try XCTUnwrap(MarkdownExcerpt(lines))
        let shown = excerpt.text.components(separatedBy: "\n")
        XCTAssertEqual(shown.count, lines.count, "every line stays where it is")
        XCTAssertEqual(shown.enumerated().filter { $0.offset != 2 }.map(\.element), ["# 标题", "", "", "- end"])
        let gap = try XCTUnwrap(excerpt.gaps.first)
        XCTAssertEqual(excerpt.gaps.count, 1)
        XCTAssertEqual(shown[2], "前 ![图](data:image/png;base64,\(gap.shown)) 后")
        XCTAssertLessThan(gap.shown.count, 40)
        XCTAssertTrue(gap.shown.hasPrefix("iVBORw0KGgoAAAAN…"), gap.shown)
        XCTAssertEqual(excerpt.data, [gap.shown: picture])
        XCTAssertEqual((excerpt.text as NSString).substring(with: NSRange(location: gap.offset, length: gap.shownLength)), gap.shown)
        XCTAssertEqual(whole(excerpt), lines.joined(separator: "\n"))
        // A part that ends inside the name is the part as it shows; one from before it to after it has the data.
        let page = excerpt.text as NSString
        let inside = NSRange(location: 0, length: gap.offset + 5)
        XCTAssertEqual(whole(excerpt, inside), page.substring(with: inside))
        let around = NSRange(location: gap.offset - 1, length: gap.shownLength + 2)
        XCTAssertEqual(whole(excerpt, around), "," + picture + ")")
    }

    func testANameGoesByAllOfTheData() throws {
        let one = data(9000, seed: 1), other = data(9000, seed: 2)
        XCTAssertEqual(one.prefix(24), other.prefix(24))
        let excerpt = try XCTUnwrap(MarkdownExcerpt([one, other, one].map { "![](data:image/png;base64,\($0))" }))
        XCTAssertEqual(excerpt.gaps.map(\.line), [0, 1, 2])
        XCTAssertEqual(excerpt.gaps[0].shown, excerpt.gaps[2].shown)
        XCTAssertNotEqual(excerpt.gaps[0].shown, excerpt.gaps[1].shown)
        XCTAssertEqual(excerpt.data[excerpt.gaps[1].shown], other)
        XCTAssertEqual(whole(excerpt).components(separatedBy: "\n").count, 3)
    }

    /// The name is read as the address's end wherever a picture can be written.
    func testEveryWayToWriteAPictureIsRead() throws {
        let picture = data(7000)
        let address = "data:image/png;base64,\(picture)"
        let excerpt = try XCTUnwrap(MarkdownExcerpt([
            "![one](\(address)) and ![two](<\(address)> \"title\")", "",
            "![three][image1]", "",
            "| a | b |", "|---|---|", "| ![four](\(address)) | ![five](\(address)) |", "",
            "[image1]: <\(address)>",
        ]))
        XCTAssertEqual(excerpt.gaps.map(\.line), [0, 0, 6, 6, 8])
        let short = "data:image/png;base64," + excerpt.gaps[0].shown
        let document = MarkdownDocument.parse(Array(excerpt.text.utf16))
        XCTAssertEqual(document.spans.filter { $0.kind == .image }.map(\.url), Array(repeating: short, count: 5))
        XCTAssertEqual(document.tables.count, 1)
    }

    func testALineFarTooLongEndsInDots() throws {
        let line = String(repeating: "{\"名称\":\"甲乙😀\"},", count: 20_000)
        let excerpt = try XCTUnwrap(MarkdownExcerpt(["```json", line, "```"]))
        let shown = excerpt.text.components(separatedBy: "\n")
        XCTAssertEqual(shown.count, 3)
        XCTAssertEqual(shown[2], "```")
        XCTAssertTrue(shown[1].hasSuffix(" …"))
        XCTAssertLessThanOrEqual(shown[1].utf16.count, MarkdownExcerpt.longestLine + 2)
        XCTAssertGreaterThan(shown[1].utf16.count, MarkdownExcerpt.longestLine - 2)
        XCTAssertTrue(line.hasPrefix(String(shown[1].dropLast(2))), "not in the middle of a character")
        XCTAssertEqual(whole(excerpt), "```json\n" + line + "\n```")
        XCTAssertTrue(excerpt.data.isEmpty)
    }

    func testACutDoesNotGoThroughACharacterOrAName() throws {
        // A character of two units at every place the cut can fall on.
        for shift in 0..<3 {
            let line = String(repeating: "x", count: shift) + String(repeating: "😀", count: 40_000)
            let excerpt = try XCTUnwrap(MarkdownExcerpt([line]))
            XCTAssertFalse(excerpt.text.contains("\u{FFFD}"))
            XCTAssertEqual(whole(excerpt), line)
        }
        // A name that would lie across the end of what is shown; it goes, with its data, into the rest of the line.
        let head = "![a](data:image/png;base64,"
        let line = String(repeating: "w", count: MarkdownExcerpt.longestLine - head.count - 9) + head + data(5000) + ") behind it"
        let excerpt = try XCTUnwrap(MarkdownExcerpt([line]))
        XCTAssertEqual(excerpt.gaps.count, 1)
        XCTAssertTrue(excerpt.data.isEmpty)
        XCTAssertTrue(excerpt.text.hasSuffix(";base64, …"), String(excerpt.text.suffix(30)))
        XCTAssertEqual(whole(excerpt), line)
        // One before it stays, and what comes after it is counted from the right place.
        let both = head + data(9000) + ") " + String(repeating: "一二三四", count: 20_000)
        let second = try XCTUnwrap(MarkdownExcerpt([both]))
        XCTAssertEqual(second.gaps.count, 2)
        XCTAssertEqual(second.data.count, 1)
        XCTAssertEqual(whole(second), both)
    }

    func testManyLongLinesShareWhatThereIsRoomFor() throws {
        let lines = (0..<30).map { "\($0) " + String(repeating: "abcd ", count: 12_000) }
        let excerpt = try XCTUnwrap(MarkdownExcerpt(lines))
        let lengths = excerpt.text.components(separatedBy: "\n").map(\.utf16.count)
        XCTAssertEqual(lengths.count, 30)
        XCTAssertEqual(lengths.first, MarkdownExcerpt.longestLine + 2)
        XCTAssertEqual(lengths.last, MarkdownExcerpt.shortestLine + 2)
        XCTAssertLessThan(lengths.reduce(0, +), MarkdownExcerpt.longestInAll + 30 * (MarkdownExcerpt.shortestLine + 2))
        XCTAssertEqual(whole(excerpt), lines.joined(separator: "\n"))
    }

    func testPlacesOfTheFileInThePage() throws {
        let head = "ab ![图](data:image/png;base64,", picture = data(8000)
        let line = head + picture + ") mid ![](data:image/png;base64," + data(8000, seed: 5) + ") end"
        let excerpt = try XCTUnwrap(MarkdownExcerpt(["first", line]))
        let shown = excerpt.text.components(separatedBy: "\n")[1] as NSString
        func place(_ needle: String) -> (String, Bool) {
            let found = (line as NSString).range(of: needle)
            let place = excerpt.place(of: found.location..<NSMaxRange(found), line: 1)
            return (shown.substring(with: NSRange(location: place.columns.lowerBound, length: place.columns.count)), place.held)
        }
        for needle in ["ab", "图", "base64,", ") mid", ") end"] {
            let (text, held) = place(needle)
            XCTAssertEqual(text, needle)
            XCTAssertTrue(held, needle)
        }
        // In the data: what stands for it. Across its edge: from there on.
        let inside = place(String(picture.dropFirst(4000).prefix(12)))
        XCTAssertEqual(inside.0, excerpt.gaps[0].shown)
        XCTAssertFalse(inside.1)
        let across = place(picture.suffix(6) + ") mid")
        XCTAssertEqual(across.0, excerpt.gaps[0].shown + ") mid")
        XCTAssertFalse(across.1)
        XCTAssertEqual(place("base64," + picture.prefix(6)).0, "base64," + excerpt.gaps[0].shown)
        // Another line's places are its own.
        XCTAssertEqual(excerpt.place(of: 1..<3, line: 0).columns, 1..<3)
    }

    // MARK: On the page

    /// A picture no compression makes small.
    @MainActor
    private func picture(seed: Int = 1) throws -> Data {
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 48, pixelsHigh: 40, bitsPerSample: 8, samplesPerPixel: 3, hasAlpha: false,
                                   isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        var state = seed
        for i in 0..<(rep.bytesPerRow * 40) {
            state = state &* 1_103_515_245 &+ 12345
            rep.bitmapData![i] = UInt8(truncatingIfNeeded: state >> 16)
        }
        return try XCTUnwrap(rep.representation(using: .png, properties: [:]))
    }

    @MainActor
    private func pictures(_ page: MarkdownTextView) -> [(url: URL, size: NSSize)] {
        var found: [(URL, NSSize)] = []
        page.textStorage?.enumerateAttribute(.markdownBox, in: NSRange(location: 0, length: page.textStorage?.length ?? 0)) { value, _, _ in
            if let box = value as? MarkdownBox, case .image(let url) = box.content { found.append((url, box.size)) }
        }
        return found
    }

    @MainActor
    private func show(_ lines: [String], in page: MarkdownTextView) throws {
        let excerpt = try XCTUnwrap(MarkdownExcerpt(lines))
        page.excerpt = excerpt
        page.syncSource(excerpt.text)
    }

    @MainActor
    func testThePageShowsThePictureOfAName() throws {
        let one = try picture(seed: 1), other = try picture(seed: 2)
        XCTAssertGreaterThan(one.base64EncodedString().count, TextEditing.maxLineBytes)
        let harness = MarkdownViewTests.Harness("")
        harness.text.isEditable = false
        func lines(_ data: Data) -> [String] { ["# 图", "", "![图](data:image/png;base64,\(data.base64EncodedString()))", "", "text"] }
        try show(lines(one), in: harness.text)
        let shown = pictures(harness.text)
        XCTAssertEqual(shown.map(\.size), [NSSize(width: 48, height: 40)])
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(shown.first).url), one)
        // The same page with another picture in its place, as another version of the file has it.
        try show(lines(other), in: harness.text)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(pictures(harness.text).first).url), other)
        // A name that is not known is no picture, none is made up from its letters, and it shows once it is known.
        let third = lines(try picture(seed: 3))
        harness.text.excerpt = nil
        harness.text.syncSource(try XCTUnwrap(MarkdownExcerpt(third)).text)
        XCTAssertTrue(pictures(harness.text).isEmpty)
        harness.text.syncSource("")
        try show(third, in: harness.text)
        XCTAssertEqual(pictures(harness.text).map(\.size), [NSSize(width: 48, height: 40)])
    }

    @MainActor
    func testWhatIsCopiedFromThePageIsTheFilesText() throws {
        let lines = ["# 图", "", "前 ![图](data:image/png;base64,\(try picture().base64EncodedString())) 后", "", String(repeating: "很长的一行 ", count: 20_000), "last"]
        let harness = MarkdownViewTests.Harness("")
        let page = harness.text
        page.isEditable = false
        try show(lines, in: page)
        XCTAssertLessThan((page.source as NSString).length, MarkdownExcerpt.longestLine + 200)
        // Never the clipboard: a pasteboard of the test's own.
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        func copied(_ range: NSRange) -> String? {
            page.setSelectedRange(range)
            pasteboard.clearContents()
            XCTAssertTrue(page.writeSelection(to: pasteboard, types: [.string]))
            return pasteboard.string(forType: .string)
        }
        XCTAssertEqual(copied(NSRange(location: 0, length: (page.source as NSString).length)), lines.joined(separator: "\n"))
        XCTAssertEqual(copied((page.source as NSString).range(of: "last")), "last")
        XCTAssertEqual(copied((page.source as NSString).range(of: "前")), "前")
    }
}
