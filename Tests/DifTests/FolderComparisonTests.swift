import XCTest
@testable import DifKit

/// Two folders compared file by file (#146).
@MainActor
final class FolderComparisonTests: XCTestCase {
    private var folder: URL!
    private var left: URL { folder.appendingPathComponent("left") }
    private var right: URL { folder.appendingPathComponent("right") }

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-folders-\(UUID().uuidString)")
        for side in [left, right] { try FileManager.default.createDirectory(at: side, withIntermediateDirectories: true) }
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: folder) }

    private func write(_ side: URL, _ files: [String: String]) throws {
        for (path, text) in files {
            let file = side.appendingPathComponent(path)
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(text.utf8).write(to: file)
        }
    }

    private func git(_ dir: URL, _ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = dir
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0)
    }

    private func compare(_ options: FolderComparison.Options = .init()) async throws -> FolderComparison.Outcome {
        let outcome = await FolderComparison.compare(left: left, right: right, options: options)
        return try XCTUnwrap(outcome)
    }

    private func told(_ outcome: FolderComparison.Outcome) -> [String] { outcome.changes.map { "\($0.kind.letter) \($0.path)" } }

    func testWhatDiffersAndWhatOnlyOneSideHas() async throws {
        try write(left, ["same.txt": "a\n", "src/size.txt": "one\n", "src/bytes.txt": "abc\n", "old/deep/gone.txt": "x\n", "empty.txt": "", ".DS_Store": "l", ".git/HEAD": "x"])
        try write(right, ["same.txt": "a\n", "src/size.txt": "three\n", "src/bytes.txt": "abd\n", "new.txt": "x\n", "empty.txt": "", ".DS_Store": "right"])
        let outcome = try await compare()
        XCTAssertEqual(told(outcome), ["A new.txt", "D old/deep/gone.txt", "M src/bytes.txt", "M src/size.txt"])
        XCTAssertEqual(outcome.same, 2)
        XCTAssertEqual(outcome.ignored, 0)
        XCTAssertEqual(outcome.unreadable, [])
    }

    func testAFileAndAFolderOfOneNameAreTwoThings() async throws {
        try write(left, ["thing": "a file\n"])
        try write(right, ["thing/inside.txt": "x\n"])
        let outcome = try await compare()
        XCTAssertEqual(told(outcome), ["D thing", "A thing/inside.txt"])
    }

    func testLinksAreComparedByWhereTheyLeadAndNotFollowed() async throws {
        let files = FileManager.default
        try write(left, ["a.txt": "a\n"])
        try write(right, ["a.txt": "a\n"])
        for side in [left, right] {
            try files.createSymbolicLink(atPath: side.appendingPathComponent("round").path, withDestinationPath: ".")
            try files.createSymbolicLink(atPath: side.appendingPathComponent("lead").path, withDestinationPath: side == left ? "a.txt" : "b.txt")
        }
        let outcome = try await compare()
        XCTAssertEqual(told(outcome), ["M lead"])
        XCTAssertEqual(outcome.same, 2, "a.txt, and the link that leads round to its own folder")
        let doc = await DiffLoader.load(DiffRequest(root: right, path: "lead", kind: .modified, source: .folders(left: left)))
        XCTAssertEqual(doc.left.lines, ["a.txt"])
        XCTAssertEqual(doc.right.lines, ["b.txt"])
    }

    func testAnythingLargeIsReadToItsEnd() async throws {
        let long = String(repeating: "0123456789abcdef", count: 40_000)
        try write(left, ["same.bin": long, "end.bin": long + "a"])
        try write(right, ["same.bin": long, "end.bin": long + "b"])
        let outcome = try await compare()
        XCTAssertEqual(told(outcome), ["M end.bin"])
        XCTAssertEqual(outcome.same, 1)
    }

    func testWhiteSpaceAloneCanBeLeftOut() async throws {
        try write(left, ["ends.txt": "a\r\nb\r\n", "indent.txt": "if x\n    y\n", "words.txt": "a b\n", "lines.txt": "a\nb\n", "last.txt": "a"])
        try write(right, ["ends.txt": "a\nb\n", "indent.txt": "if x\n\ty\n", "words.txt": "a c\n", "lines.txt": "a\n\nb\n", "last.txt": "a\n"])
        let all = try await compare()
        XCTAssertEqual(all.changes.count, 5)
        let some = try await compare(.init(ignoreWhitespace: true))
        XCTAssertEqual(told(some), ["M lines.txt", "M words.txt"], "an empty line is a line, as for git")
        XCTAssertEqual(some.same, 3)
    }

    func testWhatGitLeavesOutIsLeftOutUnlessTheOtherSideKeepsIt() async throws {
        for side in [left, right] { try git(side, "init", "-q") }
        try write(left, [".gitignore": "build/\n*.log\n", "build/out.o": "1", "run.log": "1", "kept.log": "1", "src/a.txt": "1\n"])
        try write(right, [".gitignore": "build/\n", "build/out.o": "2", "kept.log": "2", "src/a.txt": "1\n"])
        let outcome = try await compare()
        XCTAssertEqual(told(outcome), ["M .gitignore", "M kept.log"], "git keeps kept.log on the right")
        XCTAssertEqual(outcome.ignored, 2, "build and run.log")
        let all = try await compare(.init(includeIgnored: true))
        XCTAssertEqual(told(all), ["M .gitignore", "M build/out.o", "M kept.log", "D run.log"])
        XCTAssertEqual(all.ignored, 0)
    }

    func testWhatGitLeavesOutIsLeftOutBesideAPlainCopyAndInRepositoriesInside() async throws {
        // On the left a folder of repositories, in no repository itself; on the right a copy without git.
        try write(left, ["shop/.gitignore": "node_modules/\n", "shop/node_modules/x/i.js": "1", "shop/a.txt": "1\n"])
        try git(left.appendingPathComponent("shop"), "init", "-q")
        try write(right, ["shop/.gitignore": "node_modules/\n", "shop/node_modules/x/i.js": "2", "shop/a.txt": "2\n"])
        let outcome = try await compare()
        XCTAssertEqual(told(outcome), ["M shop/a.txt"])
        XCTAssertEqual(outcome.ignored, 1)
    }

    func testAFolderGitLeavesOutIsComparedWhenItIsTheOnePicked() async throws {
        try git(folder, "init", "-q")
        try write(folder, [".gitignore": "left/\nright/\n"])
        try write(left, ["a.txt": "1\n"])
        try write(right, ["a.txt": "2\n"])
        let outcome = try await compare()
        XCTAssertEqual(told(outcome), ["M a.txt"])
    }

    func testWhatCannotBeReadIsSaidSo() async throws {
        try write(left, ["shut.txt": "1\n", "closed/a.txt": "1\n", "a.txt": "1\n"])
        try write(right, ["shut.txt": "2\n", "closed/a.txt": "1\n", "a.txt": "1\n"])
        let shut = left.appendingPathComponent("shut.txt").path, closed = right.appendingPathComponent("closed").path
        chmod(shut, 0)
        chmod(closed, 0)
        defer { chmod(closed, 0o755) }
        let outcome = try await compare()
        XCTAssertEqual(outcome.unreadable, ["closed", "shut.txt"])
        XCTAssertEqual(told(outcome), [], "not taken for a folder only the left has")
        XCTAssertEqual(outcome.same, 1)
    }

    func testNoMoreAreListedThanTheLimit() async throws {
        try write(left, Dictionary(uniqueKeysWithValues: (0..<20).map { ("f\($0).txt", "x") }))
        let outcome = try await compare(.init(limit: 5))
        XCTAssertEqual(outcome.changes.count, 5)
        XCTAssertTrue(outcome.isCut)
    }

    func testAFileOfTheListShowsBothSidesReadOnly() async throws {
        try write(left, ["a.txt": "one\ntwo\n", "gone.txt": "x\n"])
        try write(right, ["a.txt": "one\nthree\n"])
        let both = await DiffLoader.load(DiffRequest(root: right, path: "a.txt", kind: .modified, source: .folders(left: left)))
        XCTAssertEqual(both.hunks.count, 1)
        XCTAssertNil(both.editing)
        XCTAssertEqual([both.leftTitle, both.rightTitle], ["left", "right"])
        let one = await DiffLoader.load(DiffRequest(root: right, path: "gone.txt", kind: .deleted, source: .folders(left: left)))
        XCTAssertEqual(one.deletions, 1)
        XCTAssertEqual(one.leftTitle, "left")
        XCTAssertNotEqual(one.rightTitle, "right")
    }

    func testTheTwoAreToldApartByTheirNames() {
        func names(_ a: String, _ b: String) -> [String] { let names = FolderComparison.names(a, b); return [names.0, names.1] }
        XCTAssertEqual(names("/w/shop-old", "/w/shop"), ["shop-old", "shop"])
        XCTAssertEqual(names("/w/old/shop", "/w/new/shop"), ["old/shop", "new/shop"])
        XCTAssertEqual(names("/shop", "/w/shop"), ["shop", "w/shop"])
        XCTAssertEqual(names("/w/shop", "/w/shop"), ["w/shop", "w/shop"])
    }

    // MARK: The window

    private func waitFor(_ what: String, _ condition: () -> Bool) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("waited for \(what)")
    }

    func testTheWindowListsWhatDiffersAndGoesThroughIt() async throws {
        try write(left, ["src/a.txt": "1\n", "src/b.txt": "1\n", "gone.txt": "x\n"])
        try write(right, ["src/a.txt": "2\n", "src/b.txt": "2\n", "new.txt": "x\n"])
        let store = AppStore(comparesFolders: true)
        defer { store.closeDown() }
        let folders = try XCTUnwrap(store.folders)
        XCTAssertFalse(store.isMainWindow)
        XCTAssertTrue(store.offers("git.refresh"))
        XCTAssertFalse(store.offers("git.push"))
        store.dropFolders([left, right], on: .left)
        try await waitFor("the comparison") { folders.outcome != nil }
        XCTAssertEqual(folders.selectedID, "f:src/a.txt", "the first file is on screen")
        XCTAssertEqual(store.viewer.request?.path, "src/a.txt")
        let rows = ChangeTree.sideRows(changes: folders.outcome?.changes ?? [], flat: true, collapsed: [], filter: "")
        XCTAssertEqual(rows.map(\.id), ["g:differ", "f:src/a.txt", "f:src/b.txt", "g:left", "f:gone.txt", "g:right", "f:new.txt"])

        folders.collapsed = ["g:left"]
        XCTAssertTrue(store.stepFile(1))
        XCTAssertEqual(store.peekFile(1), "gone.txt")
        XCTAssertTrue(store.stepFile(1))
        XCTAssertEqual(store.viewer.request?.kind, .deleted)
        XCTAssertEqual(folders.collapsed, [], "its group is folded out")
        XCTAssertTrue(store.stepFile(1))
        XCTAssertFalse(store.stepFile(1), "the last")

        // Compared again, the file picked stays so; swapped, what only the right had is on the left.
        try write(left, ["new.txt": "y\n"])
        store.refreshCurrent()
        try await waitFor("the second comparison") { folders.outcome?.changes.count == 4 && folders.selectedChange?.kind == .modified }
        XCTAssertEqual(folders.selectedID, "f:new.txt")
        store.swapComparedFolders()
        try await waitFor("the swapped comparison") { folders.outcome != nil }
        XCTAssertEqual(folders.outcome?.changes.first { $0.path == "gone.txt" }?.kind, .added)
    }
}
