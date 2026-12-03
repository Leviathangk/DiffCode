import Foundation

/// Soft wrapping and folding for the code canvas: where long lines break into visual rows, which unchanged rows
/// are folded away, and where every row of each pane starts once rows can be other than one line tall.
///
/// Positions are counted in visual rows ("units"); a unit is one line height. Without wrapping or folding a row is
/// one unit, and the canvas does not use this at all.
///
/// A fold's first row is one unit tall, for the bar that stands in for it; its other rows take none.
///
/// Side by side, a pair of lines in an unchanged run is as tall as the taller of the two, so unchanged code stays
/// level across the divider. A change keeps each side's own heights and spans the taller side, the way it spans
/// the side with more lines when nothing wraps.
final class WrapLayout {
    /// The width each side's breaks were found for; negative when they have to be found again.
    var widths: [CGFloat] = [-1, -1]
    /// Per side, per line: where each visual row after the first starts (UTF-16 offsets), or nil for one row.
    var breaks: [[[Int32]?]] = [[], []]

    /// The rows below are out of date (the breaks, the hunks or the mode changed).
    var needsLayout = true
    private(set) var sideBySide = false
    /// Per pane, the unit at which each row starts, plus the total at the end.
    private(set) var tops: [[Int]] = [[0], [0]]
    /// Side by side: the unit at which each segment starts, plus the total at the end.
    private(set) var segmentStarts: [Int] = [0]
    /// Side by side: the segment each hunk is.
    private var hunkSegments: [Int] = []
    /// Units in the whole scroll space.
    private(set) var total = 0
    /// The runs of unchanged rows folded away, in order (see `Fold`).
    private(set) var folds: [Fold] = []

    /// Lines laid out to find their breaks: where each of their UTF-16 offsets lands, by text (see
    /// `CodeCanvasView.laidOutOffsets`), and how many offsets that is.
    var laidOut: [String: [Float]] = [:]
    var laidOutCount = 0

    func reset() {
        widths = [-1, -1]
        breaks = [[], []]
        laidOut = [:]
        laidOutCount = 0
        needsLayout = true
    }

    /// Visual rows a line of a side takes.
    func rows(_ side: Side, _ line: Int) -> Int {
        let lines = breaks[side.rawValue]
        guard line >= 0, line < lines.count, let b = lines[line] else { return 1 }
        return b.count + 1
    }

    /// Where visual row `sub` of a line starts and ends (UTF-16 offsets; the last row ends at `Int.max`).
    func span(_ side: Side, _ line: Int, sub: Int) -> Range<Int> {
        let lines = breaks[side.rawValue]
        guard line >= 0, line < lines.count, let b = lines[line] else { return 0..<Int.max }
        let start = sub <= 0 ? 0 : Int(b[min(sub, b.count) - 1])
        let end = sub < b.count ? Int(b[max(0, sub)]) : Int.max
        return start..<end
    }

    /// The visual row of a line that `column` is on: a column at a break starts the next row.
    func sub(_ side: Side, _ line: Int, column: Int) -> Int {
        let lines = breaks[side.rawValue]
        guard line >= 0, line < lines.count, let b = lines[line] else { return 0 }
        var lo = 0, hi = b.count
        while lo < hi {
            let mid = (lo + hi) / 2
            if Int(b[mid]) <= column { lo = mid + 1 } else { hi = mid }
        }
        return lo
    }

    // MARK: Rows

    private func paneIndex(_ pane: Side) -> Int { sideBySide ? pane.rawValue : 1 }

    func top(_ pane: Side, _ row: Int) -> Int {
        let t = tops[paneIndex(pane)]
        return t[min(max(0, row), t.count - 1)]
    }

    func paneTotal(_ pane: Side) -> Int { tops[paneIndex(pane)].last ?? 0 }

