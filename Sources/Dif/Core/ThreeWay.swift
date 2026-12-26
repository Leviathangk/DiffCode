import Foundation

/// A file git left conflicts in, as three panes show it (#178): HEAD's version, the result, and the incoming one. This
/// keeps track of the conflicts in the result, open and resolved, in order.
///
/// In the result a conflict that is still open stands as the common ancestor has it, without git's marker lines. The
/// file itself keeps the markers until the conflict is resolved: whatever reads it meanwhile (git, another editor, this
/// app started anew) finds the rest still to do, and nothing is lost by leaving in the middle of it.
struct ThreeWayMerge: Equatable, Sendable {
    /// Compares two texts line by line, as `DiffLoader.computeHunks` does; nil when that could not be done.
    typealias Compare = @Sendable ([String], [String]) async -> [Hunk]?

    /// The versions a file in conflict was merged from, in lines. A file both sides added has no common ancestor.
    struct Versions: Equatable, Sendable {
        var base: [String]?
        var ours: [String]
        var theirs: [String]
    }

    /// What was decided about one side of a conflict.
    enum Answer: Sendable {
        case open
        /// Its lines went into the result.
        case taken
        /// They stay out of it.
        case dropped
    }

    /// The lines git wrote into the file for a conflict, marker lines and all, and which of them end in CRLF in a file
    /// whose lines end differently.
    fileprivate struct Written: Equatable, Sendable {
        var lines: [String]
        var crlf: [Bool]?
    }

    struct Conflict: Equatable, Sendable {
        /// The rows of the result it takes up; none where the common ancestor has nothing.
        var rows: Range<Int>
        /// Its lines in the whole text of HEAD's version, and of the incoming one.
        let ours: Range<Int>
        let theirs: Range<Int>
        fileprivate(set) var oursAnswer = Answer.open
        fileprivate(set) var theirsAnswer = Answer.open
        /// Typed into: what stands there now is the resolution.
        fileprivate(set) var isEdited = false
        fileprivate let written: Written

        /// Nothing says yet what becomes of it. One side taken is enough: the other can still be added below.
        var isOpen: Bool {
            let taken = oursAnswer == .taken || theirsAnswer == .taken
            let neither = oursAnswer == .dropped && theirsAnswer == .dropped
            return !(isEdited || taken || neither)
        }

        func answer(_ side: ConflictSide) -> Answer { side == .ours ? oursAnswer : theirsAnswer }

        fileprivate mutating func setAnswer(_ side: ConflictSide, _ answer: Answer) {
            if side == .ours { oursAnswer = answer } else { theirsAnswer = answer }
        }

        /// Its lines in the whole text of a side.
        func lines(_ side: ConflictSide) -> Range<Int> { side == .ours ? ours : theirs }

        /// Whether the lines of a side go below what is there, rather than in its place: the other side is in it already.
        func addsBelow(_ side: ConflictSide) -> Bool { answer(side) != .taken && answer(side.other) == .taken }
    }

    /// The lines of the result, how they end where that differs from line to line, and the conflicts in them.
    struct Opened: Equatable, Sendable {
        var lines: [String]
        var crlf: [Bool]?
        var merge: ThreeWayMerge
    }

    private(set) var conflicts: [Conflict] = []
    /// The result has nothing in it. The empty line a text has all the same is none of its lines then.
    var isEmpty = false

