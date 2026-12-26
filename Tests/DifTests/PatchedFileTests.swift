import XCTest
@testable import DifKit

/// What a series of patches tells of a file (#206).
final class PatchedFileTests: XCTestCase {
    /// `-3 text` for a line taken out, `+3`, ` 3/4` for one that stays, `⋯` where lines are left out.
    private func shown(_ made: PatchedFile.Comparison, line: UInt = #line) -> [String] {
        XCTAssertEqual(made.left.lines.count, made.left.numbers.count, line: line)
        XCTAssertEqual(made.right.lines.count, made.right.numbers.count, line: line)
        let doc = DiffDocument(left: TextBuffer(lines: made.left.lines), right: TextBuffer(lines: made.right.lines), hunks: made.hunks, language: .plain)
        return doc.unifiedRows.map { row in
            switch row.kind {
            case .removed: return "-\(made.left.numbers[Int(row.left)]) \(made.left.lines[Int(row.left)])"
            case .added: return "+\(made.right.numbers[Int(row.right)]) \(made.right.lines[Int(row.right)])"
            case .context:
                let (l, r) = (Int(row.left), Int(row.right))
                XCTAssertEqual(made.left.lines[l], made.right.lines[r], "both sides have it", line: line)
                return made.left.numbers[l] == 0 ? made.left.lines[l] : " \(made.left.numbers[l])/\(made.right.numbers[r]) \(made.left.lines[l])"
            }
        }
    }

    func testOnePatchShowsWhatItNames() {
        var file = PatchedFile()
        XCTAssertTrue(file.apply("@@ -10,3 +10,4 @@\n a\n-b\n+B\n+B2\n c\n@@ -40,2 +41,1 @@\n x\n-y\n"))
        XCTAssertEqual(shown(file.comparison), [" 10/10 a", "-11 b", "+11 B", "+12 B2", " 12/13 c", "⋯", " 40/41 x", "-41 y"])
        XCTAssertEqual(file.comparison.additions, 2)
        XCTAssertEqual(file.comparison.deletions, 2)
        XCTAssertFalse(file.isNew || file.isGone)
    }

    func testPatchesOfOneTurnBecomeOneChange() {
        var file = PatchedFile()
        XCTAssertTrue(file.apply("@@ -10,2 +10,4 @@\n a\n+one\n+two\n b\n"))
        // The numbers are those of the file as the first patch left it.
        XCTAssertTrue(file.apply("@@ -11,3 +11,3 @@\n one\n-two\n+TWO\n b\n@@ -30,1 +30,2 @@\n z\n+end\n"))
        XCTAssertTrue(file.apply("@@ -2,1 +2,0 @@\n-early\n"))
        XCTAssertEqual(shown(file.comparison), ["-2 early", "⋯", " 10/9 a", "+10 one", "+11 TWO", " 11/12 b", "⋯", " 28/29 z", "+30 end"])
    }

    func testWhatIsPutBackIsNoChange() {
        var file = PatchedFile()
        XCTAssertTrue(file.apply("@@ -5,3 +5,1 @@\n a\n-b\n-c\n"))
        XCTAssertTrue(file.apply("@@ -5,1 +5,3 @@\n a\n+b\n+C\n"))
        XCTAssertEqual(shown(file.comparison), [" 5/5 a", " 6/6 b", "-7 c", "+7 C"])
        XCTAssertTrue(file.apply("@@ -7,1 +7,1 @@\n-C\n+c\n"))
        XCTAssertEqual(file.comparison.hunks, [])
    }

    func testANewFileIsWhollyAdded() {
        var file = PatchedFile()
        XCTAssertTrue(file.write("a\nb\n"))
        XCTAssertTrue(file.apply("@@ -1,2 +1,3 @@\n a\n-b\n+B\n+c\n"))
        XCTAssertTrue(file.isNew)
        XCTAssertEqual(shown(file.comparison), ["+1 a", "+2 B", "+3 c"])
        XCTAssertTrue(file.write("x\n"), "written once more")
        XCTAssertEqual(shown(file.comparison), ["+1 x"])
        XCTAssertTrue(file.isNew)
    }

    func testADeletedFileIsWhollyTakenOut() {
        var file = PatchedFile()
        XCTAssertTrue(file.delete("a\nb\n"))
        XCTAssertTrue(file.isGone)
        XCTAssertEqual(shown(file.comparison), ["-1 a", "-2 b"])
        // Deleted and written again: only what differs is a change.
        XCTAssertTrue(file.write("a\nB\n"))
        XCTAssertFalse(file.isGone || file.isNew)
        XCTAssertEqual(shown(file.comparison), [" 1/1 a", "-2 b", "+2 B"])

        // Its text also tells the lines a patch before left open, as they were at first.
        var changed = PatchedFile()
        XCTAssertTrue(changed.apply("@@ -2,1 +2,2 @@\n-b\n+B\n+B2\n"))
        XCTAssertFalse(changed.delete("a\nother\nB2\nc\n"), "not what the patch left")
        XCTAssertTrue(changed.delete("a\nB\nB2\nc\n"))
        XCTAssertEqual(shown(changed.comparison), ["-1 a", "-2 b", "-3 c"])
        XCTAssertFalse(changed.delete("a\n"), "gone already")
    }

