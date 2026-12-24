import XCTest
@testable import DifKit

/// Three panes for a file in conflict (#178): what the result reads, what the file holds, and what stands beside what.
final class ThreeWayTests: XCTestCase {
    private typealias Merge = ThreeWayMerge

    private func lines(_ text: String) -> [String] { text.split(separator: " ").map(String.init) }

    /// Compares in this process: which lines match is all the tests need.
    private static let compare: Merge.Compare = { a, b in
        guard let same = Myers.matches(a, b, maxEdits: a.count + b.count) else { return nil }
        var hunks: [Hunk] = [], i = 0, j = 0
        while i < a.count || j < b.count {
            let (l, r) = (i, j)
            while i < a.count, !same.a[i] { i += 1 }
            while j < b.count, !same.b[j] { j += 1 }
            if i > l || j > r { hunks.append(Hunk(leftStart: l, leftCount: i - l, rightStart: r, rightCount: j - r)) }
            while i < a.count, j < b.count, same.a[i], same.b[j] { (i, j) = (i + 1, j + 1) }
        }
        return hunks
    }

    /// `git merge-file` of the three, with `options`.
    private func merge(_ versions: Merge.Versions, _ options: [String] = []) async throws -> [String] {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("three-way-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        for (name, text) in [("HEAD", versions.ours), ("base", versions.base ?? []), ("incoming", versions.theirs)] {
            try Data(text.map { $0 + "\n" }.joined().utf8).write(to: dir.appendingPathComponent(name))
        }
        let out = try await Git.run(["merge-file", "-p"] + options + ["HEAD", "base", "incoming"], in: dir, okStatuses: Set(0...127))
        var result = String(decoding: out, as: UTF8.self).components(separatedBy: "\n")
        result.removeLast()
        return result
    }

    private func versions(_ base: String, _ ours: String, _ theirs: String) -> Merge.Versions {
        Merge.Versions(base: lines(base), ours: lines(ours), theirs: lines(theirs))
    }

    private func open(_ file: [String], _ versions: Merge.Versions, crlf: [Bool]? = nil) async throws -> Merge.Opened {
        try await unwrap(Merge.open(file, crlf: crlf, versions: versions, compare: Self.compare))
    }

    private func unwrap<T>(_ value: T?) throws -> T { try XCTUnwrap(value) }

    /// Takes a side's lines as the app does: the text first, then what the conflict is told.
    private func take(_ opened: inout Merge.Opened, _ versions: Merge.Versions, _ index: Int, _ side: ConflictSide) throws {
        let new = (side == .ours ? versions.ours : versions.theirs)[opened.merge.conflicts[index].lines(side)]
        opened.lines.replaceSubrange(try XCTUnwrap(opened.merge.place(index, side)), with: new)
        opened.merge.take(index, side, count: new.count)
    }