    /// The row a unit falls in. Past either end it counts on in single units, as rows would without wrapping.
    func row(_ pane: Side, atUnit unit: Int) -> Int {
        let t = tops[paneIndex(pane)]
        let count = t.count - 1
        if unit < 0 { return unit }
        if unit >= t[count] { return count + (unit - t[count]) }
        var lo = 0, hi = count - 1
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            if t[mid] <= unit { lo = mid } else { hi = mid - 1 }
        }
        return lo
    }

    // MARK: Building

    func build(_ doc: DiffDocument, mode: CodeCanvasView.Mode, folds: [Fold] = []) {
        needsLayout = false
        sideBySide = mode == .sideBySide
        self.folds = folds
        func prefix(_ heights: [Int]) -> [Int] {
            var result = [Int](repeating: 0, count: heights.count + 1)
            for (i, h) in heights.enumerated() { result[i + 1] = result[i] + h }
            return result
        }
        func folded(_ heights: [Int], pane: Int) -> [Int] {
            guard !folds.isEmpty else { return heights }
            var heights = heights
            for fold in folds {
                let rows = fold.rows[pane].clamped(to: 0..<heights.count)
                for row in rows { heights[row] = row == rows.lowerBound ? 1 : 0 }
            }
            return heights
        }
        switch mode {
        case .single:
            tops = [[0], prefix(folded((0..<doc.right.lines.count).map { rows(.right, $0) }, pane: 1))]
            total = tops[1].last ?? 0
            segmentStarts = [0]
            hunkSegments = []
        case .unified:
            tops = [[0], prefix(folded(doc.unifiedRows.map { $0.kind == .removed ? rows(.left, Int($0.left)) : rows(.right, Int($0.right)) }, pane: 1))]
            total = tops[1].last ?? 0
            segmentStarts = [0]
            hunkSegments = []
        case .sideBySide:
            var left = (0..<doc.left.lines.count).map { rows(.left, $0) }
            var right = (0..<doc.right.lines.count).map { rows(.right, $0) }
            for s in doc.segments where s.hunk < 0 {
                for k in 0..<min(s.leftCount, s.rightCount) {
                    let l = s.leftStart + k, r = s.rightStart + k
                    guard l < left.count, r < right.count else { break }
                    let height = max(left[l], right[r])
                    left[l] = height
                    right[r] = height
                }
            }
            tops = [prefix(folded(left, pane: 0)), prefix(folded(right, pane: 1))]
            var starts: [Int] = []
            starts.reserveCapacity(doc.segments.count + 1)
            hunkSegments = [Int](repeating: 0, count: doc.hunks.count)
            var v = 0
            for (index, s) in doc.segments.enumerated() {
                starts.append(v)
                if s.hunk >= 0, s.hunk < hunkSegments.count { hunkSegments[s.hunk] = index }
                v += max(top(.left, s.leftStart + s.leftCount) - top(.left, s.leftStart),
                         top(.right, s.rightStart + s.rightCount) - top(.right, s.rightStart))
            }
            starts.append(v)
            segmentStarts = starts
            total = v
        }
    }

    // MARK: Folds

    /// The fold a row of a pane is in, if it is in one.
    func fold(_ pane: Side, row: Int) -> Int? {
        let p = paneIndex(pane)
        var lo = 0, hi = folds.count
        while lo < hi {
            let mid = (lo + hi) / 2
            if folds[mid].rows[p].upperBound <= row { lo = mid + 1 } else { hi = mid }
        }
        return lo < folds.count && folds[lo].rows[p].contains(row) ? lo : nil
    }

    /// Whether a row of a pane is folded away: its text is not drawn (its fold's bar is, on the fold's first row).
    func isFolded(_ pane: Side, row: Int) -> Bool { fold(pane, row: row) != nil }

    /// The fold whose bar is on a row of a pane, if one is.
    func foldBar(_ pane: Side, row: Int) -> Int? {
        guard let index = fold(pane, row: row), folds[index].rows[paneIndex(pane)].lowerBound == row else { return nil }
        return index
    }

    /// The fold that holds a line of the right side, if one does.
    func fold(rightLine line: Int) -> Int? {
        var lo = 0, hi = folds.count
        while lo < hi {
            let mid = (lo + hi) / 2
            if folds[mid].lines.upperBound <= line { lo = mid + 1 } else { hi = mid }
        }
        return lo < folds.count && folds[lo].lines.contains(line) ? lo : nil
    }

    // MARK: Side-by-side scroll mapping

    private func segment(atUnit v: Double) -> Int {
        var lo = 0, hi = max(0, segmentStarts.count - 2)
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            if Double(segmentStarts[mid]) <= v { lo = mid } else { hi = mid - 1 }
        }
        return lo
    }

    /// Fractional unit positions in each pane for a unit of the scroll space (as `DiffDocument.panePositions`).
    func panePositions(_ doc: DiffDocument, forUnit v: Double) -> (left: Double, right: Double) {
        guard !doc.segments.isEmpty, segmentStarts.count == doc.segments.count + 1 else { return (0, 0) }
        let i = segment(atUnit: v)
        let s = doc.segments[i]
        let start = segmentStarts[i], span = segmentStarts[i + 1] - start
        let t = span > 0 ? min(1, max(0, (v - Double(start)) / Double(span))) : 0
        let l0 = top(.left, s.leftStart), l1 = top(.left, s.leftStart + s.leftCount)
        let r0 = top(.right, s.rightStart), r1 = top(.right, s.rightStart + s.rightCount)
        return (Double(l0) + t * Double(l1 - l0), Double(r0) + t * Double(r1 - r0))
    }

    /// The unit of the scroll space that a row of the scroll space without wrapping (a virtual line side by side,
    /// a row otherwise) has moved to.
    func unit(forRow row: Double, _ doc: DiffDocument) -> Double {
        guard sideBySide else {
            let r = Int(floor(row))
            return Double(top(.right, r)) + (row - Double(r)) * Double(top(.right, r + 1) - top(.right, r))
        }
        guard !doc.segments.isEmpty, segmentStarts.count == doc.segments.count + 1 else { return 0 }
        var lo = 0, hi = doc.segments.count - 1
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            if Double(doc.segments[mid].virtualStart) <= row { lo = mid } else { hi = mid - 1 }
        }
        let s = doc.segments[lo]
        let t = s.span > 0 ? min(1, max(0, (row - Double(s.virtualStart)) / Double(s.span))) : 0
        return Double(segmentStarts[lo]) + t * Double(segmentStarts[lo + 1] - segmentStarts[lo])
    }

    /// The other way: the row of the scroll space without wrapping at a unit.
    func row(forUnit v: Double, _ doc: DiffDocument) -> Double {
        guard sideBySide else { return Double(row(.right, atUnit: Int(floor(v)))) }
        guard !doc.segments.isEmpty, segmentStarts.count == doc.segments.count + 1 else { return 0 }
        let i = segment(atUnit: v)
        let s = doc.segments[i]
        let start = segmentStarts[i], span = segmentStarts[i + 1] - start
        let t = span > 0 ? min(1, max(0, (v - Double(start)) / Double(span))) : 0
        return Double(s.virtualStart) + t * Double(s.span)
    }

    /// Where a hunk starts in the scroll space and how many units it spans there.
    func hunkUnits(_ index: Int, row: Int, _ doc: DiffDocument) -> (start: Int, span: Int) {
        if sideBySide {
            guard index < hunkSegments.count, hunkSegments[index] + 1 < segmentStarts.count else { return (0, 0) }
            let s = hunkSegments[index]
            return (segmentStarts[s], segmentStarts[s + 1] - segmentStarts[s])
        }
        let hunk = doc.hunks[index]
        let start = top(.right, row)
        return (start, top(.right, row + hunk.leftCount + hunk.rightCount) - start)
    }

    // MARK: Breaking lines

    private static func isSpace(_ c: UInt16) -> Bool { c == 32 || c == 9 }

    /// CJK characters and their punctuation, between which a line may break.
    private static func isIdeographic(_ c: UInt16) -> Bool {
        (c >= 0x2E80 && c <= 0x9FFF) || (c >= 0xAC00 && c <= 0xD7AF) || (c >= 0xF900 && c <= 0xFAFF) || (c >= 0xFF00 && c <= 0xFFEF)
    }

    /// CJK marks that do not start a row (closing ones, small kana) and that do not end one (opening ones).
    private static let noStart = Set("，。、；：？！）」』】》〉〕｝］’”…‥・ーゝゞ々〻ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ％".utf16)
    private static let noEnd = Set("（「『【《〈〔｛［‘“".utf16)

    /// How far the rows after a line's first are indented: as far as the line itself is, so wrapped code keeps its
    /// shape, unless that would leave them less than half the width.
    static func indent(of text: String, width: CGFloat, charWidth: CGFloat) -> CGFloat {
        var columns = 0
        for b in text.utf8 {
            if b == 32 { columns += 1 } else if b == 9 { columns += 4 - columns % 4 } else { break }
        }
        let indent = CGFloat(columns) * charWidth
        return indent <= width / 2 ? indent : 0
    }

    /// How far a tab at `x` goes: to the next stop, with stops every `interval` (CoreText's default ones).
    static func tabAdvance(at x: CGFloat, interval: CGFloat) -> CGFloat {
        ((x / interval + 0.001).rounded(.down) + 1) * interval - x
    }

    /// Where a line breaks to fit `width`: after the spaces that end a row, else at the last place on the row where
    /// a line may break (after a space, or beside a CJK character), else between two characters. A CJK mark that
    /// may not start a row takes the character before it along, and one that may not end a row moves down. Rows
    /// after the first are `indent` narrower. Nil when the line fits. Assumes left-to-right text, as code nearly
    /// always is.
    ///
    /// `unit` gives the line's UTF-16, `boundary` whether a character starts at an offset, and `advance` how far
    /// the unit at an offset goes when it starts at `x`.
    @inline(__always)
    static func breaks(count: Int, width: CGFloat, indent: CGFloat, unit: (Int) -> UInt16, boundary: (Int) -> Bool,
                       advance: (Int, CGFloat) -> CGFloat) -> [Int32]? {
        guard count > 1, width > 0 else { return nil }
        func mayBreak(before i: Int) -> Bool {
            isSpace(unit(i - 1)) || isIdeographic(unit(i - 1)) || isIdeographic(unit(i))
        }
        var result: [Int32] = []
        var start = 0, startX: CGFloat = 0
        var last = 0 // the last place on the row where it may break; none while not past `start`
        var i = 0, x: CGFloat = 0
        while i < count {
            let w = advance(i, x)
            if i > start, boundary(i) {
                if x + w - startX > (start == 0 ? width : width - indent) {
                    // This character runs past the edge: the row ends before it, or where it last may end.
                    var b = i
                    if isSpace(unit(i)) {
                        // Spaces at the break hang off the end of the row rather than start the next.
                        while b < count, isSpace(unit(b)) { b += 1 }
                        guard b < count else { break }
                    } else if !mayBreak(before: i), last > start {
                        b = last
                    }
                    for _ in 0..<3 where noStart.contains(unit(b)) || noEnd.contains(unit(b - 1)) {
                        var p = b - 1
                        while p > start, !boundary(p) { p -= 1 }
                        guard p > start, !isSpace(unit(p)) else { break }
                        b = p
                    }
                    var bx = startX
                    for k in start..<b { bx += advance(k, bx) }
                    result.append(Int32(b))
                    guard result.count < 20_000 else { break }
                    start = b
                    startX = bx
                    last = 0
                    i = b
                    x = bx
                    continue
                }
                if mayBreak(before: i) { last = i }
            }
            x += w
            i += 1
        }
        return result.isEmpty ? nil : result
    }
}

