import Foundation

/// One side of a comparison (or the whole of a plain file).
final class TextBuffer {
    private(set) var lines: [String]
    var spans: [[SyntaxSpan]] = []
    /// The lexer state at the start of each line and after the last, for buffers that can be edited:
    /// an edit then re-colours only the lines it affects.
    var states: [Highlighter.State]?
    /// Widest line, in approximate monospace columns. Drives the horizontal scroll extent.
    /// Grows as lines are edited wider; never shrinks until the file is read again.
    private(set) var maxColumns: Int
    /// The number of each line in the file, where only some of its lines are here (#206); 0 for one that stands for those left
    /// out. Never edited.
    let numbers: [Int]?

    /// Shared and never edited: a side that does not exist.
    nonisolated(unsafe) static let empty = TextBuffer(lines: [])

    init(lines: [String], numbers: [Int]? = nil) {
        self.lines = lines
        self.numbers = numbers
        var widest = 0
        for line in lines where line.utf8.count * 4 > widest { // cannot beat the current maximum even if all tabs
            widest = max(widest, Self.columns(of: line))
        }
        maxColumns = widest
    }

    static func columns(of line: String) -> Int {
        var cols = 0
        for b in line.utf8 {
            if b == 9 { cols += 4 - cols % 4 } else if b & 0xC0 != 0x80 { cols += b >= 0xE0 ? 2 : 1 }
        }
        return cols
    }

    /// The number to show by a line, counted from 1.
    func number(_ line: Int) -> Int? {
        guard let numbers else { return line + 1 }
        return numbers[line] > 0 ? numbers[line] : nil
    }

    /// The line with that number, or the last one before it.
    func line(numbered number: Int) -> Int {
        guard let numbers else { return number - 1 }
        return numbers.lastIndex { $0 > 0 && $0 <= number } ?? 0
    }

    /// The largest number shown.
    var lastNumber: Int { numbers?.max() ?? lines.count }

    /// Nothing is written in it: no lines, or the one empty line of a text being typed.
    var isBlank: Bool { lines.count <= 1 && lines.first?.isEmpty != false }

    func spans(at line: Int) -> [SyntaxSpan] {
        line < spans.count ? spans[line] : []
    }

    /// Replaces text; see `TextEditing.replace`. Colours are the caller's to bring up to date.
    @discardableResult
    func replace(from: TextPosition, to: TextPosition, with text: String) -> (end: TextPosition, raw: LineEdit, change: LineEdit) {
        precondition(self !== TextBuffer.empty, "the shared empty buffer is never edited")
        let count = lines.count
        let result = TextEditing.replace(&lines, from: from, to: to, with: text)
        let raw = result.raw
        // With every line replaced, none of the old ones is the widest any more.
        if raw.removed == count { maxColumns = 0 }
        for row in raw.start..<(raw.start + raw.inserted) {
            maxColumns = max(maxColumns, Self.columns(of: lines[row]))
        }
        if count > 0, spans.count == count {
            spans.replaceSubrange(raw.start..<(raw.start + raw.removed), with: repeatElement([], count: raw.inserted))
        } else {
            spans = []
        }
        if count > 0, states?.count == count + 1 {
            // The states going into the first rewritten line, and into the line after them, are kept.
            states!.replaceSubrange((raw.start + 1)..<(raw.start + raw.removed),
                                    with: repeatElement(Highlighter.State(), count: raw.inserted - 1))
        } else {
            states = nil
        }
        return result
    }
}

/// What it takes to edit the right side of a document and write it back.
struct EditInfo {
    var format = TextFormat()
    var crlf: [Bool]?
    /// Fingerprint of the bytes the right side was read from.
    var fingerprint = Data()
    /// For a file on another computer (#13): what `cksum` prints for those bytes, which writing there checks first.
    var checksum: String?
    /// The left side's bytes, to diff against as the text changes; nil when there is no left side.
    var base: Data?
    /// Why the right side stays read-only, when it does.
    var readOnlyReason: String?
}

struct Hunk: Equatable {
    enum Kind { case added, deleted, modified }

    var leftStart: Int
    var leftCount: Int
    var rightStart: Int
    var rightCount: Int
    /// Changed character ranges (UTF-16) per line of the hunk, for word-level highlighting.
    var leftInline: [[Range<Int>]] = []
    var rightInline: [[Range<Int>]] = []

    var kind: Kind {
        if leftCount == 0 { return .added }
        if rightCount == 0 { return .deleted }
        return .modified
    }

    /// The same change with its sides exchanged.
    var mirrored: Hunk {
        Hunk(leftStart: rightStart, leftCount: rightCount, rightStart: leftStart, rightCount: leftCount,
             leftInline: rightInline, rightInline: leftInline)
    }
}

/// A run of lines that scrolls as a unit. Unchanged runs have equal counts on both sides;
/// a hunk occupies `max(leftCount, rightCount)` virtual lines so the shorter side scrolls
/// proportionally slower and the two panes stay aligned without padding.
struct Segment: Equatable {
    var virtualStart: Int
    var leftStart: Int
    var leftCount: Int
    var rightStart: Int
    var rightCount: Int
    var hunk: Int // -1 for unchanged runs
    /// How many virtual lines it takes up: as many as the longer side has. With a third text beside these two (#178) that
    /// one's count, too.
    var span: Int

    init(virtualStart: Int, leftStart: Int, leftCount: Int, rightStart: Int, rightCount: Int, hunk: Int, span: Int? = nil) {
        self.virtualStart = virtualStart
        self.leftStart = leftStart
        self.leftCount = leftCount
        self.rightStart = rightStart
        self.rightCount = rightCount
        self.hunk = hunk
        self.span = span ?? max(leftCount, rightCount)
    }
}

struct UnifiedRow {
    enum Kind: UInt8 { case context, removed, added }
    var kind: Kind
    var left: Int32   // -1 when absent
    var right: Int32
    var hunk: Int32
}

enum Side: Int {
    case left = 0, right = 1

    var other: Side { self == .left ? .right : .left }
}

/// What `git diff` tells of a side of a comparison besides its lines (#115).
struct SideFile: Equatable {
    /// There is a file on this side: a new file has none on the left, a deleted one none on the right.
    var exists = false
    /// Its last line ends with a line break.
    var finalNewline = false
    /// How its lines end; nil when it has no line break.
    var lineBreak: LineBreak?
}

extension SideFile {
    /// For the bytes a side was read from; nil when there is no file there.
    init(_ data: Data?) {
        self.init(exists: data != nil, finalNewline: data.map(TextCodec.endsWithNewline) ?? false,
                  lineBreak: data.flatMap { HunkPatch.isUTF16($0) ? nil : LineBreak($0) })
    }
}

final class DiffDocument {
    enum Content {
        case text
        case image(old: Data?, new: Data?)
        case message(title: String, detail: String)
    }

