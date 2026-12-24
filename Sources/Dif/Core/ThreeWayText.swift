import Foundation

/// The third text of a file in conflict (#178), beside the two of its document: that one has HEAD's version on the left and
/// the result on the right, and `incoming` has the result on its left and the incoming version on its right.
final class ThreeWayText {
    let versions: ThreeWayMerge.Versions
    /// Its left side is the very buffer of the document's right one, so what is typed there is in both.
    let incoming: DiffDocument
    private(set) var merge: ThreeWayMerge
    /// What git's marker lines call the two sides: `HEAD` and the branch, say; empty when no marker is left to say it.
    let names: (ours: String, theirs: String)
    /// Whether the last line of either side ends with a line break.
    let endsLines: (ours: Bool, theirs: Bool)
    /// The conflict each change is, by the change's place: of the document's changes, and of `incoming`'s.
    private(set) var conflictsOfChanges: (ours: [Int: Int], theirs: [Int: Int]) = ([:], [:])
    /// The changes of both sides as the result shows them, from top to bottom and apart from each other.
    private(set) var bands: [Band] = []

    /// How a change shows: as in any comparison, for one git merged by itself; or as a conflict, still open or resolved.
    enum Look: Int, CaseIterable, Sendable {
        case modified, added, deleted, conflict, settled

        init(_ kind: Hunk.Kind) {
            switch kind {
            case .modified: self = .modified
            case .added: self = .added
            case .deleted: self = .deleted
            }
        }
    }

    struct Band: Equatable, Sendable {
        /// Rows of the result; none where it has nothing of the change.
        var rows: Range<Int>
        var look: Look
    }

    init(versions: ThreeWayMerge.Versions, incoming: DiffDocument, merge: ThreeWayMerge, names: (ours: String, theirs: String),
         endsLines: (ours: Bool, theirs: Bool) = (true, true)) {
        self.endsLines = endsLines
        self.versions = versions
        self.incoming = incoming
        self.merge = merge
        self.names = names
    }

    /// The changes from HEAD's version to the result, and from the result to the incoming version.
    struct Changes: Sendable {
        var ours: [Hunk]
        var theirs: [Hunk]
    }

    /// Both comparisons for a result that reads `result`. Nil when git could not make them.
    static func changes(_ versions: ThreeWayMerge.Versions, result: [String], merge: ThreeWayMerge) async -> Changes? {
        async let left = ThreeWayMerge.pinnedHunks(versions.ours, result, pins: merge.pins(.ours, in: versions, result: result), compare: compare)
        async let right = ThreeWayMerge.pinnedHunks(result, versions.theirs, pins: merge.pins(.theirs, in: versions, result: result), compare: compare)
        guard var ours = await left?.hunks, var theirs = await right?.hunks else { return nil }
        DiffLoader.addInlineHighlights(&ours, left: versions.ours, right: result, ignoreWhitespace: false)
        DiffLoader.addInlineHighlights(&theirs, left: result, right: versions.theirs, ignoreWhitespace: false)
        return Changes(ours: ours, theirs: theirs)
    }

    /// The comparison everything here is shown by.
    static let compare: ThreeWayMerge.Compare = { a, b in
        func data(_ lines: [String]) -> Data { Data(lines.map { $0 + "\n" }.joined().utf8) }
        return await DiffLoader.computeHunks(old: data(a), new: data(b), ignoreWhitespace: false)
    }

    /// Lays both comparisons out beside each other.
    func place(_ changes: Changes, in document: DiffDocument) {
        let rows = [document.left.lines.count, document.right.lines.count, incoming.right.lines.count]
        // Clamped as `DiffDocument` does it: the result may have changed since it was compared.
        func fitting(_ hunks: [Hunk], _ left: Int, _ right: Int) -> [Hunk] {
            var l = 0, r = 0
            return hunks.map { hunk in
                var h = hunk
                h.leftStart = min(max(h.leftStart, l), left)
                h.rightStart = min(max(h.rightStart, r), right)
                h.leftCount = max(0, min(h.leftCount, left - h.leftStart))
                h.rightCount = max(0, min(h.rightCount, right - h.rightStart))
                (l, r) = (h.leftEnd, h.rightEnd)
                return h
            }
        }
        let ours = fitting(changes.ours, rows[0], rows[1]), theirs = fitting(changes.theirs, rows[1], rows[2])
        let segments = ThreeWayMerge.sharedSegments(ours, theirs, rows: rows)
        document.setHunks(ours, segments: segments.left)
        incoming.setHunks(theirs, segments: segments.right)
        findConflicts(in: document)
    }

