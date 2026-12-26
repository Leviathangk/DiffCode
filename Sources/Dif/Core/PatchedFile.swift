import Foundation

/// What a series of patches tells of a file (#206): the lines they name, put together into one comparison of the file before the
/// first of them and after the last. Of the lines between there is nothing to show but that something is left out.
struct PatchedFile {
    /// Lines of the file from top to bottom, those before and those after it in one row.
    private enum Entry: Equatable {
        /// Lines no patch names, the same before and after.
        case unknown(Int)
        case same(String)
        case removed(String)
        case added(String)

        /// How many lines of the file as it is after the patches so far.
        var count: Int {
            switch self {
            case .unknown(let count): return count
            case .same, .added: return 1
            case .removed: return 0
            }
        }
    }

    /// More lines than any file has: how many follow the last one named is not known either.
    private static let toTheEnd = 1 << 40
    private static let untouched = [Entry.unknown(toTheEnd)]
    private var entries = untouched
    /// There was no file before the first patch, or is none after the last.
    private(set) var isNew = false, isGone = false

    /// A line is not what the patches before say it is: something else changed the file in between.
    private struct Mismatch: Error {}

    // MARK: Patches

    /// The file is written as a whole: a new one, or over one of which every line is known. False otherwise, and nothing taken in.
    mutating func write(_ text: String) -> Bool {
        let lines = TextCodec.splitLines(text).map { Entry.added($0) }
        if entries == Self.untouched {
            (isNew, entries) = (true, lines)
            return true
        }
        guard let before = goneBefore(nil) else { return false }
        (isGone, entries) = (false, before + lines)
        return true
    }

    /// The file is deleted; `text` was in it. False, and nothing taken in, when that is not what is known of it.
    mutating func delete(_ text: String) -> Bool {
        guard let before = goneBefore(TextCodec.splitLines(text)) else { return false }
        (isGone, entries) = (true, before)
        return true
    }

    /// Every line there was before the first patch as one taken out. The ones no patch names come from `now`, the lines of the
    /// file as it is; nil when there are such and `now` does not tell them.
    private func goneBefore(_ now: [String]?) -> [Entry]? {
        var gone: [Entry] = [], at = 0
        for entry in entries {
            switch entry {
            case .unknown(let count):
                guard let now, at <= now.count else { return nil }
                let end = count >= Self.toTheEnd / 2 ? now.count : at + count
                guard end <= now.count else { return nil }
                gone += now[at..<end].map { .removed($0) }
                at = end
            case .removed:
                gone.append(entry)
            case .same(let line), .added(let line):
                if let now { guard at < now.count, now[at] == line else { return nil } }
                if case .same = entry { gone.append(.removed(line)) }
                at += 1
            }
        }
        return now.map { at == $0.count } ?? true ? gone : nil
    }

    /// Takes in what `git diff` or Codex writes of a change; false, and nothing taken in, when it does not follow on what is known.
    mutating func apply(_ diff: String) -> Bool {
        var next = self
        do { try next.take(diff) } catch { return false }
        self = next
        return true
    }

    private mutating func take(_ diff: String) throws {
        /// Where the next line of the patch is in the file as it is now, and how far the lines of the patch are from there.
        var at = 0, shift = 0, isInHunk = false
        for line in TextCodec.splitLines(diff) {
            if line.hasPrefix("@@"), let range = Self.oldRange(line) {
                // After line 12 for `12,0`, at line 12 otherwise.
                at = max(0, range.count == 0 ? range.start : range.start - 1) + shift
                isInHunk = true
                continue
            }
            guard isInHunk, let sign = line.utf8.first else { continue }
            let text = String(line.dropFirst())
            switch sign {
            case UInt8(ascii: " "):
                try see(text, at: at)
                at += 1
            case UInt8(ascii: "-"):
                try remove(text, at: at)
                shift -= 1
            case UInt8(ascii: "+"):
                insert(text, at: at)
                (at, shift) = (at + 1, shift + 1)
            default: break // "\ No newline at end of file"
            }
        }
    }