    private(set) var left: TextBuffer
    private(set) var right: TextBuffer
    private(set) var hunks: [Hunk]
    private(set) var segments: [Segment]
    private(set) var virtualLineCount: Int
    let language: LanguageSpec
    let content: Content
    /// True for a plain file view (no comparison).
    let isPlainFile: Bool
    var leftTitle = ""
    var rightTitle = ""
    var note: String?
    var loadMilliseconds: Double = 0
    /// Set when the right side is a file in the working tree: how to write it back, or why it cannot be.
    var editing: EditInfo?
    /// No file, but the commit a submodule is at (`Submodule`): nothing to edit, roll back line by line or annotate.
    var isSubmodule = false
    /// Git or the disk failed at it, so there is only a message: worth asking for again (#172).
    var isUnread = false
    /// A file in conflict shown in three panes (#178): what stands beside these two.
    var threeWay: ThreeWayText?
    /// The files the two sides of a comparison were read from, as "Copy This Change" names them (#115).
    var leftFile = SideFile(), rightFile = SideFile()

    private var unifiedCache: [UnifiedRow]?
    var unifiedRows: [UnifiedRow] {
        if let cached = unifiedCache { return cached }
        let rows = buildUnifiedRows()
        unifiedCache = rows
        return rows
    }

    var additions: Int { hunks.reduce(0) { $0 + $1.rightCount } }
    var deletions: Int { hunks.reduce(0) { $0 + $1.leftCount } }

    /// The titles over the two sides, with how their lines end where that is a change of its own: the text of the lines is
    /// what is compared, so nothing else shows it. In the working tree CRLF is mostly git's doing (`core.autocrlf`,
    /// `.gitattributes`): `counted`, how many lines git says were added and removed, tells whether it is.
    func titles(counted: () -> (additions: Int, deletions: Int)?) -> (left: String, right: String) {
        guard let old = leftFile.lineBreak, let new = rightFile.lineBreak, old != new else { return (leftTitle, rightTitle) }
        if editing != nil {
            guard let counted = counted(), countsLineEndings(counted, isMixed: old == .mixed || new == .mixed) else {
                return (leftTitle, rightTitle)
            }
        }
        return ("\(leftTitle) · \(old.name)", "\(rightTitle) · \(new.name)")
    }

    /// Whether git, which says how many lines were added and removed, takes lines for changed that only end otherwise.
    private func countsLineEndings(_ counted: (additions: Int, deletions: Int), isMixed: Bool) -> Bool {
        let same = left.lines.count - deletions
        // Written anew: that counts whole too, though a blank line of it may be the same as before.
        guard same * 2 >= min(left.lines.count, right.lines.count) else { return false }
        if isMixed { return counted.additions > additions && counted.deletions > deletions }
        // Every line of the old version that has a line break is gone then, whatever was typed since git counted.
        return counted.deletions + (leftFile.finalNewline ? 0 : 1) >= left.lines.count
    }

    init(left: TextBuffer, right: TextBuffer, hunks: [Hunk], language: LanguageSpec,
         content: Content = .text, isPlainFile: Bool = false) {
        self.left = left
        self.right = right
        self.language = language
        self.content = content
        self.isPlainFile = isPlainFile
        (self.hunks, segments, virtualLineCount) = Self.layout(hunks, leftCount: left.lines.count, rightCount: right.lines.count)
    }

    /// New hunks for the same two sides, e.g. after the right side was edited (its buffer is shared, so it already has the new lines).
    func setHunks(_ hunks: [Hunk]) {
        (self.hunks, segments, virtualLineCount) = Self.layout(hunks, leftCount: left.lines.count, rightCount: right.lines.count)
        unifiedCache = nil
    }

    /// New hunks laid out along with a third text (#178): `segments` cover both sides from the first line to the last.
    func setHunks(_ hunks: [Hunk], segments: [Segment]) {
        self.hunks = hunks
        self.segments = segments
        virtualLineCount = segments.last.map { $0.virtualStart + $0.span } ?? 0
        unifiedCache = nil
    }

    /// The right side was edited: the changes move along until the real ones come back.
    func followEdit(_ change: LineEdit, isComposed: Bool = false) {
        if let threeWay { return threeWay.follow(change, in: self, isComposed: isComposed) }
        setHunks(TextEditing.adjust(hunks, for: change))
    }

    /// One side has no text at all.
    var hasBlankSide: Bool { left.isBlank || right.isBlank }

    /// Exchanges the two sides (#135), their titles and their changes with them.
    func swapSides() {
        swap(&left, &right)
        swap(&leftTitle, &rightTitle)
        swap(&leftFile, &rightFile)
        setHunks(hunks.map(\.mirrored))
    }

    /// Colours a side as `language`, whatever the other one is: each of two texts has its own (#135).
    func colour(_ side: Side, as language: LanguageSpec) {
        let buffer = buffer(side)
        guard language.family != .plain else {
            buffer.spans = []
            buffer.states = nil
            return
        }
        let colours = Highlighter.highlightTracking(buffer.lines, language: language)
        buffer.spans = colours.spans
        buffer.states = colours.states
    }

    private static func layout(_ hunks: [Hunk], leftCount: Int, rightCount: Int) -> ([Hunk], [Segment], Int) {
        // Clamp defensively: the file may have changed between reading it and diffing it.
        var clean: [Hunk] = []
        var lpos = 0, rpos = 0
        for var h in hunks {
            h.leftStart = min(max(h.leftStart, lpos), leftCount)
            h.rightStart = min(max(h.rightStart, rpos), rightCount)
            h.leftCount = max(0, min(h.leftCount, leftCount - h.leftStart))
            h.rightCount = max(0, min(h.rightCount, rightCount - h.rightStart))
            if h.leftCount == 0 && h.rightCount == 0 { continue }
            clean.append(h)
            lpos = h.leftStart + h.leftCount
            rpos = h.rightStart + h.rightCount
        }

        var segs: [Segment] = []
        var v = 0
        lpos = 0; rpos = 0
        for (index, h) in clean.enumerated() {
            let gapL = h.leftStart - lpos, gapR = h.rightStart - rpos
            if gapL > 0 || gapR > 0 {
                segs.append(Segment(virtualStart: v, leftStart: lpos, leftCount: gapL, rightStart: rpos, rightCount: gapR, hunk: -1))
                v += max(gapL, gapR)
            }
            segs.append(Segment(virtualStart: v, leftStart: h.leftStart, leftCount: h.leftCount,
                                rightStart: h.rightStart, rightCount: h.rightCount, hunk: index))
            v += max(h.leftCount, h.rightCount)
            lpos = h.leftStart + h.leftCount
            rpos = h.rightStart + h.rightCount
        }
        let tailL = leftCount - lpos, tailR = rightCount - rpos
        if tailL > 0 || tailR > 0 {
            segs.append(Segment(virtualStart: v, leftStart: lpos, leftCount: tailL, rightStart: rpos, rightCount: tailR, hunk: -1))
            v += max(tailL, tailR)
        }
        return (clean, segs, v)
    }