    /// The result was edited: the conflicts and the changes on both sides move along until they are compared again.
    /// `isComposed`: by an input method, which has not typed it yet or takes it out again. That stays within a line, and
    /// decides nothing about a conflict.
    func follow(_ change: LineEdit, in document: DiffDocument, isComposed: Bool) {
        if !isComposed {
            merge.follow(change)
            merge.isEmpty = document.right.lines == [""]
        }
        placeMoved(Changes(ours: TextEditing.adjust(document.hunks, for: change),
                           theirs: TextEditing.adjust(incoming.hunks.map(\.mirrored), for: change).map(\.mirrored)), in: document)
    }

    /// What was decided is what `merge` says, for a text it goes with.
    func restore(_ merge: ThreeWayMerge, in document: DiffDocument) {
        self.merge = merge
        placeMoved(Changes(ours: document.hunks, theirs: incoming.hunks), in: document)
    }

    private func placeMoved(_ changes: Changes, in document: DiffDocument) {
        let result = document.right.lines
        place(Changes(ours: withConflictsWhole(.ours, changes.ours, result: result),
                      theirs: withConflictsWhole(.theirs, changes.theirs, result: result)), in: document)
    }

    /// A side's changes, moved along with an edit, with every conflict as one of its own, or as none where the result reads as
    /// that side does: as they will be once the texts are compared again.
    private func withConflictsWhole(_ side: ConflictSide, _ hunks: [Hunk], result: [String]) -> [Hunk] {
        func change(_ own: Range<Int>, _ shown: Range<Int>) -> Hunk {
            let (left, right) = side == .ours ? (own, shown) : (shown, own)
            return Hunk(leftStart: left.lowerBound, leftCount: left.count, rightStart: right.lowerBound, rightCount: right.count)
        }
        let ownCount = (side == .ours ? versions.ours : versions.theirs).count
        var out: [Hunk] = []
        out.reserveCapacity(hunks.count)
        var first = 0, own = 0, shown = 0
        for index in 0...merge.conflicts.count {
            let conflict = index < merge.conflicts.count ? merge.conflicts[index] : nil
            let lines = conflict?.lines(side) ?? ownCount..<ownCount, rows = conflict?.rows ?? result.count..<result.count
            // The lines above it, up to the conflict before. A change that reaches into either ends there.
            let above = (own: own..<max(own, lines.lowerBound), shown: shown..<max(shown, rows.lowerBound))
            var whole: [Hunk] = [], cut: [Hunk] = []
            while first < hunks.count, ranges(hunks[first], side).own.upperBound < own || ranges(hunks[first], side).shown.upperBound < shown { first += 1 }
            for hunk in hunks[first...] {
                let (a, b) = ranges(hunk, side)
                if a.lowerBound > above.own.upperBound || b.lowerBound > above.shown.upperBound { break }
                let (ownPart, shownPart) = (a.clamped(to: above.own), b.clamped(to: above.shown))
                if ownPart.isEmpty, shownPart.isEmpty { continue }
                if ownPart == a, shownPart == b {
                    whole.append(hunk)
                    cut.append(hunk)
                } else {
                    cut.append(change(ownPart, shownPart))
                }
            }
            // What no change covers has to be as many lines on both sides. An edit may be taken for one a line or two further
            // down where the same lines follow, and is none of theirs.
            func isEven(_ hunks: [Hunk]) -> Bool {
                let left = hunks.reduce(above.own.count) { $0 - ranges($1, side).own.count }
                return left >= 0 && left == hunks.reduce(above.shown.count) { $0 - ranges($1, side).shown.count }
            }
            guard let even = isEven(cut) ? cut : isEven(whole) ? whole : nil else { return hunks }
            out += even
            if conflict != nil, merge.isPinned(index, side, in: versions, result: result) {
                // One that is as it was keeps its highlights.
                let same = hunks[first...].prefix { ranges($0, side).shown.lowerBound <= rows.lowerBound }
                out.append(same.first { ranges($0, side) == (lines, rows) } ?? change(lines, rows))
            }
            (own, shown) = (max(own, lines.upperBound), max(shown, rows.upperBound))
        }
        return out
    }

