import Foundation

/// One change of a comparison written out as `git diff -U0` writes it (#115): what "Copy This Change" puts on the
/// clipboard, to paste into a chat with an AI or into a review. Only the change's own lines, no context around them.
enum ChangeText {
    /// A side of the comparison.
    struct Side {
        /// The file's path in the repository; nil where there is no file (a new file's left side, a deleted one's
        /// right), which git calls `/dev/null`.
        var path: String?
        var lines: [String]
        /// The last line ends with a line break; without one git says so after it.
        var finalNewline: Bool
        /// The lines' numbers in the file, where only some of them are here (#206).
        var numbers: [Int]?

        /// How many lines of the file are above line `start`, which has `count` of a change's lines from there on.
        fileprivate func above(_ start: Int, _ count: Int) -> Int {
            guard let numbers else { return start }
            if count > 0 { return numbers[start] - 1 }
            // Nothing of the change on this side: it comes after the line above, or before the one below.
            if start > 0, numbers[start - 1] > 0 { return numbers[start - 1] }
            return start < numbers.count && numbers[start] > 0 ? numbers[start] - 1 : 0
        }
    }

    /// `hunk` of `old` against `new`; nil when it does not fit their lines.
    static func patch(_ hunk: Hunk, old: Side, new: Side) -> String? {
        guard hunk.leftStart >= 0, hunk.leftCount >= 0, hunk.rightStart >= 0, hunk.rightCount >= 0,
              hunk.leftCount + hunk.rightCount > 0,
              hunk.leftStart + hunk.leftCount <= old.lines.count, hunk.rightStart + hunk.rightCount <= new.lines.count
        else { return nil }
        var out = "--- \(label("a/", old.path))\n+++ \(label("b/", new.path))\n"
        out += "@@ -\(range(old.above(hunk.leftStart, hunk.leftCount), hunk.leftCount)) +\(range(new.above(hunk.rightStart, hunk.rightCount), hunk.rightCount)) @@"
        if old.numbers == nil, let function = functionLine(before: hunk.leftStart, in: old.lines) { out += " " + function }
        out += "\n"
        func add(_ side: Side, from start: Int, count: Int, sign: String) {
            guard count > 0 else { return }
            for line in side.lines[start..<(start + count)] { out += sign + line + "\n" }
            if start + count == side.lines.count, !side.finalNewline { out += "\\ No newline at end of file\n" }
        }
        add(old, from: hunk.leftStart, count: hunk.leftCount, sign: "-")
        add(new, from: hunk.rightStart, count: hunk.rightCount, sign: "+")
        return out
    }

    /// `12,3` for three lines from line 12; one line is just `12`, and no lines are `11,0`: placed after line 11.
    private static func range(_ start: Int, _ count: Int) -> String {
        switch count {
        case 0: return "\(start),0"
        case 1: return "\(start + 1)"
        default: return "\(start + 1),\(count)"
        }
    }

    /// `a/path` as git writes it after `---`: in double quotes, C-style, when the path holds a control character, a
    /// quote or a backslash; other characters as they are (git's `core.quotePath=false`, so names in Chinese stay
    /// readable). A space has git end the line with a tab, which tells `patch` where the name ends.
    static func label(_ prefix: String, _ path: String?) -> String {
        guard let path else { return "/dev/null" }
        let name = prefix + path
        let quote = UInt8(ascii: "\""), backslash = UInt8(ascii: "\\")
        var label = name
        if name.utf8.contains(where: { $0 < 0x20 || $0 == 0x7F || $0 == quote || $0 == backslash }) {
            var bytes = [quote]
            for byte in name.utf8 {
                let escape: String? = switch byte {
                case 0x07: "a"
                case 0x08: "b"
                case 0x09: "t"
                case 0x0A: "n"
                case 0x0B: "v"
                case 0x0C: "f"
                case 0x0D: "r"
                case quote: "\""
                case backslash: "\\"
                case ..<0x20, 0x7F: String(format: "%03o", byte)
                default: nil
                }
                if let escape { bytes += [backslash] + Array(escape.utf8) } else { bytes.append(byte) }
            }
            bytes.append(quote)
            label = String(decoding: bytes, as: UTF8.self)
        }
        return label.contains(" ") ? label + "\t" : label
    }

    /// What git writes after a change's `@@ … @@`: the nearest line above it in the old side that starts with a
    /// letter, `_` or `$` (git's guess at the function it is in, without a diff driver of the file's own), cut to
    /// 80 bytes and with no trailing spaces.
    static func functionLine(before start: Int, in lines: [String]) -> String? {
        var index = min(start, lines.count) - 1
        while index >= 0 {
            let line = lines[index]
            if let first = line.utf8.first, isFunctionStart(first) {
                var bytes = Array(line.utf8.prefix(80))
                if bytes.count < line.utf8.count, let lead = bytes.lastIndex(where: { $0 & 0xC0 != 0x80 }) {
                    // Git cuts at the 80th byte; a character cut in two is left out instead.
                    let length = bytes[lead] >= 0xF0 ? 4 : bytes[lead] >= 0xE0 ? 3 : bytes[lead] >= 0xC0 ? 2 : 1
                    if bytes.count - lead < length { bytes.removeSubrange(lead...) }
                }
                while let last = bytes.last, isSpace(last) { bytes.removeLast() }
                return String(decoding: bytes, as: UTF8.self)
            }
            index -= 1
        }
        return nil
    }

    private static func isFunctionStart(_ byte: UInt8) -> Bool {
        (byte >= 0x41 && byte <= 0x5A) || (byte >= 0x61 && byte <= 0x7A) || byte == UInt8(ascii: "_") || byte == UInt8(ascii: "$")
    }

    /// Git's own `isspace`: a space, a tab, `\n` or `\r` (not `\v` or `\f`).
    private static func isSpace(_ byte: UInt8) -> Bool {
        byte == 0x20 || byte == 0x09 || byte == 0x0A || byte == 0x0D
    }
}

extension DiffDocument {
    /// Change `index` as "Copy This Change" puts it on the clipboard (#115): the comparison of `request`, with
    /// `rightFinalNewline` for a right side being edited (its last line break can change). Nil for anything but text.
    func changeText(_ index: Int, request: DiffRequest, rightFinalNewline: Bool? = nil) -> String? {
        guard case .text = content, !isPlainFile, hunks.indices.contains(index) else { return nil }
        var hunk = hunks[index]
        var lines = right.lines, finalNewline = rightFinalNewline ?? rightFile.finalNewline
        // A line break typed at the end of a file that had none leaves an empty last line in the editor, which git
        // does not count: to git the file now ends with a line break.
        if !finalNewline, lines.last == "" {
            lines.removeLast()
            finalNewline = true
            hunk.rightCount = max(0, min(hunk.rightCount, lines.count - hunk.rightStart))
        }
        let old = ChangeText.Side(path: leftFile.exists ? (request.oldPath ?? request.path) : nil, lines: left.lines,
                                  finalNewline: leftFile.finalNewline, numbers: left.numbers)
        let new = ChangeText.Side(path: rightFile.exists ? request.path : nil, lines: lines, finalNewline: finalNewline, numbers: right.numbers)
        return ChangeText.patch(hunk, old: old, new: new)
    }
}