    func testAPatchThatDoesNotFollowIsRefused() {
        var file = PatchedFile()
        XCTAssertTrue(file.apply("@@ -5,2 +5,2 @@\n a\n-b\n+B\n"))
        let before = file.comparison
        XCTAssertFalse(file.apply("@@ -5,2 +5,2 @@\n changed by a script\n-B\n+C\n"))
        XCTAssertFalse(file.apply("@@ -5,2 +5,1 @@\n a\n-b\n"), "that line is gone")
        XCTAssertFalse(file.write("all new\n"), "most of the file is not known")
        XCTAssertEqual(file.comparison, before, "nothing of it was taken in")

        // What came of it after that stands below, by itself.
        var both = file.comparison, later = PatchedFile()
        XCTAssertTrue(later.apply("@@ -2,1 +2,1 @@\n-x\n+y\n"))
        both.append(later.comparison)
        XCTAssertEqual(shown(both), [" 5/5 a", "-6 b", "+6 B", "⋯", "-2 x", "+2 y"])
        both.append(PatchedFile().comparison)
        XCTAssertEqual(both.left.lines.count, 4)
        var nothing = PatchedFile().comparison
        nothing.append(later.comparison)
        XCTAssertEqual(shown(nothing), ["-2 x", "+2 y"])
    }

    func testLinesThatDifferInWhiteSpaceAlone() {
        var file = PatchedFile()
        XCTAssertTrue(file.apply("@@ -3,3 +3,4 @@\n-a b\n-if x\n-end\n+  a  b\n+if (x) {\n+\tend\n+}\n@@ -9,1 +10,1 @@\n-z\n+ z\n"))
        XCTAssertEqual(file.comparison.hunks.count, 2)
        let made = file.comparison.ignoringWhitespace()
        XCTAssertEqual(made.hunks.map { [$0.leftStart, $0.leftCount, $0.rightStart, $0.rightCount] }, [[1, 1, 1, 1], [3, 0, 3, 1]])
        XCTAssertEqual(made.left, file.comparison.left, "the lines themselves stay")
    }

    func testHeadersAndMarksAreNoLines() {
        var file = PatchedFile()
        XCTAssertTrue(file.apply("--- a/x\n+++ b/x\n@@ -1 +1 @@ func a() {\n-a\n\\ No newline at end of file\n+-- b\n\\ No newline at end of file\n@@ -3,0 +4,2 @@\n+c\n+\n"))
        XCTAssertEqual(shown(file.comparison), ["-1 a", "+1 -- b", "⋯", "+4 c", "+5 "])
        XCTAssertTrue(file.apply(""))
        XCTAssertTrue(file.apply("nothing of the kind\n@@ broken @@\n-a\n"))
        XCTAssertEqual(file.comparison.hunks.count, 2)
    }

    /// Against git itself: random edits of a file, a patch for each with one line around the changes, as Codex writes them.
    func testRandomEditsComeOutAsGitHasThem() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("patched-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        var random = SystemRandomNumberGenerator()
        func diff(_ a: [String], _ b: [String]) async throws -> String {
            for (name, lines) in [("a", a), ("b", b)] {
                try Data(lines.map { $0 + "\n" }.joined().utf8).write(to: dir.appendingPathComponent(name))
            }
            let out = try await Git.run(["diff", "--no-index", "--no-color", "--no-ext-diff", "-U1", "a", "b"], in: dir, okStatuses: [0, 1])
            return String(decoding: out, as: UTF8.self)
        }
        for round in 0..<12 {
            let first = (0..<Int.random(in: 1...60, using: &random)).map { "line \($0 % 17)" }
            var now = first, file = PatchedFile()
            for step in 0..<Int.random(in: 1...5, using: &random) {
                var next = now
                for _ in 0..<Int.random(in: 1...3, using: &random) {
                    let at = Int.random(in: 0...next.count, using: &random)
                    if at < next.count, Bool.random(using: &random) { next.remove(at: at) }
                    if Bool.random(using: &random) { next.insert("new \(round).\(step).\(Int.random(in: 0...3, using: &random))", at: min(at, next.count)) }
                }
                let patch = try await diff(now, next)
                XCTAssertTrue(file.apply(patch), "round \(round), step \(step):\n\(patch)")
                now = next
            }
            let made = file.comparison
            for (side, whole) in [(made.left, first), (made.right, now)] {
                for (line, number) in zip(side.lines, side.numbers) where number > 0 { XCTAssertEqual(line, whole[number - 1], "line \(number) of round \(round)") }
            }
            // Everything that differs is in it: the changes made to the first text give the last one.
            var made2 = first
            for hunk in made.hunks.reversed() {
                let old = made.left.numbers[hunk.leftStart..<(hunk.leftStart + hunk.leftCount)], new = made.right.lines[hunk.rightStart..<(hunk.rightStart + hunk.rightCount)]
                let at = old.first.map { $0 - 1 } ?? Self.place(before: hunk, made, first.count)
                made2.replaceSubrange(at..<(at + old.count), with: new)
            }
            XCTAssertEqual(made2, now, "round \(round)")
        }
    }

    /// Where in the old file lines were put in that replace none: by the numbers of the new one, less what was put in above.
    private static func place(before hunk: Hunk, _ made: PatchedFile.Comparison, _ count: Int) -> Int {
        var at = made.right.numbers[hunk.rightStart] - 1
        for other in made.hunks where other.rightStart < hunk.rightStart { at += other.leftCount - other.rightCount }
        return min(at, count)
    }
}