    static func message(_ title: String, detail: String = "") -> DiffDocument {
        DiffDocument(left: .empty, right: .empty, hunks: [], language: .plain, content: .message(title: title, detail: detail))
    }

    func buffer(_ side: Side) -> TextBuffer { side == .left ? left : right }

    // MARK: Scroll mapping

    private func segmentIndex(forVirtual v: Double) -> Int? {
        guard !segments.isEmpty else { return nil }
        var lo = 0, hi = segments.count - 1
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            if Double(segments[mid].virtualStart) <= v { lo = mid } else { hi = mid - 1 }
        }
        return lo
    }

    /// Fractional line positions on each side for a virtual line position.
    func panePositions(forVirtual v: Double) -> (left: Double, right: Double) {
        guard let idx = segmentIndex(forVirtual: v) else { return (0, 0) }
        let s = segments[idx]
        let span = Double(s.span)
        let t = span > 0 ? min(1, max(0, (v - Double(s.virtualStart)) / span)) : 0
        return (Double(s.leftStart) + t * Double(s.leftCount), Double(s.rightStart) + t * Double(s.rightCount))
    }

    /// The virtual line position at which `line` of `side` sits.
    func virtualPosition(of line: Int, side: Side) -> Double {
        guard !segments.isEmpty else { return 0 }
        var lo = 0, hi = segments.count - 1
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            let start = side == .left ? segments[mid].leftStart : segments[mid].rightStart
            if start <= line { lo = mid } else { hi = mid - 1 }
        }
        let s = segments[lo]
        let start = side == .left ? s.leftStart : s.rightStart
        let count = side == .left ? s.leftCount : s.rightCount
        guard count > 0 else { return Double(s.virtualStart) }
        let t = min(1, Double(line - start) / Double(count))
        return Double(s.virtualStart) + t * Double(s.span)
    }

    /// The line of the right side (0-based) that stands for `line` of `side`: the same line where both sides
    /// agree; inside a change, the line at the same offset into it, or the line after it when it was all removed.
    func rightLine(forLine line: Int, side: Side) -> Int {
        let last = max(0, right.lines.count - 1)
        guard side == .left else { return min(max(0, line), last) }
        guard let s = segments.last(where: { $0.leftCount > 0 && $0.leftStart <= line }) else { return 0 }
        let offset = line - s.leftStart
        if s.rightCount == 0 { return min(s.rightStart, last) }
        return min(s.rightStart + min(offset, s.rightCount - 1), last)
    }

    /// The other way: the line of the left side that stands for `line` of the right one.
    func leftLine(forLine line: Int) -> Int {
        let last = max(0, left.lines.count - 1)
        guard let s = segments.last(where: { $0.rightCount > 0 && $0.rightStart <= line }) else { return 0 }
        if s.leftCount == 0 { return min(s.leftStart, last) }
        return min(s.leftStart + min(line - s.rightStart, s.leftCount - 1), last)
    }

    /// The virtual line at which `rows` of a side start; for none, where the lines the other side has there begin.
    func virtualStart(ofRows rows: Range<Int>, side: Side) -> Double {
        if rows.isEmpty {
            // Of the steps that begin at a line, one with nothing on this side is the first.
            var lo = 0, hi = segments.count
            while lo < hi {
                let mid = (lo + hi) / 2
                if (side == .left ? segments[mid].leftStart : segments[mid].rightStart) < rows.lowerBound { lo = mid + 1 } else { hi = mid }
            }
            if lo < segments.count {
                let s = segments[lo], (start, count) = side == .left ? (s.leftStart, s.leftCount) : (s.rightStart, s.rightCount)
                if start == rows.lowerBound, count == 0 { return Double(s.virtualStart) }
            }
        }
        return virtualPosition(of: rows.lowerBound, side: side)
    }

    func virtualStart(ofHunk index: Int) -> Int {
        segments.first(where: { $0.hunk == index })?.virtualStart ?? 0
    }

    private func buildUnifiedRows() -> [UnifiedRow] {
        var rows: [UnifiedRow] = []
        rows.reserveCapacity(virtualLineCount + hunks.count * 4)
        for s in segments {
            if s.hunk < 0 {
                for k in 0..<min(s.leftCount, s.rightCount) {
                    rows.append(UnifiedRow(kind: .context, left: Int32(s.leftStart + k), right: Int32(s.rightStart + k), hunk: -1))
                }
                // Only an empty file's one blank line has no partner on the left; it still needs a row to type on.
                for k in s.leftCount..<max(s.leftCount, s.rightCount) {
                    rows.append(UnifiedRow(kind: .context, left: -1, right: Int32(s.rightStart + k), hunk: -1))
                }
            } else {
                for k in 0..<s.leftCount {
                    rows.append(UnifiedRow(kind: .removed, left: Int32(s.leftStart + k), right: -1, hunk: Int32(s.hunk)))
                }
                for k in 0..<s.rightCount {
                    rows.append(UnifiedRow(kind: .added, left: -1, right: Int32(s.rightStart + k), hunk: Int32(s.hunk)))
                }
            }
        }
        return rows
    }

    /// First unified row belonging to a hunk.
    func unifiedRow(ofHunk index: Int) -> Int {
        unifiedRows.firstIndex(where: { $0.hunk == Int32(index) }) ?? 0
    }

    func unifiedRow(ofLine line: Int, side: Side) -> Int {
        let target = Int32(line)
        // Rows are sorted by line on each side, so a linear scan from an estimate is unnecessary; just search.
        var lo = 0, hi = unifiedRows.count - 1
        var best = 0
        while lo <= hi {
            let mid = (lo + hi) / 2
            var probe = mid
            // Skip rows that have no line on the requested side.
            while probe <= hi, (side == .left ? unifiedRows[probe].left : unifiedRows[probe].right) < 0 { probe += 1 }
            if probe > hi { hi = mid - 1; continue }
            let value = side == .left ? unifiedRows[probe].left : unifiedRows[probe].right
            if value == target { return probe }
            if value < target { best = probe; lo = probe + 1 } else { hi = mid - 1 }
        }
        return best
    }
}

// MARK: - Hunk parsing

enum DiffParser {
    /// Extracts hunks from unified diff output produced with `-U0`.
    static func parseHunks(_ data: Data) -> (hunks: [Hunk], binary: Bool) {
        var hunks: [Hunk] = []
        var binary = false
        data.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
            let buf = raw.bindMemory(to: UInt8.self)
            let n = buf.count
            var i = 0
            while i < n {
                var end = i
                while end < n, buf[end] != 0x0A { end += 1 }
                if end - i > 4, buf[i] == 0x40, buf[i + 1] == 0x40, buf[i + 2] == 0x20, buf[i + 3] == 0x2D { // "@@ -"
                    var p = i + 4
                    func number() -> Int {
                        var value = 0
                        while p < end, buf[p] >= 48, buf[p] <= 57 { value = value * 10 + Int(buf[p] - 48); p += 1 }
                        return value
                    }
                    let a = number()
                    var b = 1
                    if p < end, buf[p] == 0x2C { p += 1; b = number() }
                    while p < end, buf[p] != 0x2B { p += 1 } // '+'
                    p += 1
                    let c = number()
                    var d = 1
                    if p < end, buf[p] == 0x2C { p += 1; d = number() }
                    // With zero lines on a side, git reports the line *after which* the change sits.
                    hunks.append(Hunk(leftStart: b == 0 ? a : a - 1, leftCount: b,
                                      rightStart: d == 0 ? c : c - 1, rightCount: d))
                } else if end - i > 12, buf[i] == 0x42, buf[i + 1] == 0x69, buf[i + 2] == 0x6E, buf[i + 3] == 0x61 { // "Bina"
                    binary = true
                }
                i = end + 1
            }
        }
        return (hunks, binary)
    }
}