    /// The lines a change has in a side's text, and those it has in the result.
    private func ranges(_ hunk: Hunk, _ side: ConflictSide) -> (own: Range<Int>, shown: Range<Int>) {
        let (left, right) = (hunk.leftStart..<hunk.leftEnd, hunk.rightStart..<hunk.rightEnd)
        return side == .ours ? (left, right) : (right, left)
    }

    /// What a decision about conflicts comes to.
    struct Decision {
        /// Of the result, from the bottom up: each is given in the text as the ones before it leave it.
        var edits: [(from: TextPosition, to: TextPosition, text: String)] = []
        /// The conflicts once they are made.
        var merge: ThreeWayMerge
        /// The topmost row that is decided about, then.
        var row: Int
        /// Whether the result ends with a line break from then on; nil when that stays as it is.
        var endsLine: Bool?
    }

    /// Takes a side's lines into the result, which reads `result`, for each of the conflicts, also where they were left out
    /// before, or leaves them out of it. Nil when all of it was decided before.
    func decide(_ indices: [Int], _ side: ConflictSide, take: Bool, result: [String]) -> Decision? {
        let text = side == .ours ? versions.ours : versions.theirs
        let undecided = indices.filter {
            guard merge.conflicts.indices.contains($0) else { return false }
            let answer = merge.conflicts[$0].answer(side)
            return take ? answer != .taken : answer == .open
        }.sorted()
        guard let first = undecided.first else { return nil }
        var decision = Decision(merge: merge, row: merge.conflicts[first].rows.lowerBound)
        var lines = result
        for index in undecided.reversed() {
            guard take else {
                decision.merge.drop(index, side)
                continue
            }
            let own = merge.conflicts[index].lines(side)
            let wasEmpty = decision.merge.isEmpty
            // The empty line that is left makes way for the lines, whichever conflict it counts for.
            if wasEmpty, !own.isEmpty { decision.merge.leaveNoRows() }
            guard let rows = decision.merge.place(index, side) else { continue }
            if rows.upperBound >= lines.count || wasEmpty, own.upperBound >= text.count, index == merge.conflicts.count - 1 {
                decision.endsLine = side == .ours ? endsLines.ours : endsLines.theirs
            }
            decision.merge.isEmpty = own.isEmpty && (wasEmpty || rows == 0..<lines.count)
            if let edit = TextEditing.edit(lines, rows: rows, to: text[own], isEmpty: wasEmpty) {
                TextEditing.replace(&lines, from: edit.from, to: edit.to, with: edit.text)
                decision.edits.append(edit)
            }
            decision.merge.take(index, side, count: own.count)
            decision.row = rows.lowerBound
        }
        return decision
    }

    /// The document of a side's changes: the result is its right side for HEAD's version, its left one for the incoming.
    func conflicts(ofChangesOn side: ConflictSide) -> [Int: Int] {
        side == .ours ? conflictsOfChanges.ours : conflictsOfChanges.theirs
    }

    /// How change `index` of a side shows. Green is what the result has more than that side, on both of them.
    func look(ofChange index: Int, on side: ConflictSide, _ hunk: Hunk) -> Look {
        if let conflict = conflicts(ofChangesOn: side)[index] { return merge.conflicts[conflict].isOpen ? .conflict : .settled }
        return Look(side == .ours ? hunk.kind : hunk.mirrored.kind)
    }