    /// The result of a file as git left it, or as it was left half resolved. Nil when the versions could not be compared.
    static func open(_ file: [String], crlf: [Bool]?, versions: Versions, compare: Compare) async -> Opened? {
        let blocks = ConflictBlock.find(in: file)
        guard var foundOurs = await Placed.find(file, blocks, in: versions.ours, .ours, compare),
              var foundTheirs = await Placed.find(file, blocks, in: versions.theirs, .theirs, compare) else { return nil }
        // With `merge.conflictStyle` diff3 or zdiff3 git wrote the common ancestor's lines into the file.
        var changes: (base: [String], ours: [Hunk], theirs: [Hunk])?
        if let base = versions.base, blocks.contains(where: { $0.base == nil }) {
            guard let fromOurs = await compare(base, versions.ours), let fromTheirs = await compare(base, versions.theirs) else { return nil }
            changes = (base, fromOurs, fromTheirs)
            let there = foundOurs.rows
            foundOurs.settle(own: fromOurs, others: fromTheirs, there: foundTheirs.rows, count: versions.ours.count)
            foundTheirs.settle(own: fromTheirs, others: fromOurs, there: there, count: versions.theirs.count)
        }
        let ours = foundOurs.rows, theirs = foundTheirs.rows
        let base = ancestor(file, blocks, changes, ours, theirs)

        var lines: [String] = [], ends: [Bool]? = crlf == nil ? nil : []
        var conflicts: [Conflict] = []
        var next = 0
        for (index, block) in blocks.enumerated() {
            lines += file[next..<block.start]
            let start = lines.count
            lines += base[index]
            let whole = block.start..<(block.end + 1)
            if let crlf {
                ends? += crlf[next..<block.start]
                ends? += [Bool](repeating: crlf[block.start], count: base[index].count)
            }
            conflicts.append(Conflict(rows: start..<lines.count, ours: ours[index], theirs: theirs[index],
                                      written: Written(lines: Array(file[whole]), crlf: crlf.map { Array($0[whole]) })))
            next = block.end + 1
        }
        lines += file[next...]
        if let crlf { ends? += crlf[next...] }
        let isEmpty = lines.isEmpty
        if isEmpty {
            // Nothing but conflicts, over nothing: a text has a line all the same, and it is part of the last of them.
            lines = [""]
            if ends != nil { ends = [false] }
            if !conflicts.isEmpty { conflicts[conflicts.count - 1].rows = 0..<1 }
        }
        return Opened(lines: lines, crlf: ends, merge: ThreeWayMerge(conflicts: conflicts, isEmpty: isEmpty))
    }

    /// What the file holds for a result that reads `lines`: every conflict still open as git wrote it.
    func file(_ lines: [String], crlf: [Bool]?) -> (lines: [String], crlf: [Bool]?) {
        var out: [String] = [], ends: [Bool]? = crlf == nil ? nil : []
        var next = 0
        for conflict in conflicts where conflict.isOpen {
            let rows = conflict.rows.clamped(to: next..<max(next, lines.count))
            out += lines[next..<rows.lowerBound]
            out += conflict.written.lines
            if let crlf {
                ends? += crlf[next..<rows.lowerBound]
                ends? += conflict.written.crlf ?? [Bool](repeating: false, count: conflict.written.lines.count)
            }
            next = rows.upperBound
        }
        out += lines[next...]
        if let crlf { ends? += crlf[next...] }
        return (out, ends)
    }

    var openCount: Int { conflicts.reduce(0) { $0 + ($1.isOpen ? 1 : 0) } }

    /// Which line of the file row `row` of the result is: git's markers and both sides' lines are in it for every conflict
    /// still open. One in such a conflict is its first marker line.
    func fileLine(ofRow row: Int) -> Int {
        var line = row
        for conflict in conflicts where conflict.isOpen {
            if row < conflict.rows.lowerBound { break }
            if row < conflict.rows.upperBound { return line - (row - conflict.rows.lowerBound) }
            line += conflict.written.lines.count - conflict.rows.count
        }
        return line
    }

    /// The other way: the row of the result that shows line `line` of the file; the start of a conflict still open for
    /// every line git wrote for it.
    func row(ofFileLine line: Int) -> Int {
        var row = line
        for conflict in conflicts where conflict.isOpen {
            if row < conflict.rows.lowerBound { break }
            if row < conflict.rows.lowerBound + conflict.written.lines.count { return conflict.rows.lowerBound }
            row -= conflict.written.lines.count - conflict.rows.count
        }
        return row
    }