// MARK: - Word-level diff

enum InlineDiff {
    private struct Token {
        var line: Int32
        var start: Int32
        var length: Int32
        var hash: UInt64
        var isSpace: Bool
    }

    static let maxTokens = 3000

    private static func tokenize(_ lines: ArraySlice<String>) -> [Token]? {
        var tokens: [Token] = []
        for (lineIndex, line) in lines.enumerated() {
            if lineIndex > 0 {
                tokens.append(Token(line: Int32(lineIndex - 1), start: -1, length: 0, hash: 0x9E3779B97F4A7C15, isSpace: true))
            }
            var start = 0
            var hash: UInt64 = 0xcbf29ce484222325
            var cls = -1 // 0 word, 1 space
            var i = 0
            func flush(_ end: Int) {
                if cls >= 0, end > start {
                    tokens.append(Token(line: Int32(lineIndex), start: Int32(start), length: Int32(end - start),
                                        hash: hash ^ UInt64(end - start), isSpace: cls == 1))
                }
                cls = -1
                hash = 0xcbf29ce484222325
            }
            for unit in line.utf16 {
                let c: Int
                if unit == 32 || unit == 9 {
                    c = 1
                } else if (unit >= 48 && unit <= 57) || (unit >= 65 && unit <= 90) || (unit >= 97 && unit <= 122) || unit == 95
                            || (unit >= 0x80 && unit < 0x2E80) || (unit >= 0xDC00 && unit <= 0xDFFF) {
                    c = 0
                } else {
                    c = 2 // punctuation and CJK: one token per unit
                }
                if c == 2 {
                    flush(i)
                    // A high surrogate starts a pair; let the low surrogate (class 0) join it.
                    start = i
                    hash = (0xcbf29ce484222325 ^ UInt64(unit)) &* 0x100000001b3
                    if unit >= 0xD800 && unit <= 0xDBFF {
                        cls = 0
                    } else {
                        cls = 0
                        flush(i + 1)
                    }
                } else {
                    if c != cls { flush(i); start = i; cls = c }
                    hash = (hash ^ UInt64(unit)) &* 0x100000001b3
                }
                i += 1
            }
            flush(i)
            if tokens.count > maxTokens { return nil }
        }
        return tokens
    }

    /// How much of two lines' text must be the same (twice what they share, over all they have) for one to be the
    /// other edited. Below it, what lines up between them is chance — `this`, `.`, `(`, `)`, `;` — and words lit up
    /// between unrelated lines only confuse (#49).
    static let leastSimilarity = 0.4

    /// Returns per-line changed ranges for both sides of a modified hunk, or nil when the
    /// two sides share nothing worth aligning (whole-line colouring says enough).
    ///
    /// Words are compared only between a line and its counterpart, the line on the other side that is the same line
    /// edited. The whole block's alignment finds the candidates; each pair is then aligned on its own, so a match that
    /// strayed to another line does not show up as a change, and kept only when the two lines are similar enough.
    /// A line with no counterpart keeps its whole-line colouring alone. Whitespace put in or taken out within a line
    /// is marked too (#86), unless whitespace is being ignored.
    static func compute(old: ArraySlice<String>, new: ArraySlice<String>,
                        ignoreWhitespace: Bool = false) -> (old: [[Range<Int>]], new: [[Range<Int>]])? {
        guard let a = tokenize(old), let b = tokenize(new), !a.isEmpty, !b.isEmpty else { return nil }
        guard let (blockA, blockB) = Myers.matches(a.map(\.hash), b.map(\.hash), maxEdits: 600) else { return nil }

        func byLine(_ tokens: [Token], count: Int) -> [[Int]] {
            var lines = [[Int]](repeating: [], count: count)
            for (i, t) in tokens.enumerated() where t.start >= 0 { lines[Int(t.line)].append(i) }
            return lines
        }
        let linesA = byLine(a, count: old.count), linesB = byLine(b, count: new.count)
        func visible(_ tokens: [Token], _ indices: [Int]) -> Int {
            indices.reduce(0) { tokens[$1].isSpace ? $0 : $0 + Int(tokens[$1].length) }
        }

        var matchedA = [Bool](repeating: false, count: a.count)
        var matchedB = [Bool](repeating: false, count: b.count)
        var common = false
        for (la, lb) in counterparts(a, blockA, b, blockB, newCount: new.count) {
            let ia = linesA[la], ib = linesB[lb]
            guard let (ma, mb) = Myers.matches(ia.map { a[$0].hash }, ib.map { b[$0].hash }, maxEdits: 600) else { continue }
            var shared = 0
            for (k, i) in ia.enumerated() where ma[k] && !a[i].isSpace { shared += Int(a[i].length) }
            guard shared > 0, Double(2 * shared) >= leastSimilarity * Double(visible(a, ia) + visible(b, ib)) else { continue }
            for (k, i) in ia.enumerated() where ma[k] { matchedA[i] = true }
            for (k, j) in ib.enumerated() where mb[k] { matchedB[j] = true }
            common = true
        }
        if !common { return nil }

        func ranges(_ tokens: [Token], _ matched: [Bool], lineCount: Int) -> [[Range<Int>]] {
            var result = [[Range<Int>]](repeating: [], count: lineCount)
            // Extent of each line's visible text, to spot lines that changed from end to end.
            var extents = [Range<Int>?](repeating: nil, count: lineCount)
            var open: (line: Int, start: Int, end: Int)?
            func close() {
                if let o = open { result[o.line].append(o.start..<o.end) }
                open = nil
            }
            for (i, t) in tokens.enumerated() {
                if t.start < 0 { close(); continue } // line break
                let line = Int(t.line)
                let tokenEnd = Int(t.start + t.length)
                if t.isSpace {
                    // Whitespace put in or taken out after a line's first word is a change of its own (#86): a
                    // space added before a bracket shows. Indentation never starts a range (re-indented code would
                    // otherwise light up as solid blocks), and a space both sides keep is bridged, so the changed
                    // words on either side of it merge.
                    guard !matched[i], !ignoreWhitespace, extents[line] != nil else { continue }
                } else {
                    extents[line] = (extents[line]?.lowerBound ?? Int(t.start))..<tokenEnd
                }
                if !matched[i] {
                    let end = Int(t.start + t.length)
                    if let o = open, o.line == line {
                        open = (line, o.start, end)
                    } else {
                        close()
                        open = (line, Int(t.start), end)
                    }
                } else {
                    close()
                }
            }
            close()
            // A line that differs in its entirety gains nothing from a second, darker highlight
            // on top of its band; keeping those lines plain makes the partial edits stand out.
            for line in 0..<lineCount where result[line].count == 1 {
                if let extent = extents[line], result[line][0].lowerBound <= extent.lowerBound,
                   result[line][0].upperBound >= extent.upperBound {
                    result[line] = []
                }
            }
            return result
        }
        return (ranges(a, matchedA, lineCount: old.count), ranges(b, matchedB, lineCount: new.count))
    }