    /// Where there is something to do or to look at next: the rows of the result, and the conflict there. Every conflict
    /// while one is open, and only those; every change after that.
    struct Stop: Equatable, Sendable {
        var rows: Range<Int>
        var conflict: Int?
    }

    var stops: [Stop] {
        let open = merge.conflicts.indices.filter { merge.conflicts[$0].isOpen }
        if !open.isEmpty { return open.map { Stop(rows: merge.conflicts[$0].rows, conflict: $0) } }
        return bands.map { Stop(rows: $0.rows, conflict: nil) }
    }

    private func findConflicts(in document: DiffDocument) {
        func found(_ side: ConflictSide, _ hunks: [Hunk]) -> [Int: Int] {
            var found: [Int: Int] = [:]
            var next = 0
            let result = document.right.lines
            for (index, conflict) in merge.conflicts.enumerated() where merge.isPinned(index, side, in: versions, result: result) {
                let lines = conflict.lines(side), rows = conflict.rows
                func holds(_ hunk: Hunk) -> Bool {
                    let (own, shown) = ranges(hunk, side)
                    return own.lowerBound <= lines.lowerBound && own.upperBound >= lines.upperBound
                        && shown.lowerBound <= rows.lowerBound && shown.upperBound >= rows.upperBound
                }
                while next < hunks.count, !holds(hunks[next]), ranges(hunks[next], side).shown.upperBound <= rows.upperBound { next += 1 }
                if next < hunks.count, holds(hunks[next]) {
                    found[next] = index
                    next += 1
                }
            }
            return found
        }
        conflictsOfChanges = (found(.ours, document.hunks), found(.theirs, incoming.hunks))
        findBands(document.hunks)
    }

    private func findBands(_ ours: [Hunk]) {
        var changes: [Band] = []
        for (index, hunk) in ours.enumerated() where conflictsOfChanges.ours[index] == nil {
            changes.append(Band(rows: hunk.rightStart..<hunk.rightEnd, look: look(ofChange: index, on: .ours, hunk)))
        }
        for (index, hunk) in incoming.hunks.enumerated() where conflictsOfChanges.theirs[index] == nil {
            changes.append(Band(rows: hunk.leftStart..<hunk.leftEnd, look: look(ofChange: index, on: .theirs, hunk)))
        }
        changes.sort { ($0.rows.lowerBound, $0.rows.upperBound) < ($1.rows.lowerBound, $1.rows.upperBound) }
        // Rows both sides changed are one change.
        var joined: [Band] = []
        for change in changes {
            if let last = joined.last, change.rows.lowerBound < last.rows.upperBound || change.rows == last.rows {
                joined[joined.count - 1] = Band(rows: last.rows.lowerBound..<max(last.rows.upperBound, change.rows.upperBound),
                                                look: change.look == last.look ? last.look : .modified)
            } else {
                joined.append(change)
            }
        }
        // What a conflict covers of them is the conflict's.
        let conflicts = merge.conflicts.map { Band(rows: $0.rows, look: $0.isOpen ? .conflict : .settled) }
        var next = 0, covered = 0
        bands = []
        for change in joined {
            var start = max(covered, change.rows.lowerBound)
            while next < conflicts.count, conflicts[next].rows.lowerBound < change.rows.upperBound {
                let rows = conflicts[next].rows
                if rows.lowerBound > start { bands.append(Band(rows: start..<rows.lowerBound, look: change.look)) }
                bands.append(conflicts[next])
                start = max(start, rows.upperBound)
                covered = start
                next += 1
            }
            if start < change.rows.upperBound || (change.rows.isEmpty && start == change.rows.lowerBound) {
                bands.append(Band(rows: start..<change.rows.upperBound, look: change.look))
            }
        }
        bands += conflicts[next...]
    }
}