    /// `-12,3` of a line that begins with `@@`.
    private static func oldRange(_ line: String) -> (start: Int, count: Int)? {
        guard let old = line.split(separator: " ").first(where: { $0.hasPrefix("-") })?.dropFirst() else { return nil }
        let parts = old.split(separator: ",")
        guard let start = parts.first.flatMap({ Int($0) }), start < toTheEnd else { return nil }
        return (start, parts.count > 1 ? Int(parts[1]) ?? 1 : 1)
    }

    /// The entry line `at` is in, and which of its lines it is.
    private func place(_ at: Int) -> (index: Int, offset: Int)? {
        var first = 0
        for (index, entry) in entries.enumerated() {
            let count = entry.count
            if at < first + count { return (index, at - first) }
            first += count
        }
        return nil
    }

    /// Puts `entry` for the line at `offset` among the unknown ones of an entry.
    private mutating func learn(_ entry: Entry, _ index: Int, _ offset: Int) {
        guard case .unknown(let count) = entries[index] else { return }
        entries.replaceSubrange(index...index, with: [.unknown(offset), entry, .unknown(count - offset - 1)].filter { $0 != .unknown(0) })
    }

    private mutating func see(_ text: String, at: Int) throws {
        guard let (index, offset) = place(at) else { throw Mismatch() }
        switch entries[index] {
        case .unknown: learn(.same(text), index, offset)
        case .same(let line), .added(let line): if line != text { throw Mismatch() }
        case .removed: break
        }
    }

    private mutating func remove(_ text: String, at: Int) throws {
        guard let (index, offset) = place(at) else { throw Mismatch() }
        switch entries[index] {
        case .unknown: learn(.removed(text), index, offset)
        case .same(let line):
            guard line == text else { throw Mismatch() }
            entries[index] = .removed(line)
        case .added(let line):
            guard line == text else { throw Mismatch() }
            entries.remove(at: index)
        case .removed: break
        }
    }

    private mutating func insert(_ text: String, at: Int) {
        guard let (index, offset) = place(at) else { return entries.append(.added(text)) }
        if offset > 0, case .unknown(let count) = entries[index] {
            entries.replaceSubrange(index...index, with: [.unknown(offset), .added(text), .unknown(count - offset)])
        } else {
            entries.insert(.added(text), at: index)
        }
    }

    // MARK: The comparison

    /// Two sides made of the lines that are known, with the number each has in the file.
    struct Comparison: Equatable {
        struct Side: Equatable {
            var lines: [String] = []
            /// Counted from 1; 0 where lines are left out.
            var numbers: [Int] = []
        }

        var left = Side(), right = Side()
        var hunks: [Hunk] = []

        var isEmpty: Bool { left.lines.isEmpty && right.lines.isEmpty }
        var additions: Int { hunks.reduce(0) { $0 + $1.rightCount } }
        var deletions: Int { hunks.reduce(0) { $0 + $1.leftCount } }

        /// What stands in for the lines that are left out.
        static let leftOut = "⋯"

        /// Another comparison of the same file, what came of it after this one.
        mutating func append(_ other: Comparison) {
            guard !other.isEmpty else { return }
            leaveOut()
            let (l, r) = (left.lines.count, right.lines.count)
            left.lines += other.left.lines
            left.numbers += other.left.numbers
            right.lines += other.right.lines
            right.numbers += other.right.numbers
            hunks += other.hunks.map { Hunk(leftStart: $0.leftStart + l, leftCount: $0.leftCount, rightStart: $0.rightStart + r, rightCount: $0.rightCount) }
        }