    /// Pairs of lines (old, new) that are each other's counterpart: in the block's alignment, the line on the other
    /// side each shares the most text with, when each is the other's. Ties go to the earlier line.
    private static func counterparts(_ a: [Token], _ matchedA: [Bool], _ b: [Token], _ matchedB: [Bool], newCount: Int) -> [(Int, Int)] {
        // The k-th matched token of one side is the k-th of the other.
        var shared: [Int: Int] = [:]
        var j = 0
        for i in a.indices where matchedA[i] {
            while j < b.count, !matchedB[j] { j += 1 }
            guard j < b.count else { break }
            if a[i].start >= 0, !a[i].isSpace, b[j].start >= 0 {
                shared[Int(a[i].line) * newCount + Int(b[j].line), default: 0] += Int(a[i].length)
            }
            j += 1
        }
        var bestA: [Int: (line: Int, shared: Int)] = [:], bestB: [Int: (line: Int, shared: Int)] = [:]
        for (key, n) in shared {
            let la = key / newCount, lb = key % newCount
            if let best = bestA[la], best.shared > n || (best.shared == n && best.line < lb) {} else { bestA[la] = (lb, n) }
            if let best = bestB[lb], best.shared > n || (best.shared == n && best.line < la) {} else { bestB[lb] = (la, n) }
        }
        return bestA.compactMap { la, best in bestB[best.line]?.line == la ? (la, best.line) : nil }.sorted { $0.0 < $1.0 }
    }
}

/// Myers' O(ND) diff, used for word-level alignment inside a hunk.
enum Myers {
    /// Flags which elements of `a` and `b` belong to the longest common subsequence.
    /// Returns nil when more than `maxEdits` edits would be needed.
    static func matches<T: Equatable>(_ a: [T], _ b: [T], maxEdits: Int) -> (a: [Bool], b: [Bool])? {
        var matchedA = [Bool](repeating: false, count: a.count)
        var matchedB = [Bool](repeating: false, count: b.count)

        // Trim the common prefix and suffix; real edits are usually a small middle.
        var prefix = 0
        while prefix < a.count, prefix < b.count, a[prefix] == b[prefix] {
            matchedA[prefix] = true; matchedB[prefix] = true
            prefix += 1
        }
        var suffix = 0
        while suffix < a.count - prefix, suffix < b.count - prefix, a[a.count - 1 - suffix] == b[b.count - 1 - suffix] {
            matchedA[a.count - 1 - suffix] = true; matchedB[b.count - 1 - suffix] = true
            suffix += 1
        }
        let n = a.count - prefix - suffix, m = b.count - prefix - suffix
        if n == 0 || m == 0 { return (matchedA, matchedB) }

        let limit = min(n + m, maxEdits)
        let offset = limit + 1
        var v = [Int](repeating: 0, count: 2 * limit + 3)
        var trace: [[Int]] = []
        var solvedAt = -1

        outer: for d in 0...limit {
            trace.append(v)
            var k = -d
            while k <= d {
                var x: Int
                if k == -d || (k != d && v[offset + k - 1] < v[offset + k + 1]) {
                    x = v[offset + k + 1]
                } else {
                    x = v[offset + k - 1] + 1
                }
                var y = x - k
                while x < n, y < m, a[prefix + x] == b[prefix + y] { x += 1; y += 1 }
                v[offset + k] = x
                if x >= n, y >= m { solvedAt = d; break outer }
                k += 2
            }
        }
        guard solvedAt >= 0 else { return nil }

        var x = n, y = m
        var d = solvedAt
        while d >= 0 {
            let snapshot = trace[d]
            let k = x - y
            let prevK: Int
            if k == -d || (k != d && snapshot[offset + k - 1] < snapshot[offset + k + 1]) {
                prevK = k + 1
            } else {
                prevK = k - 1
            }
            let prevX = d == 0 ? 0 : snapshot[offset + prevK]
            let prevY = d == 0 ? 0 : prevX - prevK
            while x > prevX, y > prevY {
                x -= 1; y -= 1
                matchedA[prefix + x] = true
                matchedB[prefix + y] = true
            }
            x = prevX; y = prevY
            d -= 1
        }
        return (matchedA, matchedB)
    }
}

// MARK: - Loading

struct DiffRequest: Equatable {
    enum Source: Equatable {
        /// `base` (normally HEAD; the index for an unstaged change, #35) against the working tree.
        case worktree(base: String)
        /// `base` (HEAD) against what the index has: a staged change (#35). Neither side is the working tree.
        case staged(base: String)
        /// A commit against its first parent (nil parent means a root commit).
        case commit(hash: String, parent: String?)
        /// A plain file from the working tree, no comparison.
        case file
        /// A file as commit `hash` has it, on its own as a plain file shows (#119); never edited.
        case revision(hash: String)
        /// The file of that path in the folder `left` against the one in `root` (#146), both as they are on disk;
        /// never edited.
        case folders(left: URL)
        /// What one of Codex's turns did to the file (#206), as far as its record tells; never edited.
        case turn(CodexRecords.Turn)
    }

    var root: URL
    var path: String
    var oldPath: String?
    var kind: FileChange.Kind?
    var source: Source
    var ignoreWhitespace = false
    /// The index's blob of the file when a side is the index (#35): a request for the same file asks again when only
    /// the index changed.
    var indexVersion: String?

    /// A local change as the Changes list has it: the working tree against HEAD, or against the index in the
    /// staging-area mode; not against another commit.
    var isAgainstHead: Bool {
        if case .worktree(let base) = source { return base == "HEAD" || base == Git.emptyTree || base == Git.indexRev }
        return false
    }

    /// A staged change (#35): HEAD against the index.
    var isStaged: Bool {
        if case .staged = source { return true }
        return false
    }

    /// The commit whose version of the file is on the right: a commit's diff, or the file at a commit (#119).
    var commitShown: String? {
        switch source {
        case .commit(let hash, _), .revision(let hash): return hash
        default: return nil
        }
    }
}

