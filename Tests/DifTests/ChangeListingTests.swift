import XCTest
@testable import DifKit

/// The kept rows of the file lists (#121): what is under a folder is found without going through every file, and is what
/// the commands take.
final class ChangeListingTests: XCTestCase {
    private func change(_ path: String, _ kind: FileChange.Kind, _ stage: FileChange.Stage? = nil) -> FileChange {
        var change = FileChange(path: path, oldPath: nil, kind: kind)
        change.stage = stage
        return change
    }

    func testTheFilesUnderARowAreThoseTheCommandsTake() {
        var changes = [
            change("src/app.rs", .modified),
            change("src/app/mod.rs", .added),
            change("src/app-old/mod.rs", .modified),
            change("src/app/views/list.rs", .untracked),
            change("src/数据/表.rs", .untracked),
            change("src0/a.rs", .untracked),
            change("readme.md", .modified),
        ]
        func check(line: UInt = #line) {
            for filter in ["", "mod", "nothing"] {
                for split in [true, false] {
                    let rows = ChangeTree.rows(changes: changes, flat: false, collapsed: [], filter: filter, splitUnversioned: split)
                    let files = FilesByPlace(changes: changes, filter: filter, split: split)
                    let shown = GroupChangeTree.visible(changes, filter: filter)
                    for row in rows where row.file == nil {
                        let found = files.files(under: row.id, in: changes).map { ChangeRow.fileID(changes[Int($0)]) }.sorted()
                        let wanted = ChangeTree.files(for: [row.id], in: shown).map { ChangeRow.fileID($0) }.sorted()
                        XCTAssertEqual(found, wanted, "\(row.id) with \(filter)", line: line)
                        XCTAssertFalse(found.isEmpty, line: line)
                    }
                    XCTAssertEqual(files.files(under: nil, in: changes).count, shown.count, line: line)
                }
            }
        }
        check()
        // The staging-area mode's halves (#35), one file in both.
        changes[0].stage = .staged
        changes[1].stage = .staged
        changes.append(change("src/app.rs", .modified, .unstaged))
        check()
    }

    func testAFoldersTickSaysWhetherAllSomeOrNoneGoIn() {
        let changes = [change("a/1", .modified), change("a/2", .modified), change("b/1", .modified)]
        let files = FilesByPlace(changes: changes, filter: "", split: true)
        func tick(_ row: String?, on: Set<String>, mixed: Set<String> = []) -> Inclusion {
            files.inclusion(of: row, in: changes) { on.contains($0.path) ? .on : mixed.contains($0.path) ? .mixed : .off }
        }
        XCTAssertEqual(tick("d:changes:a", on: ["a/1", "a/2"]), .on)
        XCTAssertEqual(tick("d:changes:a", on: ["a/1"]), .mixed)
        XCTAssertEqual(tick("d:changes:b", on: ["a/1"]), .off)
        XCTAssertEqual(tick("d:changes:b", on: [], mixed: ["b/1"]), .mixed)
        XCTAssertEqual(tick("g:changes", on: ["a/1", "a/2", "b/1"]), .on)
        XCTAssertEqual(tick("g:unversioned", on: ["a/1"]), .off)
        XCTAssertEqual(tick(nil, on: ["a/1"]), .mixed)
    }

    /// Rows are kept while nothing they are made from was written to, and made again after a write of any of it.
    @MainActor
    func testRowsAreMadeAgainOnlyAfterAWrite() {
        let project = Project(url: URL(fileURLWithPath: "/tmp/listing"))
        let kept = Kept<ListingKey, Int>()
        var made = 0
        func rows(filter: String = "") -> Int {
            kept.value(for: ListingKey(parts: [project.changesPart], flat: false, filter: filter)) { made += 1; return made }
        }
        XCTAssertEqual(rows(), 1)
        XCTAssertEqual(rows(), 1)
        project.status.changes = [change("a", .modified)]
        XCTAssertEqual(rows(), 2)
        XCTAssertEqual(rows(), 2)
        project.collapsed.insert("g:changes")
        XCTAssertEqual(rows(), 3)
        XCTAssertEqual(rows(filter: "a"), 4)
        project.commitFiles = [change("b", .modified)]
        XCTAssertEqual(rows(filter: "a"), 4)
        project.status = RepoStatus()
        XCTAssertEqual(rows(filter: "a"), 5)

        let tree = project.treeRowsKey
        XCTAssertEqual(project.treeRowsKey, tree)
        project.treeExpanded.insert("a")
        XCTAssertNotEqual(project.treeRowsKey, tree)
    }

