/// Expand GitHub shortcodes only for display. Keep the original text for Git operations.
enum CommitEmoji {
    private static let aliases: [Substring: Substring] = Dictionary(uniqueKeysWithValues:
        CommitEmojiData.table.split(separator: "\n").map { line in
            let pair = line.split(separator: " ", maxSplits: 1)
            return (pair[0], pair[1])
        }
    )

    static func display(_ text: String) -> String {
        guard text.utf8.contains(UInt8(ascii: ":")) else { return text }
        let units = Array(text.utf16)
        let found = shortcodes(units[...])
        guard !found.isEmpty else { return text }
        var result: [UInt16] = []
        result.reserveCapacity(units.count)
        var copied = 0
        for (range, emoji) in found {
            result.append(contentsOf: units[copied..<range.lowerBound])
            result.append(contentsOf: emoji.utf16)
            copied = range.upperBound
        }
        result.append(contentsOf: units[copied...])
        return String(decoding: result, as: UTF16.self)
    }

    /// Where the shortcodes of `text` are (UTF-16 offsets of the array it is a slice of, colons included), and the
    /// emoji each stands for, in order.
    static func shortcodes(_ text: ArraySlice<UInt16>) -> [(range: Range<Int>, emoji: Substring)] {
        let colon = UInt16(UInt8(ascii: ":"))
        var found: [(range: Range<Int>, emoji: Substring)] = []
        var opening: Int?
        for index in text.indices where text[index] == colon {
            if let start = opening,
               let emoji = aliases[Substring(String(decoding: text[(start + 1)..<index], as: UTF16.self))] {
                found.append((start..<(index + 1), emoji))
                opening = nil
            } else {
                // A punctuation colon may precede a real shortcode, e.g. "fix: :bug:".
                opening = index
            }
        }
        return found
    }
}