enum DiffLoader {
    static let maxTextBytes = 12 * 1024 * 1024
    static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "tif", "heic", "ico", "icns", "pdf"]

    private static let scratch: URL = {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("dif-\(ProcessInfo.processInfo.processIdentifier)")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }()

    /// A directory of this process's own, removed when the app quits.
    static var scratchDirectory: URL { scratch }

    static func cleanup() {
        try? FileManager.default.removeItem(at: scratch)
    }

    /// `threePanes`: a file in conflict as three texts beside each other (#178), HEAD's version, the result and the
    /// incoming one. Where there are no three, or the file cannot be typed in, it comes as two, as it does without.
    static func load(_ request: DiffRequest, threePanes: Bool = false) async -> DiffDocument {
        let started = DispatchTime.now()
        let doc = await build(request, threePanes: threePanes)
        doc.loadMilliseconds = Double(DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds) / 1_000_000
        return doc
    }

    /// In place of a diff one side of which could not be read: never shown as if that side had no file (#172).
    private static func unread(_ error: Error) -> DiffDocument {
        let detail = L("DiffCode tries again by itself.", "稍后会自动重试。") + "\n" + error.localizedDescription
        let doc = DiffDocument.message(L("Could not read the file", "读取文件失败"), detail: detail)
        doc.isUnread = true
        return doc
    }

    /// A file in a folder being compared (#146); of a link, where it leads, as git keeps one.
    private static func readOrLink(_ folder: URL, _ path: String) -> Data? {
        let file = folder.appendingPathComponent(path).path
        if let target = try? FileManager.default.destinationOfSymbolicLink(atPath: file) { return Data(target.utf8) }
        return try? Data(contentsOf: URL(fileURLWithPath: file), options: .mappedIfSafe)
    }

    private static func build(_ request: DiffRequest, threePanes: Bool) async -> DiffDocument {
        let root = request.root
        let language = LanguageSpec.detect(path: request.path)
        let ext = (request.path as NSString).pathExtension.lowercased()

        var oldData: Data?
        var newData: Data?
        var leftTitle = "", rightTitle = ""

        switch request.source {
        case .file:
            do { newData = try await HostFiles.readOrExplain(root.appendingPathComponent(request.path)) } catch { return unread(error) }
            guard let data = newData else {
                if let commit = await Submodule.sides(request)?.new { return await submodule(commit, request) }
                return .message(L("File not found", "文件不存在"), detail: request.path)
            }
            if imageExtensions.contains(ext) {
                return DiffDocument(left: .empty, right: .empty, hunks: [], language: .plain,
                                    content: .image(old: nil, new: data), isPlainFile: true)
            }
            if TextCodec.looksBinary(data) {
                return .message(L("Binary file", "二进制文件"), detail: data.count.byteSizeString)
            }
            if data.count > maxTextBytes {
                return .message(L("File too large to display", "文件过大，无法显示"), detail: data.count.byteSizeString)
            }
            let (buffer, editing) = await makeWorktreeSide(data, language, url: root.appendingPathComponent(request.path), base: nil)
            let doc = DiffDocument(left: .empty, right: buffer, hunks: [], language: language, isPlainFile: true)
            doc.editing = editing
            return doc

        case .revision(let hash):
            do { newData = try await Git.readBlob(rev: hash, path: request.path, in: root) } catch { return unread(error) }
            guard let data = newData else {
                if let commit = await Submodule.sides(request)?.new { return await submodule(commit, request, title: String(hash.prefix(7))) }
                return .message(L("Not in this commit", "这次提交里没有这个文件"), detail: "\(request.path) @ \(hash.prefix(7))")
            }
            if imageExtensions.contains(ext) {
                return DiffDocument(left: .empty, right: .empty, hunks: [], language: .plain,
                                    content: .image(old: nil, new: data), isPlainFile: true)
            }
            if TextCodec.looksBinary(data) {
                return .message(L("Binary file", "二进制文件"), detail: data.count.byteSizeString)
            }
            if data.count > maxTextBytes {
                return .message(L("File too large to display", "文件过大，无法显示"), detail: data.count.byteSizeString)
            }
            let doc = DiffDocument(left: .empty, right: await makeBuffer(data, language), hunks: [], language: language, isPlainFile: true)
            doc.rightTitle = String(hash.prefix(7))
            return doc

        case .turn(let turn):
            return document(of: turn, language, ignoreWhitespace: request.ignoreWhitespace)

        case .worktree(let base):
            if threePanes {
                do { if let doc = try await threeWay(request, language) { return doc } } catch { return unread(error) }
            }
            let hasOld = request.kind != .added && request.kind != .untracked
            let hasNew = request.kind != .deleted
            async let old: Data? = hasOld ? Git.readBlob(rev: base, path: request.oldPath ?? request.path, in: root) : nil
            async let new: Data? = hasNew ? HostFiles.readOrExplain(root.appendingPathComponent(request.path)) : nil
            do { (oldData, newData) = try await (old, new) } catch { return unread(error) }
            // A commit compared with is named by its short hash, as in a commit's own diff.
            switch base {
            case Git.emptyTree: leftTitle = L("Empty", "空")
            case Git.indexRev: leftTitle = L("Staged", "暂存区")
            case ConflictBase.base.rev: leftTitle = L("Base (common ancestor)", "共同祖先")
            case ConflictBase.incoming.rev: leftTitle = L("Incoming", "传入的版本")
            default: leftTitle = base.count == 40 && base.allSatisfy(\.isHexDigit) ? String(base.prefix(7)) : base
            }
            rightTitle = request.kind == .conflicted ? L("Result (Working Tree)", "合并结果（工作区）") : L("Working Tree", "工作区")

        case .staged(let base):
            let hasOld = request.kind != .added && base != Git.emptyTree
            let hasNew = request.kind != .deleted
            async let old: Data? = hasOld ? Git.readBlob(rev: base, path: request.oldPath ?? request.path, in: root) : nil
            async let new: Data? = hasNew ? Git.readBlob(rev: Git.indexRev, path: request.path, in: root) : nil
            do { (oldData, newData) = try await (old, new) } catch { return unread(error) }
            leftTitle = base == Git.emptyTree ? L("Empty", "空") : base
            rightTitle = L("Staged", "暂存区")

        case .commit(let hash, let parent):
            let hasOld = request.kind != .added && parent != nil
            let hasNew = request.kind != .deleted
            async let old: Data? = hasOld ? Git.readBlob(rev: parent ?? "", path: request.oldPath ?? request.path, in: root) : nil
            async let new: Data? = hasNew ? Git.readBlob(rev: hash, path: request.path, in: root) : nil
            do { (oldData, newData) = try await (old, new) } catch { return unread(error) }
            leftTitle = parent.map { String($0.prefix(7)) } ?? L("Empty", "空")
            rightTitle = String(hash.prefix(7))

        case .folders(let left):
            let missing = L("Not in this folder", "这个文件夹里没有")
            if request.kind != .added { oldData = readOrLink(left, request.path) }
            if request.kind != .deleted { newData = readOrLink(root, request.path) }
            let names = FolderComparison.names(left.path, root.path)
            leftTitle = request.kind == .added ? missing : names.0
            rightTitle = request.kind == .deleted ? missing : names.1
        }

        func finish(_ doc: DiffDocument) -> DiffDocument {
            doc.leftTitle = leftTitle
            doc.rightTitle = rightTitle
            return doc
        }

        var isSubmodule = false
        if oldData == nil && newData == nil {
            // The slash is how git lists a folder it does not look into: a repository in it that is no submodule.
            if request.path.hasSuffix("/") {
                return finish(.message(L("A repository of its own", "独立的仓库"),
                                       detail: L("This folder is a git repository. What changes in it is not part of this one.",
                                                 "这个文件夹本身是一个 git 仓库，里面的改动不算在当前仓库里。")))
            }
            guard let sides = await Submodule.sides(request) else {
                return finish(.message(L("Nothing to show", "没有可显示的内容"),
                                       detail: L("The file does not exist on either side.", "文件在两侧都不存在。")))
            }
            (oldData, newData, isSubmodule) = (sides.old, sides.new, true)
        }
        if imageExtensions.contains(ext), !isSubmodule {
            return finish(DiffDocument(left: .empty, right: .empty, hunks: [], language: .plain,
                                       content: .image(old: oldData, new: newData)))
        }
        if (oldData.map(TextCodec.looksBinary) ?? false) || (newData.map(TextCodec.looksBinary) ?? false) {
            let sizes = [oldData?.count.byteSizeString, newData?.count.byteSizeString].compactMap { $0 }.joined(separator: " → ")
            return finish(.message(L("Binary file changed", "二进制文件有变化"), detail: sizes))
        }
        if max(oldData?.count ?? 0, newData?.count ?? 0) > maxTextBytes {
            return finish(.message(L("File too large to diff", "文件过大，无法比较"),
                                   detail: max(oldData?.count ?? 0, newData?.count ?? 0).byteSizeString))
        }

        // Decode and highlight both sides in parallel. The working tree side is read so that it can be edited.
        let (oldBytes, newBytes, lexer) = (oldData, newData, isSubmodule ? .plain : language)
        var worktreeURL: URL?
        if case .worktree = request.source, newBytes != nil, !isSubmodule { worktreeURL = root.appendingPathComponent(request.path) }
        let url = worktreeURL
        async let leftBuffer: TextBuffer = makeBuffer(oldBytes, lexer)
        async let rightSide: (TextBuffer, EditInfo?) = makeRightSide(newBytes, lexer, worktree: url, base: oldBytes)
        async let rawHunks: [Hunk]? = computeHunks(old: oldBytes, new: newBytes, ignoreWhitespace: request.ignoreWhitespace)
        let left = await leftBuffer
        let (right, editing) = await rightSide

        var hunks: [Hunk]
        if oldData == nil {
            // A new file: every line is added. An empty one has nothing to show, though it has a line to type on.
            hunks = (newData?.isEmpty ?? true) ? [] : [Hunk(leftStart: 0, leftCount: 0, rightStart: 0, rightCount: right.lines.count)]
            _ = await rawHunks
        } else if newData == nil {
            hunks = left.lines.isEmpty ? [] : [Hunk(leftStart: 0, leftCount: left.lines.count, rightStart: 0, rightCount: 0)]
            _ = await rawHunks
        } else if let computed = await rawHunks {
            hunks = computed
        } else {
            let doc = DiffDocument.message(L("Could not compute diff", "无法计算差异"), detail: request.path)
            doc.isUnread = true
            return finish(doc)
        }
        addInlineHighlights(&hunks, left: left.lines, right: right.lines, ignoreWhitespace: request.ignoreWhitespace)

        let doc = DiffDocument(left: left, right: right, hunks: hunks, language: lexer)
        doc.editing = editing
        if isSubmodule { markSubmodule(doc, request) }
        doc.note = note(hunks: hunks, old: oldData, new: newData, ignoreWhitespace: request.ignoreWhitespace)
        doc.leftFile = SideFile(oldData)
        doc.rightFile = SideFile(newData)
        return finish(doc)
    }

    /// What a turn of Codex's changed (#206): the lines its patches name, each with its number in the file.
    private static func document(of turn: CodexRecords.Turn, _ language: LanguageSpec, ignoreWhitespace: Bool) -> DiffDocument {
        let made = ignoreWhitespace ? turn.comparison.ignoringWhitespace() : turn.comparison
        if made.isEmpty {
            return .message(L("No lines changed", "没有改动任何行"), detail: turn.isNew ? L("The turn made an empty file.", "这一轮新建了一个空文件。") : "")
        }
        func buffer(_ side: PatchedFile.Comparison.Side) -> TextBuffer {
            let buffer = TextBuffer(lines: side.lines, numbers: side.numbers)
            // Each stretch by itself: whether a comment or a string goes on from the lines left out is not known.
            for (index, stretch) in side.lines.indices.split(whereSeparator: { side.numbers[$0] == 0 }).enumerated() {
                if index > 0 { buffer.spans.append([SyntaxSpan(start: 0, length: Int32(PatchedFile.Comparison.leftOut.utf16.count), kind: .comment)]) }
                buffer.spans += Highlighter.highlight(Array(side.lines[stretch]), language: language)
            }
            return buffer
        }
        let left = buffer(made.left), right = buffer(made.right)
        var hunks = made.hunks
        addInlineHighlights(&hunks, left: left.lines, right: right.lines, ignoreWhitespace: ignoreWhitespace)
        let doc = DiffDocument(left: left, right: right, hunks: hunks, language: language)
        (doc.leftTitle, doc.rightTitle) = (L("Before this turn", "这一轮之前"), L("After this turn", "这一轮之后"))
        (doc.leftFile.exists, doc.rightFile.exists) = (!turn.isNew, !turn.isGone)
        // The records do not tell; as most files have it.
        (doc.leftFile.finalNewline, doc.rightFile.finalNewline) = (true, true)
        if hunks.isEmpty {
            doc.note = made.hunks == turn.comparison.hunks ? L("Changed, and put back as it was", "改过，又改回了原样") : L("Only whitespace differs", "仅空白字符不同")
        }
        return doc
    }

    /// A submodule on its own, as a plain file shows: the commit it is at, or was at in the commit `title` names.
    private static func submodule(_ commit: Data, _ request: DiffRequest, title: String = "") async -> DiffDocument {
        let doc = DiffDocument(left: .empty, right: await makeBuffer(commit, .plain), hunks: [], language: .plain, isPlainFile: true)
        doc.rightTitle = title
        markSubmodule(doc, request)
        return doc
    }

    /// Where a file could be typed in, a submodule says why it cannot.
    private static func markSubmodule(_ doc: DiffDocument, _ request: DiffRequest) {
        doc.isSubmodule = true
        switch request.source {
        case .worktree, .file:
            guard !doc.right.lines.isEmpty else { return }
            doc.editing = EditInfo(readOnlyReason: L("The commit a submodule is at · read-only", "子模块所在的提交 · 只读"))
        default:
            return
        }
    }

    /// Word-level highlights for the changed lines of each modified hunk (left alone above 200 lines a side).
    static func addInlineHighlights(_ hunks: inout [Hunk], left: [String], right: [String], ignoreWhitespace: Bool) {
        for index in hunks.indices where hunks[index].kind == .modified {
            let h = hunks[index]
            guard h.leftCount <= 200, h.rightCount <= 200,
                  h.leftStart + h.leftCount <= left.count, h.rightStart + h.rightCount <= right.count,
                  let inline = InlineDiff.compute(old: left[h.leftStart..<(h.leftStart + h.leftCount)],
                                                  new: right[h.rightStart..<(h.rightStart + h.rightCount)],
                                                  ignoreWhitespace: ignoreWhitespace) else { continue }
            hunks[index].leftInline = inline.old
            hunks[index].rightInline = inline.new
        }
    }

    /// Said over a diff with no differences in it, when both sides exist. The lines can be the same while the bytes
    /// are not: line endings git converts (`core.autocrlf`), or the same text in another encoding.
    static func note(hunks: [Hunk], old: Data?, new: Data?, ignoreWhitespace: Bool) -> String? {
        guard hunks.isEmpty, let old, let new else { return nil }
        if old == new { return L("Contents are identical", "内容完全相同") }
        return ignoreWhitespace ? L("Only whitespace differs", "仅空白字符不同") : onlyBytesDiffer
    }

    /// Of two files whose lines are the same and whose bytes are not.
    static var onlyBytesDiffer: String { L("Only line endings or encoding differ", "仅换行符或编码不同") }

    private static func makeRightSide(_ data: Data?, _ language: LanguageSpec, worktree url: URL?, base: Data?) async -> (TextBuffer, EditInfo?) {
        if let data, let url { return await makeWorktreeSide(data, language, url: url, base: base) }
        return (await makeBuffer(data, language), nil)
    }

    /// The working tree side of a document: decoded so that it can be written back where that is possible,
    /// and highlighted keeping the lexer states that editing needs. Otherwise read as any other side, with the reason.
    static func makeWorktreeSide(_ data: Data, _ language: LanguageSpec, url: URL, base: Data?) async -> (TextBuffer, EditInfo?) {
        var info = EditInfo()
        // On another computer (#13) asked there; the file is written there in place, as here.
        let remote = url.isSSH ? await HostFiles.info(url) : nil
        let type = url.isSSH ? nil : (try? FileManager.default.attributesOfItem(atPath: url.path))?[.type] as? FileAttributeType
        let writable = url.isSSH ? remote?.writable == true : FileManager.default.isWritableFile(atPath: url.path)
        if url.isSSH, remote == nil {
            info.readOnlyReason = L("Could not be checked over SSH · read-only", "无法通过 SSH 检查这个文件 · 只读")
        } else if type == .typeSymbolicLink || remote?.kind == .link {
            info.readOnlyReason = L("A symbolic link · read-only", "符号链接 · 只读")
        } else if !writable {
            // Read-only permissions, or locked in the Finder.
            info.readOnlyReason = L("No permission to write it · read-only", "没有写入权限 · 只读")
        } else if data.count > TextEditing.maxEditableBytes {
            info.readOnlyReason = L("Larger than 4 MB · read-only", "文件超过 4 MB · 只读")
        } else if let text = TextCodec.decodeForEditing(data) {
            if text.lines.contains(where: { $0.utf8.count > TextEditing.maxLineBytes }) {
                info.readOnlyReason = L("Has lines too long to edit · read-only", "有过长的行 · 只读")
            } else {
                info.format = text.format
                info.crlf = text.crlf
                info.fingerprint = TextCodec.fingerprint(data)
                if url.isSSH { info.checksum = TextCodec.posixChecksum(data) }
                info.base = base
                let buffer = TextBuffer(lines: text.lines)
                let colours = Highlighter.highlightTracking(text.lines, language: language)
                buffer.spans = colours.spans
                buffer.states = colours.states
                return (buffer, info)
            }
        } else {
            info.readOnlyReason = L("Its encoding cannot be written back exactly · read-only", "编码无法原样写回 · 只读")
        }
        return (await makeBuffer(data, language), info)
    }

    static func makeBuffer(_ data: Data?, _ language: LanguageSpec) async -> TextBuffer {
        guard let data else { return .empty }
        let buffer = TextBuffer(lines: TextCodec.splitLines(TextCodec.decode(data)))
        if data.count <= 4 * 1024 * 1024 {
            buffer.spans = Highlighter.highlight(buffer.lines, language: language)
        }
        return buffer
    }

    /// Line-level hunks via `git diff --no-index` on the exact text being displayed, so the
    /// hunks always agree with the text on screen regardless of filters, renames or repo state.
    /// Lines are the same when their text is: how they end shows nowhere, and the repository's own rules, which may have
    /// git turn CRLF into LF, do not reach the scratch files (with them unheeded, every line showed as changed).
    /// Nil when git could not compare them.
    /// - Parameter environment: added to git's (tests give it settings of their own).
    static func computeHunks(old: Data?, new: Data?, ignoreWhitespace: Bool,
                             environment: [String: String] = [:]) async -> [Hunk]? {
        guard var old, var new else { return [] }
        if old == new { return [] }
        // Git takes UTF-16 for binary (it is full of zero bytes). As UTF-8 the lines are the same lines.
        if HunkPatch.isUTF16(old) || HunkPatch.isUTF16(new) {
            old = Data(TextCodec.decode(old).utf8)
            new = Data(TextCodec.decode(new).utf8)
        }
        (old, new) = (LineEndings.plain(old), LineEndings.plain(new))
        if old == new { return [] }
        let id = UUID().uuidString
        let a = scratch.appendingPathComponent("\(id).a"), b = scratch.appendingPathComponent("\(id).b")
        defer {
            try? FileManager.default.removeItem(at: a)
            try? FileManager.default.removeItem(at: b)
        }
        do {
            try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
            try old.write(to: a)
            try new.write(to: b)
        } catch {
            return nil
        }
        // DiffCode shows these files as text. The user's own gitattributes still apply to them: without `--text` a
        // rule such as `*.a binary` (in common templates) has git call them binary, and a textconv driver would compare
        // something else than what is shown.
        // Patience goes by the lines both versions have once. Histogram takes a line for rare that is so in the old one
        // alone, and matched added code with old code it only looks like (#173); git's default matches brackets and blank
        // lines across paragraphs more often, and `minimal` takes seconds for some large files.
        var args = ["diff", "--no-index", "--no-color", "--no-ext-diff", "--no-textconv", "--text", "-U0",
                    "--diff-algorithm=patience"]
        if ignoreWhitespace { args.append("-w") }
        args += [a.lastPathComponent, b.lastPathComponent]
        guard let output = try? await Git.run(args, in: scratch, okStatuses: [0, 1], environment: environment) else { return nil }
        let parsed = DiffParser.parseHunks(output)
        // Files git did not compare line by line are not files without differences.
        return parsed.binary ? nil : parsed.hunks
    }
}