    func testAnOpenConflictReadsAsTheCommonAncestor() async throws {
        let v = versions("a b c d e f g h i", "a b OURS d e f g h2 i", "a b THEIRS MORE d e f g h3 i")
        let file = try await merge(v)
        let opened = try await open(file, v)
        XCTAssertEqual(opened.lines, lines("a b c d e f g h i"))
        let c = opened.merge.conflicts
        XCTAssertEqual([c[0].rows, c[0].ours, c[0].theirs], [2..<3, 2..<3, 2..<4])
        XCTAssertEqual([c[1].rows, c[1].ours, c[1].theirs], [7..<8, 7..<8, 8..<9])
        XCTAssertEqual(opened.merge.openCount, 2)
        XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, file, "written back, it is as git left it, markers and all")
    }

    /// A side that took lines out has none in the conflict. Where it belongs is known although the lines around it were changed
    /// since: nothing of what they were comes back.
    func testASideWithoutLinesIsFoundBesideLinesChangedSince() async throws {
        let tookOut = versions("a b c d e f g h", "a b c e f g h", "a b c THEIRS e f g h")
        let mirrored = versions("a b c d e f g h", "a b c OURS e f g h", "a b c e f g h")
        for (v, side) in [(tookOut, ConflictSide.ours), (mirrored, .theirs)] {
            let file = try await merge(v)
            let block = ConflictBlock.find(in: file)[0]
            XCTAssertEqual(block.start, 3)
            for (above, below) in [("a b cx", "ex f g h"), ("a b cx NEW", "ex f g h"), ("a b cx", "NEW ex f g h"), ("a b", "ex f g h"), ("a b cx", "f g h"),
                                   ("a b", "f g h"), ("a", "gx h"), ("a b", "e f g h"), ("a b c", "f g h")] {
                let edited = lines(above) + file[block.start...block.end] + lines(below)
                var opened = try await open(edited, v)
                XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, edited)
                XCTAssertEqual(opened.lines, lines("\(above) d \(below)"), "the ancestor's")
                XCTAssertEqual(opened.merge.conflicts[0].lines(side), 3..<3, "\(above) | \(below)")
                XCTAssertEqual(opened.merge.conflicts[0].lines(side.other), 3..<4, "\(above) | \(below)")
                try take(&opened, v, 0, side)
                XCTAssertEqual(opened.lines, lines("\(above) \(below)"))
            }
        }
    }

    func testASideTakenResolvesItAndTheOtherCanBeAdded() async throws {
        let v = versions("a b c d e f g h i", "a b OURS d e f g h2 i", "a b THEIRS MORE d e f g h3 i")
        var opened = try await open(merge(v), v)
        try take(&opened, v, 0, .theirs)
        XCTAssertEqual(opened.lines, lines("a b THEIRS MORE d e f g h i"))
        XCTAssertFalse(opened.merge.conflicts[0].isOpen)
        XCTAssertEqual(opened.merge.openCount, 1)
        XCTAssertEqual(opened.merge.conflicts[1].rows, 8..<9, "the one below moved along")
        // The file has the lines taken, and the markers of the conflict that is left.
        XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines.joined(separator: " "),
                       "a b THEIRS MORE d e f g <<<<<<< HEAD h2 ======= h3 >>>>>>> incoming i")

        // The other side goes below it, whatever was typed there meanwhile.
        XCTAssertTrue(opened.merge.conflicts[0].addsBelow(.ours))
        opened.lines[2] = "TYPED"
        opened.merge.follow(LineEdit(start: 2, removed: 1, inserted: 1))
        try take(&opened, v, 0, .ours)
        XCTAssertEqual(opened.lines, lines("a b TYPED MORE OURS d e f g h i"))
        XCTAssertEqual(opened.merge.conflicts.map(\.rows), [2..<5, 9..<10])
        XCTAssertNil(opened.merge.place(0, .ours))
        XCTAssertNil(opened.merge.place(0, .theirs))
    }

    func testWithBothSidesDroppedTheAncestorsLinesStay() async throws {
        let v = versions("a b c", "a OURS c", "a THEIRS c")
        let file = try await merge(v)
        var opened = try await open(file, v)
        opened.merge.drop(0, .ours)
        XCTAssertTrue(opened.merge.conflicts[0].isOpen, "the incoming lines may still be wanted")
        XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, file)
        var taken = opened
        try take(&taken, v, 0, .theirs)
        XCTAssertEqual(taken.lines, lines("a THEIRS c"), "in place of the ancestor's lines, not below them")
        opened.merge.drop(0, .theirs)
        XCTAssertFalse(opened.merge.conflicts[0].isOpen)
        XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, lines("a b c"))
    }

    func testTypingIntoAConflictResolvesItAndTypingAroundMovesIt() async throws {
        let v = versions("a b c d e f g h", "a OURS c d e f g2 h", "a THEIRS c d e f g3 h")
        let opened = try await open(merge(v), v)
        func after(_ start: Int, _ removed: Int, _ inserted: Int, _ rows: [Range<Int>], open: [Bool], _ what: String, line: UInt = #line) {
            var merge = opened.merge
            merge.follow(LineEdit(start: start, removed: removed, inserted: inserted))
            XCTAssertEqual(merge.conflicts.map(\.rows), rows, what, line: line)
            XCTAssertEqual(merge.conflicts.map(\.isOpen), open, what, line: line)
        }
        after(0, 0, 2, [3..<4, 8..<9], open: [true, true], "lines above")
        after(1, 0, 1, [2..<3, 7..<8], open: [true, true], "a line put right above it")
        after(2, 0, 1, [1..<2, 7..<8], open: [true, true], "a line put right below it")
        after(1, 1, 3, [1..<4, 8..<9], open: [false, true], "its line typed over")
        after(0, 2, 1, [0..<1, 5..<6], open: [false, true], "its line joined with the one above")
        after(0, 8, 1, [0..<1, 1..<1], open: [false, false], "everything replaced")
        after(7, 1, 0, [1..<2, 6..<7], open: [true, true], "a line below taken out")
        after(3, 0, 0, [1..<2, 6..<7], open: [true, true], "nothing changed")
    }

    func testAFileBothSidesAddedHasNoAncestor() async throws {
        let v = Merge.Versions(base: nil, ours: ["one", "two"], theirs: ["three"])
        let file = lines("<<<<<<< one two ======= three >>>>>>>")
        var opened = try await open(file, v)
        XCTAssertEqual(opened.lines, [""], "a text has a line")
        XCTAssertEqual(opened.merge.conflicts[0].rows, 0..<1)
        XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, file)
        try take(&opened, v, 0, .ours)
        XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, ["one", "two"], "and it is gone with the conflict")
    }

    func testTheAncestorsLinesInTheFileAreTakenFromThere() async throws {
        let v = versions("a b c d", "a OURS c d", "a THEIRS c d")
        var file = try await merge(v, ["--diff3"])
        XCTAssertTrue(file.contains { $0.hasPrefix("|||||||") })
        // Even when somebody wrote something else there.
        file[try XCTUnwrap(file.firstIndex(of: "b"))] = "B"
        let opened = try await open(file, v)
        XCTAssertEqual(opened.lines, lines("a B c d"))
        XCTAssertEqual([opened.merge.conflicts[0].ours, opened.merge.conflicts[0].theirs], [1..<2, 1..<2])
        XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, file)
    }

    func testEachLineKeepsHowItEnds() async throws {
        let v = versions("a b c", "a OURS c", "a THEIRS c")
        let file = try await merge(v)
        let ends = file.indices.map { $0 % 2 == 1 }
        var opened = try await open(file, v, crlf: ends)
        XCTAssertEqual(opened.crlf?.count, opened.lines.count)
        var written = opened.merge.file(opened.lines, crlf: opened.crlf)
        XCTAssertEqual(written.lines, file)
        XCTAssertEqual(written.crlf, ends)
        opened.merge.drop(0, .ours)
        opened.merge.drop(0, .theirs)
        written = opened.merge.file(opened.lines, crlf: opened.crlf)
        XCTAssertEqual(written.lines, lines("a b c"))
        XCTAssertEqual(written.crlf, [ends[0], ends[1], ends[ends.count - 1]])
    }

    func testConflictsAreHeldAgainstEachOtherWhole() async throws {
        // The left lines of the conflict stand in the right text as well, but below it.
        let left = lines("a x y b c"), right = lines("a z b x y c")
        let found = try await unwrap(Merge.pinnedHunks(left, right, pins: [(1..<3, 1..<2)], compare: Self.compare))
        XCTAssertEqual(found.hunks.map { [$0.leftStart, $0.leftCount, $0.rightStart, $0.rightCount] }, [[1, 2, 1, 1], [4, 0, 3, 2]])
        XCTAssertEqual(found.conflicts, [0])
        let unpinned = await Merge.pinnedHunks(left, right, pins: [], compare: Self.compare)
        XCTAssertNotEqual(unpinned?.hunks, found.hunks, "without the pin the lines themselves are matched")
        // One that is empty on both sides is there all the same.
        let empty = await Merge.pinnedHunks(["a", "b"], ["a", "b"], pins: [(1..<1, 1..<1)], compare: Self.compare)
        XCTAssertEqual(empty, Merge.Pinned(hunks: [Hunk(leftStart: 1, leftCount: 0, rightStart: 1, rightCount: 0)], conflicts: [0]))
        // Rows a text does not have, and rows two of them claim, are no reason to fail.
        let beyond = await Merge.pinnedHunks(["a", "b"], ["a"], pins: [(1..<3, 1..<4), (0..<2, 5..<6)], compare: Self.compare)
        XCTAssertEqual(beyond?.hunks.map { [$0.leftStart, $0.leftCount, $0.rightStart, $0.rightCount] }, [[1, 1, 1, 0], [2, 0, 1, 0]])
    }

    func testTheResultScrollsTheSameBesideBothSides() {
        func hunk(_ a: Int, _ b: Int, _ c: Int, _ d: Int) -> Hunk { Hunk(leftStart: a, leftCount: b, rightStart: c, rightCount: d) }
        // Left: rows 1..<3 are one in the result; right: row 1 is three, and two more follow row 4.
        let (a, b) = Merge.sharedSegments([hunk(1, 2, 1, 1)], [hunk(1, 1, 1, 3), hunk(5, 0, 7, 2)], rows: [8, 7, 11])
        XCTAssertEqual(zip(a, b).map { [$0.virtualStart, $0.span, $0.leftCount, $0.rightCount, $1.rightCount] },
                       [[0, 1, 1, 1, 1], [1, 3, 2, 1, 3], [4, 3, 3, 3, 3], [7, 2, 0, 0, 2], [9, 2, 2, 2, 2]])
        for (a, b) in zip(a, b) {
            XCTAssertEqual([a.virtualStart, a.span, a.rightStart, a.rightCount], [b.virtualStart, b.span, b.leftStart, b.leftCount])
        }
        XCTAssertEqual([a[1].hunk, b[1].hunk, a[3].hunk, b[3].hunk], [0, 0, -1, 1])
        // Changes that share rows of the result are one step.
        let (c, d) = Merge.sharedSegments([hunk(1, 1, 1, 1), hunk(3, 0, 3, 1)], [hunk(0, 4, 0, 1)], rows: [5, 6, 3])
        XCTAssertEqual([c[0].span, c[0].leftCount, c[0].rightCount, d[0].rightCount, c[0].hunk, d[0].hunk], [4, 3, 4, 1, -1, 0])
        XCTAssertEqual([c.count, c[1].span], [2, 2])
        XCTAssertTrue(Merge.sharedSegments([], [], rows: [0, 0, 0]).left.isEmpty)
    }

    /// Texts out of a few different lines, so that the same ones turn up all over.
    private func randomVersions(_ random: (Int) -> Int) -> Merge.Versions {
        let words = ["{", "}", "", "a", "b", "c", "return", "if", "x", "y", "z", "end"]
        let base = (0..<(12 + random(30))).map { _ in words[random(words.count)] }
        func changed(_ mark: String) -> [String] {
            var text = base
            for _ in 0..<(1 + random(4)) {
                let at = random(text.count), end = min(at + random(4), text.count)
                text.replaceSubrange(at..<end, with: (0..<random(4)).map { _ in
                    random(3) == 0 ? words[random(words.count)] : "\(mark)\(random(9))"
                })
                if text.isEmpty { text = [mark] }
            }
            return text
        }
        return Merge.Versions(base: base, ours: changed("o"), theirs: changed("t"))
    }

    /// Half resolved, with the lines between the conflicts changed at will, and read again: a side that is taken is what git wrote
    /// into the file for it, and what is around it stays as it is.
    func testAFileChangedAroundItsConflictsOpensAgain() async throws {
        var seed: UInt64 = 20_261_225
        func random(_ n: Int) -> Int {
            seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int(seed >> 33) % n
        }
        var seen = 0, moved = 0
        for round in 0..<100 {
            let v = randomVersions(random)
            let file = try await merge(v)
            let before = try await open(file, v)
            var edited: [String] = [], next = 0
            func edit(to end: Int) {
                var around = Array(file[next..<end])
                // Right below a conflict, right above one, and anywhere.
                for from in 0..<3 {
                    let count = min(random(4), around.count)
                    let at = [0, around.count - count, random(around.count - count + 1)][from]
                    let new = (0..<random(4)).map { "typed \($0)" }
                    if count > 0 || random(3) == 0 { around.replaceSubrange(at..<(at + count), with: new) }
                }
                edited += around
            }
            for block in ConflictBlock.find(in: file) {
                edit(to: block.start)
                edited += file[block.start...block.end]
                next = block.end + 1
            }
            edit(to: file.count)
            let blocks = ConflictBlock.find(in: edited)
            let opened = try await open(edited, v)
            XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, edited, "round \(round)")
            seen += blocks.count
            for (now, then) in zip(opened.merge.conflicts, before.merge.conflicts)
            where now.ours != then.ours || now.theirs != then.theirs || opened.lines[now.rows] != before.lines[then.rows] { moved += 1 }
            for side in [ConflictSide.ours, .theirs] {
                var wanted: [String] = [], next = 0
                for block in blocks {
                    wanted += edited[next..<block.start]
                    wanted += edited[side == .ours ? block.ours : block.theirs]
                    next = block.end + 1
                }
                wanted += edited[next...]
                var one = opened
                for index in blocks.indices { try take(&one, v, index, side) }
                XCTAssertEqual(one.lines, wanted, "round \(round) \(side)")
            }
        }
        // Where the same lines turn up again beside it, there are two places it could be from.
        XCTAssertGreaterThan(seen, 50)
        XCTAssertLessThan(moved * 10, seen)
    }

    /// What git makes of them is right.
    func testWhateverGitMergesComesOutAsGitResolvesIt() async throws {
        var seed: UInt64 = 20_261_224
        func random(_ n: Int) -> Int {
            seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int(seed >> 33) % n
        }
        var seen = 0
        for round in 0..<60 {
            let v = randomVersions(random)
            let file = try await merge(v)
            let opened = try await open(file, v)
            let conflicts = opened.merge.conflicts
            seen += conflicts.count
            XCTAssertEqual(opened.merge.file(opened.lines, crlf: nil).lines, file, "round \(round)")
            for (conflict, block) in zip(conflicts, ConflictBlock.find(in: file)) {
                XCTAssertEqual(v.ours[conflict.ours], file[block.ours], "round \(round)")
                XCTAssertEqual(v.theirs[conflict.theirs], file[block.theirs], "round \(round)")
            }
            for (side, option) in [(ConflictSide.ours, "--ours"), (.theirs, "--theirs")] {
                var one = opened
                for index in conflicts.indices { try take(&one, v, index, side) }
                let git = try await merge(v, [option])
                XCTAssertEqual(one.merge.file(one.lines, crlf: nil).lines, git, "round \(round) \(option)")
            }
            var both = opened
            // From the bottom up, and the incoming side last: the order things are clicked in is nobody's business.
            for index in conflicts.indices.reversed() { try take(&both, v, index, .ours) }
            for index in conflicts.indices { try take(&both, v, index, .theirs) }
            let union = try await merge(v, ["--union"])
            XCTAssertEqual(both.lines, union, "round \(round)")

            // The changes on both sides fit the texts, and the result has one place between them.
            for state in [opened, both] {
                let left = try await unwrap(Merge.pinnedHunks(v.ours, state.lines, pins: state.merge.pins(.ours), compare: Self.compare))
                let right = try await unwrap(Merge.pinnedHunks(state.lines, v.theirs, pins: state.merge.pins(.theirs), compare: Self.compare))
                XCTAssertEqual([left.conflicts.count, right.conflicts.count], [conflicts.count, conflicts.count])
                for (from, to, found) in [(v.ours, state.lines, left), (state.lines, v.theirs, right)] {
                    var l = 0, r = 0
                    for hunk in found.hunks {
                        XCTAssertEqual(from[l..<hunk.leftStart], to[r..<hunk.rightStart], "round \(round)")
                        (l, r) = (hunk.leftEnd, hunk.rightEnd)
                    }
                    XCTAssertEqual(from[l...], to[r...], "round \(round)")
                }
                let (a, b) = Merge.sharedSegments(left.hunks, right.hunks, rows: [v.ours.count, state.lines.count, v.theirs.count])
                var next = [0, 0, 0, 0]
                for (a, b) in zip(a, b) {
                    XCTAssertEqual([a.virtualStart, a.leftStart, a.rightStart, b.rightStart], next, "round \(round)")
                    XCTAssertEqual([b.virtualStart, b.span, b.leftStart, b.leftCount], [a.virtualStart, a.span, a.rightStart, a.rightCount])
                    XCTAssertEqual(a.span, max(a.leftCount, a.rightCount, b.rightCount))
                    next = [next[0] + a.span, next[1] + a.leftCount, next[2] + a.rightCount, next[3] + b.rightCount]
                }
                XCTAssertEqual(Array(next[1...]), [v.ours.count, state.lines.count, v.theirs.count], "round \(round)")
            }
        }
        XCTAssertGreaterThan(seen, 25)
    }
}