    @MainActor
    func testTheCommitLineCountsWhatGoesIn() {
        let project = Project(url: URL(fileURLWithPath: "/tmp/totals"))
        var first = change("a", .modified), second = change("b", .modified), new = change("c", .untracked)
        (first.additions, first.deletions) = (5, 2)
        (second.additions, second.deletions) = (3, 0)
        (new.additions, new.deletions) = (100, 0)
        project.status.changes = [first, second, new]
        project.excludedLines["a"] = [ChangeLine(removed: false, line: 1, text: "x"), ChangeLine(removed: true, line: 2, text: "y")]
        let totals = project.commitTotals
        XCTAssertEqual([totals.files, totals.partial, totals.added, totals.deleted], [2, 1, 7, 1])
    }

    func testTheLinesOfVeryManyNewFilesAreNotCounted() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-many-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        func git(_ arguments: String...) async throws { _ = try await Git.run(arguments, in: root) }
        try await git("init", "-q")
        try await git("-c", "user.name=Test Author", "-c", "user.email=test@example.com", "commit", "-q", "--allow-empty", "-m", "start")
        func write(_ range: Range<Int>) throws {
            for i in range { try Data("a\nb\n".utf8).write(to: root.appendingPathComponent("new\(i).txt")) }
        }
        try write(0..<1000)
        let few = try await Git.status(in: root).changes
        XCTAssertEqual(few.count, 1000)
        XCTAssertTrue(few.allSatisfy { $0.additions == 2 })
        try write(1000..<1001)
        let many = try await Git.status(in: root).changes
        XCTAssertEqual(many.count, 1001)
        XCTAssertTrue(many.allSatisfy { $0.additions == nil })
    }

    /// A long list lays out only the rows around the ones on screen, and those always cover the screen.
    func testALongListLaysOutTheRowsAroundTheScreen() {
        XCTAssertEqual(ListPlace.laidOut(of: 0, top: 0), 0..<0)
        XCTAssertEqual(ListPlace.laidOut(of: 1000, top: 400), 0..<1000)
        let count = 30_000, height: CGFloat = 22, screen = 2160 / height
        for offset in stride(from: CGFloat(0), through: CGFloat(count) * height - 2160, by: 997) {
            let range = ListPlace.laidOut(of: count, top: ListPlace.top(at: offset, rowHeight: height))
            let first = offset / height
            XCTAssertTrue(CGFloat(range.lowerBound) <= first && min(CGFloat(count), first + screen) <= CGFloat(range.upperBound), "\(offset): \(range)")
            XCTAssertLessThanOrEqual(range.count, 320)
        }
        // The list became shorter than where it was scrolled to: still a range of its rows.
        XCTAssertEqual(ListPlace.laidOut(of: 1200, top: 20_000), 1199..<1200)
    }

    func testARowIsScrolledToOnlyAsFarAsItTakes() {
        func offset(_ row: Int, centered: Bool = false) -> CGFloat? {
            ListPlace.offset(forRow: row, rowHeight: 20, visible: 1000...1400, centered: centered)
        }
        XCTAssertNil(offset(55))
        XCTAssertEqual(offset(10), 200)
        XCTAssertEqual(offset(0), 0)
        XCTAssertEqual(offset(100), 1628) // its bottom edge, and the list's padding, at the bottom of the screen
        XCTAssertEqual(offset(100, centered: true), 1814)
        XCTAssertEqual(offset(2, centered: true), 0)
    }
}