extension ThreeWayMerge {
    /// Whether a side's lines are held against the conflict whole: while it is open, and as long as the result reads
    /// otherwise there than the side does.
    func isPinned(_ index: Int, _ side: ConflictSide, in versions: Versions, result: [String]) -> Bool {
        let conflict = conflicts[index]
        if conflict.isOpen { return true }
        let lines = side == .ours ? versions.ours : versions.theirs
        guard conflict.rows.upperBound <= result.count, conflict.lines(side).upperBound <= lines.count else { return true }
        return lines[conflict.lines(side)] != result[conflict.rows]
    }

    /// The conflicts a side is compared by, as `pinnedHunks` takes them.
    fileprivate func pins(_ side: ConflictSide, in versions: Versions, result: [String]) -> [(left: Range<Int>, right: Range<Int>)] {
        let all = pins(side)
        return conflicts.indices.filter { isPinned($0, side, in: versions, result: result) }.map { all[$0] }
    }
}

extension DiffLoader {
    /// A file in conflict as three panes show it. Nil when it is not three texts that can be shown so, or not one that can
    /// be typed in: the two panes say what there is, and why.
    static func threeWay(_ request: DiffRequest, _ language: LanguageSpec) async throws -> DiffDocument? {
        let root = request.root, url = root.appendingPathComponent(request.path)
        guard request.kind == .conflicted, !imageExtensions.contains((request.path as NSString).pathExtension.lowercased()) else { return nil }
        async let readBase = Git.readBlob(rev: ConflictBase.base.rev, path: request.path, in: root)
        async let readOurs = Git.readBlob(rev: ConflictSide.ours.rev, path: request.path, in: root)
        async let readTheirs = Git.readBlob(rev: ConflictSide.theirs.rev, path: request.path, in: root)
        async let readFile = HostFiles.readOrExplain(url)
        let (base, ours, theirs, file) = try await (readBase, readOurs, readTheirs, readFile)
        guard let ours, let theirs, let file else { return nil }
        for data in [base, ours, theirs, file].compactMap({ $0 }) where data.count > maxTextBytes || TextCodec.looksBinary(data) { return nil }
        let (written, info) = await makeWorktreeSide(file, language, url: url, base: ours)
        guard var editing = info, editing.readOnlyReason == nil else { return nil }

        func lines(_ data: Data) -> [String] { TextCodec.splitLines(TextCodec.decode(data)) }
        let versions = ThreeWayMerge.Versions(base: base.map(lines), ours: lines(ours), theirs: lines(theirs))
        guard let opened = await ThreeWayMerge.open(written.lines, crlf: editing.crlf, versions: versions, compare: ThreeWayText.compare),
              let changes = await ThreeWayText.changes(versions, result: opened.lines, merge: opened.merge) else { return nil }
        editing.crlf = opened.crlf
        let result = TextBuffer(lines: opened.lines)
        let colours = Highlighter.highlightTracking(opened.lines, language: language)
        result.spans = colours.spans
        result.states = colours.states
        async let left = makeBuffer(ours, language)
        async let right = makeBuffer(theirs, language)
        let document = DiffDocument(left: await left, right: result, hunks: [], language: language)
        let incoming = DiffDocument(left: result, right: await right, hunks: [], language: language)
        document.editing = editing
        document.leftFile = SideFile(ours)
        document.rightFile = SideFile(file)
        // The marker lines say what they call either side.
        func name(_ character: Character, _ line: String?) -> String {
            line.map { String($0.drop { $0 == character }).trimmingCharacters(in: .whitespaces) } ?? ""
        }
        func endsLine(_ data: Data) -> Bool { TextCodec.decodeForEditing(data)?.format.finalNewline ?? true }
        let blocks = ConflictBlock.find(in: written.lines)
        let threeWay = ThreeWayText(versions: versions, incoming: incoming, merge: opened.merge,
                                    names: (name("<", blocks.first.map { written.lines[$0.start] }), name(">", blocks.first.map { written.lines[$0.end] })),
                                    endsLines: (endsLine(ours), endsLine(theirs)))
        document.threeWay = threeWay
        threeWay.place(changes, in: document)
        return document
    }
}