    /// Moves the conflicts along with an edit of the result. One that was typed into is resolved by that.
    mutating func follow(_ edit: LineEdit) {
        guard edit.removed > 0 || edit.inserted > 0 else { return }
        let removed = edit.start..<(edit.start + edit.removed)
        for index in conflicts.indices {
            let rows = conflicts[index].rows
            if removed.upperBound <= rows.lowerBound {
                conflicts[index].rows = (rows.lowerBound + edit.delta)..<(rows.upperBound + edit.delta)
            } else if removed.lowerBound < rows.upperBound {
                let start = min(rows.lowerBound, removed.lowerBound)
                conflicts[index].rows = start..<max(start, max(rows.upperBound, removed.upperBound) + edit.delta)
                conflicts[index].isEdited = true
            }
        }
        // Lines joined across the space between two conflicts are part of the first.
        for index in conflicts.indices.dropFirst() {
            let above = conflicts[index - 1].rows.upperBound, rows = conflicts[index].rows
            if rows.lowerBound < above { conflicts[index].rows = above..<max(rows.upperBound, above) }
        }
    }

    /// The rows of the result that a side's lines replace when they are taken: those of the conflict, or none, right below
    /// them, when the other side is in it already. Nil when they have been taken.
    func place(_ index: Int, _ side: ConflictSide) -> Range<Int>? {
        guard conflicts.indices.contains(index), conflicts[index].answer(side) != .taken else { return nil }
        let rows = conflicts[index].rows
        return conflicts[index].addsBelow(side) ? rows.upperBound..<rows.upperBound : rows
    }

    /// The result was changed so that `count` lines of a side stand in the rows `place` gave for them.
    mutating func take(_ index: Int, _ side: ConflictSide, count: Int) {
        guard let place = place(index, side) else { return }
        for below in conflicts.indices where below > index {
            let rows = conflicts[below].rows
            conflicts[below].rows = (rows.lowerBound + count - place.count)..<(rows.upperBound + count - place.count)
        }
        if !conflicts[index].addsBelow(side) { conflicts[index].isEdited = false }
        conflicts[index].rows = conflicts[index].rows.lowerBound..<(place.lowerBound + count)
        conflicts[index].setAnswer(side, .taken)
    }

    /// No conflict has a row of a result with nothing in it, and all of them are where it starts.
    mutating func leaveNoRows() {
        for index in conflicts.indices { conflicts[index].rows = 0..<0 }
    }

    /// A side stays out of the result. With both of them out it is resolved, as the common ancestor has it.
    mutating func drop(_ index: Int, _ side: ConflictSide) {
        guard conflicts.indices.contains(index), conflicts[index].answer(side) == .open else { return }
        conflicts[index].setAnswer(side, .dropped)
    }

    /// The conflicts as `pinnedHunks` takes them: their lines in a side, and in the result.
    func pins(_ side: ConflictSide) -> [(left: Range<Int>, right: Range<Int>)] {
        conflicts.map { side == .ours ? ($0.ours, $0.rows) : ($0.rows, $0.theirs) }
    }
}

extension ConflictSide {
    var other: ConflictSide { self == .ours ? .theirs : .ours }
}

// MARK: - Finding a conflict's lines in the versions

/// The lines of every conflict in the whole text of one side.
private struct Placed {
    var rows: [Range<Int>] = []
    /// Those the side has no lines in, beside lines that were changed since: they may belong a few lines from there.
    var unsure: [Int] = []

    static func find(_ file: [String], _ blocks: [ConflictBlock], in text: [String], _ side: ConflictSide,
                     _ compare: ThreeWayMerge.Compare) async -> Placed? {
        guard !blocks.isEmpty else { return Placed() }
        // The file had every conflict been resolved this side's way: the lines of the conflicts are the text's own there.
        var oneSided: [String] = []
        var rows: [Range<Int>] = []
        var next = 0
        for block in blocks {
            oneSided += file[next..<block.start]
            let start = oneSided.count
            oneSided += file[side == .ours ? block.ours : block.theirs]
            rows.append(start..<oneSided.count)
            next = block.end + 1
        }
        oneSided += file[next...]
        guard let hunks = await compare(text, oneSided) else { return nil }
        var above = 0
        var found = Placed()
        for (index, rows) in rows.enumerated() {
            let wanted = oneSided[rows]
            let guess = inside(hunks, rows).clamped(to: min(above, text.count)..<text.count)
            var place = guess
            if wanted.isEmpty {
                if hunks.contains(where: { $0.leftCount > 0 && ($0.rightStart...$0.rightEnd).contains(rows.lowerBound) }) { found.unsure.append(index) }
                place = guess.lowerBound..<guess.lowerBound
            } else if text[guess] != wanted {
                place = nearest(text, wanted, near: guess.lowerBound, from: above) ?? guess
            }
            above = place.upperBound
            found.rows.append(place)
        }
        return found
    }