/// A run of unchanged lines folded away, so that only the changes and a few lines around them show.
struct Fold: Equatable {
    /// The rows it takes in each pane (left, right): the lines of that side side by side, and the same rows of the
    /// unified view in both otherwise.
    var rows: [Range<Int>]
    /// The lines of the right side it holds.
    var lines: Range<Int>

    /// Fewer lines than this are left unfolded: the bar would take nearly the room they do.
    static let least = 2

    /// The folds for a document: unchanged runs, less `context` lines next to each change, that hold no line of
    /// `expanded` (lines of the right side unfolded by hand). A file without changes folds whole.
    static func folds(_ doc: DiffDocument, mode: CodeCanvasView.Mode, context: Int, expanded: [Range<Int>]) -> [Fold] {
        guard case .text = doc.content, !doc.isPlainFile else { return [] }
        let context = max(0, context)
        var folds: [Fold] = []
        func add(_ rows: [Range<Int>], lines: Range<Int>) {
            guard lines.count >= least, !expanded.contains(where: { $0.overlaps(lines) }) else { return }
            folds.append(Fold(rows: rows, lines: lines))
        }
        switch mode {
        case .single:
            return []
        case .sideBySide:
            let segments = doc.segments
            for (index, s) in segments.enumerated() where s.hunk < 0 {
                let count = min(s.leftCount, s.rightCount)
                let lead = index > 0 ? context : 0
                let trail = index < segments.count - 1 ? context : 0
                guard count - lead - trail >= least else { continue }
                let left = (s.leftStart + lead)..<(s.leftStart + count - trail)
                let right = (s.rightStart + lead)..<(s.rightStart + count - trail)
                add([left, right], lines: right)
            }
        case .unified:
            let rows = doc.unifiedRows
            var start = 0
            while start < rows.count {
                guard rows[start].kind == .context else { start += 1; continue }
                var end = start
                while end < rows.count, rows[end].kind == .context { end += 1 }
                let lead = start > 0 ? context : 0
                let trail = end < rows.count ? context : 0
                if end - start - lead - trail >= least {
                    let range = (start + lead)..<(end - trail)
                    let first = Int(rows[range.lowerBound].right), last = Int(rows[range.upperBound - 1].right)
                    add([range, range], lines: first..<(last + 1))
                }
                start = end
            }
        }
        return folds
    }
}