        /// The same with lines that differ in nothing but white space taken for unchanged.
        func ignoringWhitespace() -> Comparison {
            func bare(_ line: String) -> String { line.filter { !$0.isWhitespace } }
            var made = self
            made.hunks = hunks.flatMap { hunk in
                Self.changes(left.lines[hunk.leftStart..<(hunk.leftStart + hunk.leftCount)].map(bare),
                             right.lines[hunk.rightStart..<(hunk.rightStart + hunk.rightCount)].map(bare)).map {
                    Hunk(leftStart: hunk.leftStart + $0.removed.lowerBound, leftCount: $0.removed.count,
                         rightStart: hunk.rightStart + $0.added.lowerBound, rightCount: $0.added.count)
                }
            }
            return made
        }

        /// What differs between the lines taken out at one place and those put in there: one patch may put back what another
        /// took out.
        fileprivate static func changes(_ removed: [String], _ added: [String]) -> [(removed: Range<Int>, added: Range<Int>)] {
            guard !removed.isEmpty, !added.isEmpty, let same = Myers.matches(removed, added, maxEdits: 2000) else { return [(removed.indices, added.indices)] }
            var changes: [(Range<Int>, Range<Int>)] = [], i = 0, j = 0
            while i < removed.count || j < added.count {
                let start = (i, j)
                while i < removed.count, !same.a[i] { i += 1 }
                while j < added.count, !same.b[j] { j += 1 }
                if (i, j) != start { changes.append((start.0..<i, start.1..<j)) }
                while i < removed.count, j < added.count, same.a[i], same.b[j] { (i, j) = (i + 1, j + 1) }
            }
            return changes
        }

        /// Says that lines are left out, unless there are none above: there the first number says it.
        fileprivate mutating func leaveOut() {
            if isEmpty { return }
            left.lines.append(Self.leftOut)
            left.numbers.append(0)
            right.lines.append(Self.leftOut)
            right.numbers.append(0)
        }
    }

    var comparison: Comparison {
        var made = Comparison(), old = 1, new = 1, index = 0
        func isChange(_ entry: Entry) -> Bool {
            switch entry {
            case .removed, .added: true
            case .unknown, .same: false
            }
        }
        while index < entries.count {
            switch entries[index] {
            case .unknown(let count):
                index += 1
                // Whether there is anything below the last line named, no patch tells.
                if index < entries.count { made.leaveOut() }
                (old, new) = (old + count, new + count)
            case .same(let line):
                made.add([line], [line], &old, &new)
                index += 1
            case .removed, .added:
                var removed: [String] = [], added: [String] = []
                while index < entries.count, isChange(entries[index]) {
                    if case .removed(let line) = entries[index] { removed.append(line) }
                    if case .added(let line) = entries[index] { added.append(line) }
                    index += 1
                }
                made.change(removed, added, &old, &new)
            }
        }
        return made
    }
}

private extension PatchedFile.Comparison {
    mutating func add(_ before: [String], _ after: [String], _ old: inout Int, _ new: inout Int) {
        left.lines += before
        left.numbers += before.indices.map { old + $0 }
        right.lines += after
        right.numbers += after.indices.map { new + $0 }
        (old, new) = (old + before.count, new + after.count)
    }

    /// Lines taken out and others put in at one place.
    mutating func change(_ removed: [String], _ added: [String], _ old: inout Int, _ new: inout Int) {
        var i = 0, j = 0
        for change in Self.changes(removed, added) + [(removed.count..<removed.count, added.count..<added.count)] {
            add(Array(removed[i..<change.removed.lowerBound]), Array(added[j..<change.added.lowerBound]), &old, &new)
            if !change.removed.isEmpty || !change.added.isEmpty {
                hunks.append(Hunk(leftStart: left.lines.count, leftCount: change.removed.count, rightStart: right.lines.count, rightCount: change.added.count))
                add(Array(removed[change.removed]), Array(added[change.added]), &old, &new)
            }
            (i, j) = (change.removed.upperBound, change.added.upperBound)
        }
    }
}