    /// Those it is not sure of go where the common ancestor has what the other side made of them: `own` and `others` are the
    /// changes of both since then, `there` the lines of the other one, and `count` is how many this one has.
    mutating func settle(own: [Hunk], others: [Hunk], there: [Range<Int>], count: Int) {
        guard !unsure.isEmpty else { return }
        let own = own.map(\.mirrored)
        for index in unsure {
            let fitting = across(own, across(others, there[index]))
            let above = index > 0 ? rows[index - 1].upperBound : 0
            let below = index + 1 < rows.count ? rows[index + 1].lowerBound : count
            let row = max(min(max(rows[index].lowerBound, fitting.lowerBound), fitting.upperBound, below), above)
            rows[index] = row..<row
        }
    }

    /// Where `wanted` stands in `text` from row `above` on, as near to row `near` as can be.
    private static func nearest(_ text: [String], _ wanted: ArraySlice<String>, near: Int, from above: Int) -> Range<Int>? {
        guard !wanted.isEmpty, above + wanted.count <= text.count else { return nil }
        let places = (above...(text.count - wanted.count)).filter { (place: Int) -> Bool in text[place..<(place + wanted.count)] == wanted }
        guard let best = places.min(by: { abs($0 - near) < abs($1 - near) }) else { return nil }
        return best..<(best + wanted.count)
    }
}

extension ThreeWayMerge {
    /// Finds what the common ancestor has where each conflict is. `changes`: its text, with what either side changed in it. Nil
    /// when there is none, or git wrote its lines into the file.
    private static func ancestor(_ file: [String], _ blocks: [ConflictBlock], _ changes: (base: [String], ours: [Hunk], theirs: [Hunk])?,
                                 _ ours: [Range<Int>], _ theirs: [Range<Int>]) -> [[String]] {
        var above = 0
        return blocks.indices.map { index in
            if let written = blocks[index].base { return Array(file[(written + 1)..<blocks[index].middle]) }
            guard let (base, fromOurs, fromTheirs) = changes else { return [] }
            // What either side changed here is part of it, also lines a side took out.
            let a = across(fromOurs, ours[index]), b = across(fromTheirs, theirs[index])
            let start = min(max(min(a.lowerBound, b.lowerBound), above), base.count)
            let end = max(min(max(a.upperBound, b.upperBound), base.count), start)
            above = end
            return Array(base[start..<end])
        }
    }

}

/// The rows of the left text that `rows` of the right one stand for, with all the lines on the left of every change that
/// reaches into them or up to them.
private func across(_ hunks: [Hunk], _ rows: Range<Int>) -> Range<Int> {
    let start = row(across: hunks, rows.lowerBound) { $0.leftStart }
    return start..<max(start, row(across: hunks, rows.upperBound) { $0.leftEnd })
}

/// The same without the lines that belong to what is above and below `rows` on the right: of a change that reaches beyond
/// them, those are as many on the left.
private func inside(_ hunks: [Hunk], _ rows: Range<Int>) -> Range<Int> {
    let start = row(across: hunks, rows.lowerBound) {
        rows.lowerBound == $0.rightEnd ? $0.leftEnd : $0.leftStart + min(rows.lowerBound - $0.rightStart, $0.leftCount)
    }
    let end = row(across: hunks, rows.upperBound) {
        rows.upperBound == $0.rightStart ? $0.leftStart : $0.leftEnd - min($0.rightEnd - rows.upperBound, $0.leftCount)
    }
    return start..<max(start, end)
}

