import CryptoKit
import Foundation

/// The text of a Markdown file as a page holds it that is only read.
///
/// The text system lays out a line as a whole, on the main thread. A picture written into its reference
/// (`data:image/png;base64,…`) makes a line of megabytes, and so does a server's answer pasted on one line. The window
/// stood still for seconds over the first; the second takes six times as long at twice the length once there is
/// Chinese in it (2.2 million characters: 17 s, and the page is laid out more than once). Here such data has a short
/// name, which the page's pictures know, and a line that is still far too long ends in "…", as it does in the code
/// view. What is copied from the page is the text as it is in the file.
///
/// Never for a page that is typed in, which hands back what it holds. Nor is there a need: a file with a line longer
/// than `TextEditing.maxLineBytes` cannot be edited, and no other line is touched.
struct MarkdownExcerpt {
    /// A piece of a line that the page does not hold.
    struct Gap: Equatable {
        var line: Int
        /// Where the piece is in the file's line, and how long it is, in UTF-16 units.
        var column: Int
        var length: Int
        /// What stands for it in the page, and where that is: in the page's line, and in all of its text.
        var shown: String
        var shownColumn: Int
        var offset: Int
        /// The piece.
        var text: String

        var shownLength: Int { shown.utf16.count }
    }

    /// What the page holds. It has as many lines as the file.
    private(set) var text = ""
    /// In the order of the text.
    private(set) var gaps: [Gap] = []
    /// The data written into references, by the names it has in the page.
    private(set) var data: [String: String] = [:]

    /// Data longer than this has a name instead.
    static let longestData = 1000
    /// How much of a line is shown (in UTF-16 units), and of all the lines of this kind together: past that they are
    /// shown no further than the code view shows them.
    static let longestLine = 50_000
    static let longestInAll = 500_000
    static let shortestLine = 3000
    private static let cut = " …"

    /// Nil when the page can hold the text as it is.
    init?(_ lines: [String]) {
        guard lines.contains(where: { $0.utf8.count > TextEditing.maxLineBytes }) else { return nil }
        var shown: [String] = []
        shown.reserveCapacity(lines.count)
        var offset = 0, room = Self.longestInAll
        for (number, line) in lines.enumerated() {
            var line = line
            if line.utf8.count > TextEditing.maxLineBytes { line = shorten(line, number, at: offset, room: &room) }
            shown.append(line)
            offset += line.utf16.count + 1
        }
        guard !gaps.isEmpty else { return nil }
        text = shown.joined(separator: "\n")
    }

    /// The line as the page holds it, which starts at `offset` in the page's text.
    private mutating func shorten(_ line: String, _ number: Int, at offset: Int, room: inout Int) -> String {
        let units = Array(line.utf16)
        var shown: [UInt16] = [], mine: [Gap] = []
        var copied = 0, at = 0
        func gap(from start: Int, to end: Int, _ standing: String) -> Gap {
            Gap(line: number, column: start, length: end - start, shown: standing, shownColumn: shown.count, offset: offset + shown.count,
                text: String(decoding: units[start..<end], as: UTF16.self))
        }
        while let start = Self.startOfData(in: units, from: at) {
            var end = start
            while end < units.count, Self.isData(units[end]) { end += 1 }
            if end - start > Self.longestData {
                shown += units[copied..<start]
                let name = Self.name(units[start..<end])
                mine.append(gap(from: start, to: end, name))
                shown += Array(name.utf16)
                copied = end
            }
            at = end
        }
        shown += units[copied...]

        let most = max(Self.shortestLine, min(Self.longestLine, room))
        if shown.count > most {
            var end = most
            // Not in the middle of a name, nor of a pair of units that make one character.
            if let across = mine.last(where: { $0.shownColumn < end }), across.shownColumn + across.shownLength > end { end = across.shownColumn }
            if end > 0, UTF16.isTrailSurrogate(shown[end]) { end -= 1 }
            mine.removeAll { $0.shownColumn >= end }
            // Where the end is in the file's line: as far behind the last name as in the page's.
            var start = end
            if let last = mine.last { start += last.column + last.length - last.shownColumn - last.shownLength }
            shown.removeSubrange(end...)
            mine.append(gap(from: start, to: units.count, Self.cut))
            shown += Array(Self.cut.utf16)
        }
        room -= shown.count
        for one in mine where one.shown != Self.cut { data[one.shown] = one.text }
        gaps += mine
        return String(decoding: shown, as: UTF16.self)
    }

    private static let mark = Array(";base64,".utf16)

    /// Where the next data written into a reference starts, behind its `;base64,`.
    private static func startOfData(in units: [UInt16], from: Int) -> Int? {
        let mark = Self.mark
        var i = from
        while i + mark.count <= units.count {
            if units[i] == 0x3B, units[i..<(i + mark.count)].elementsEqual(mark) { return i + mark.count }
            i += 1
        }
        return nil
    }

    /// A letter of base64, of its kind for addresses too, or of an escape in one.
    private static func isData(_ unit: UInt16) -> Bool {
        switch unit {
        case 0x30...0x39, 0x41...0x5A, 0x61...0x7A, 0x2B, 0x2F, 0x3D, 0x2D, 0x5F, 0x25: return true
        default: return false
        }
    }

    /// The name goes by all of the data: another picture has another one, however alike the two begin.
    private static func name(_ data: ArraySlice<UInt16>) -> String {
        let digest = SHA256.hash(data: Data(data.map { UInt8(truncatingIfNeeded: $0) })).prefix(6)
        return String(decoding: data.prefix(16), as: UTF16.self) + "…" + digest.map { String(format: "%02x", $0) }.joined()
    }

    /// The file's text for a part of the page's: with the pieces the page does not hold, where all that stands for
    /// them is in that part.
    func whole(_ part: NSRange, of page: NSString) -> String {
        var result = "", from = part.location
        for gap in gaps where gap.offset >= from && gap.offset + gap.shownLength <= NSMaxRange(part) {
            result += page.substring(with: NSRange(location: from, length: gap.offset - from)) + gap.text
            from = gap.offset + gap.shownLength
        }
        return result + page.substring(with: NSRange(location: from, length: NSMaxRange(part) - from))
    }

    /// Where a part of one of the file's lines is in the page's line; `held`: whether the page holds all of it. In a
    /// piece it does not hold, that is what stands for the piece.
    func place(of columns: Range<Int>, line: Int) -> (columns: Range<Int>, held: Bool) {
        var start = columns.lowerBound, end = columns.upperBound, held = true
        for gap in gaps where gap.line == line {
            let after = gap.column + gap.length, shownAfter = gap.shownColumn + gap.shownLength
            if columns.lowerBound >= after {
                start = columns.lowerBound - after + shownAfter
            } else if columns.lowerBound >= gap.column {
                start = gap.shownColumn
            }
            if columns.upperBound > after {
                end = columns.upperBound - after + shownAfter
            } else if columns.upperBound > gap.column {
                end = shownAfter
            }
            if columns.lowerBound < after, columns.upperBound > gap.column { held = false }
        }
        return (start..<max(start, end), held)
    }
}