/// The row of the left text that `row` of the right one stands for; `changed` says it for one in a change, or at its border.
private func row(across hunks: [Hunk], _ row: Int, changed: (Hunk) -> Int) -> Int {
    var left = 0, right = 0
    for hunk in hunks {
        if row < hunk.rightStart { break }
        if row <= hunk.rightEnd { return changed(hunk) }
        (left, right) = (hunk.leftEnd, hunk.rightEnd)
    }
    return left + row - right
}

extension Hunk {
    var leftEnd: Int { leftStart + leftCount }
    var rightEnd: Int { rightStart + rightCount }

    fileprivate init(_ left: Range<Int>, _ right: Range<Int>) {
        self.init(leftStart: left.lowerBound, leftCount: left.count, rightStart: right.lowerBound, rightCount: right.count)
    }
}

// MARK: - Changes beside each other

extension ThreeWayMerge {
    /// Changes between two texts, and which of them are the conflicts.
    struct Pinned: Equatable, Sendable {
        var hunks: [Hunk] = []
        /// The change each conflict is, in the conflicts' order. It is there even when its two sides read the same, or both
        /// are empty.
        var conflicts: [Int] = []
    }

    /// Compares two texts with the conflicts held against each other whole, whichever lines in them happen to match:
    /// `pins` are their rows on the left and on the right, in order.
    static func pinnedHunks(_ left: [String], _ right: [String], pins: [(left: Range<Int>, right: Range<Int>)],
                            compare: Compare) async -> Pinned? {
        // Clamped as `DiffDocument` does it with changes.
        var end = (left: 0, right: 0)
        let pins = pins.map { pin in
            let fitting = (left: pin.left.clamped(to: end.left..<left.count), right: pin.right.clamped(to: end.right..<right.count))
            end = (fitting.left.upperBound, fitting.right.upperBound)
            return fitting
        }
        // A line of its own stands for each conflict, the same on both sides: the lines around it are matched around it.
        func withStandIns(_ text: [String], _ pins: [Range<Int>]) -> (text: [String], at: [Int]) {
            var out: [String] = [], at: [Int] = [], next = 0
            for (index, pin) in pins.enumerated() {
                out += text[next..<pin.lowerBound]
                at.append(out.count)
                out.append("\u{1}conflict \(index)\u{1}")
                next = pin.upperBound
            }
            return (out + text[next...], at)
        }
        let a = withStandIns(left, pins.map(\.left)), b = withStandIns(right, pins.map(\.right))
        guard let hunks = await compare(a.text, b.text) else { return nil }

        // What is the same on both sides, as rows of the texts themselves, between which conflicts.
        var runs: [(left: Int, right: Int, count: Int, after: Int)] = []
        func above(_ at: [Int], _ row: Int) -> Int { at.firstIndex { $0 >= row } ?? at.count }
        func same(_ left: Int, _ right: Int, until end: Int) {
            var l = left, r = right
            while l < end {
                let aboveLeft = above(a.at, l), aboveRight = above(b.at, r)
                if aboveLeft < a.at.count, a.at[aboveLeft] == l {
                    // The stand-in itself.
                    (l, r) = (l + 1, r + 1)
                    continue
                }
                let toLeft = (aboveLeft < a.at.count ? min(a.at[aboveLeft], end) : end) - l
                let toRight = aboveRight < b.at.count ? b.at[aboveRight] - r : Int.max
                let count = max(1, min(toLeft, toRight))
                // Lines on different sides of a conflict are no counterparts, whatever they read.
                if aboveLeft == aboveRight, toRight > 0 {
                    runs.append((l - aboveLeft + pins.prefix(aboveLeft).reduce(0) { $0 + $1.left.count },
                                 r - aboveRight + pins.prefix(aboveRight).reduce(0) { $0 + $1.right.count }, count, aboveLeft))
                }
                (l, r) = (l + count, r + count)
            }
        }
        var l = 0, r = 0
        for hunk in hunks {
            same(l, r, until: hunk.leftStart)
            (l, r) = (hunk.leftEnd, hunk.rightEnd)
        }
        same(l, r, until: a.text.count)

        var found = Pinned()
        (l, r) = (0, 0)
        var next = runs.startIndex
        for index in 0...pins.count {
            while next < runs.endIndex, runs[next].after == index {
                let run = runs[next]
                next += 1
                // Two conflicts' lines may have been matched crosswise: what is out of order is no counterpart either.
                guard run.left >= l, run.right >= r else { continue }
                if run.left > l || run.right > r { found.hunks.append(Hunk(l..<run.left, r..<run.right)) }
                (l, r) = (run.left + run.count, run.right + run.count)
            }
            let pin = index < pins.count ? pins[index] : nil
            let toLeft = max(l, pin?.left.lowerBound ?? left.count), toRight = max(r, pin?.right.lowerBound ?? right.count)
            if toLeft > l || toRight > r { found.hunks.append(Hunk(l..<toLeft, r..<toRight)) }
            if let pin {
                found.conflicts.append(found.hunks.count)
                found.hunks.append(Hunk(pin.left, pin.right))
                (l, r) = (pin.left.upperBound, pin.right.upperBound)
            }
        }
        return found
    }

    /// How three texts scroll together: the left one with the result, and the result with the right one, in steps that
    /// have the same places and heights in both, so that the result stands still between its two neighbours. `left` are the
    /// changes from the left text to the result, `right` those from the result to the right one, `rows` how many lines
    /// each has.
    static func sharedSegments(_ left: [Hunk], _ right: [Hunk], rows: [Int]) -> (left: [Segment], right: [Segment]) {
        var steps: (left: [Segment], right: [Segment]) = ([], [])
        var height = 0
        // The first line of each text that no step has yet.
        var next = [0, 0, 0]
        /// `hunks`: the change the step is on either side, when it is exactly one there.
        func step(_ count: [Int], _ hunks: (left: Int, right: Int) = (-1, -1)) {
            let span = max(count[0], count[1], count[2])
            steps.left.append(Segment(virtualStart: height, leftStart: next[0], leftCount: count[0], rightStart: next[1], rightCount: count[1],
                                      hunk: hunks.left, span: span))
            steps.right.append(Segment(virtualStart: height, leftStart: next[1], leftCount: count[1], rightStart: next[2], rightCount: count[2],
                                       hunk: hunks.right, span: span))
            height += span
            for k in 0..<3 { next[k] += count[k] }
        }
        func inLeft(_ i: Int) -> (Int, Int)? { i < left.count ? (left[i].rightStart, left[i].rightEnd) : nil }
        func inRight(_ j: Int) -> (Int, Int)? { j < right.count ? (right[j].leftStart, right[j].leftEnd) : nil }
        var i = 0, j = 0
        // The next change on either side, and every one that shares rows of the result with it.
        while let first = [inLeft(i), inRight(j)].compactMap({ $0 }).min(by: <) {
            let start = first.0
            var end = first.1
            if start > next[1] { step([Int](repeating: start - next[1], count: 3)) }
            let firstLeft = i, firstRight = j
            func joins(_ rows: (Int, Int)?) -> Bool { rows.map { $0.0 < end || ($0.0 == start && $0.1 == end) } ?? false }
            while true {
                if joins(inLeft(i)) {
                    end = max(end, left[i].rightEnd)
                    i += 1
                } else if joins(inRight(j)) {
                    end = max(end, right[j].leftEnd)
                    j += 1
                } else {
                    break
                }
            }
            let ofLeft = left[firstLeft..<i], ofRight = right[firstRight..<j]
            step([end - start + ofLeft.reduce(0) { $0 + $1.leftCount - $1.rightCount }, end - start,
                  end - start + ofRight.reduce(0) { $0 + $1.rightCount - $1.leftCount }].map { max(0, $0) },
                 (ofLeft.count == 1 ? firstLeft : -1, ofRight.count == 1 ? firstRight : -1))
        }
        // The rest reads the same in all three.
        let rest = (0..<3).map { max(0, rows[$0] - next[$0]) }
        if rest.contains(where: { $0 > 0 }) { step(rest) }
        return steps
    }
}
