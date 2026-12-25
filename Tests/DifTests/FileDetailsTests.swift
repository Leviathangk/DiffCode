import XCTest
@testable import DifKit

/// The details column of the file tree: how its numbers are written, and that they follow the files on disk.
@MainActor
final class FileDetailsTests: XCTestCase {
    private var folder: URL!

    override func setUp() async throws {
        folder = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("DifDetails-" + UUID().uuidString, isDirectory: true).resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        FileDetails.shared.forget()
        try? FileManager.default.removeItem(at: folder)
    }

    private func write(_ text: String, to name: String) throws {
        try text.write(to: folder.appendingPathComponent(name), atomically: true, encoding: .utf8)
    }

    private func git(_ arguments: String...) async throws {
        _ = try await Git.run(["-c", "user.name=Test Author", "-c", "user.email=test@example.com"] + arguments, in: folder)
    }

    private func row(_ path: String, isIgnored: Bool = false) -> TreeRow {
        TreeRow(id: TreeRow.fileID(path), path: path, name: path, depth: 0, isDirectory: false, isIgnored: isIgnored)
    }

    /// What the rows of these files show right now. Asks for what is missing, as drawing them does.
    private func shown(_ paths: String..., by details: FileDetails) -> [TreeFileDetail?] {
        var rows = paths.map { row($0) }
        details.fill(&rows, root: folder)
        return rows.map(\.detail)
    }

    private func wait(for what: String, _ isThere: () -> Bool) async throws {
        for _ in 0..<500 {
            if isThere() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("waited in vain for " + what)
    }

    func testSizesAndDatesAreWrittenCompactly() {
        XCTAssertEqual([0, 820, 13_540, 7 << 20, 250 << 20].map(FileDetails.sizeText), ["0 B", "820 B", "13.2 KB", "7.0 MB", "250 MB"])
        let date = Calendar(identifier: .gregorian).date(from: DateComponents(year: 2024, month: 3, day: 5, hour: 9, minute: 4))!
        XCTAssertEqual(FileDetails.dateText(date), "2024/03/05 09:04")
    }

    /// Drawing only asks; the numbers come from the background, and the window hears of it.
    func testTheNumbersArriveFromTheBackground() async throws {
        try await git("init", "-q", "-b", "main")
        try write("# help\n", to: "HELP.md")
        try await git("add", "-A")
        try await git("commit", "-q", "-m", "First")
        try write("new\n", to: "new.txt")
        let details = FileDetails()
        var told = 0
        FileDetails.onArrive = { [folder] in if $0 == folder { told += 1 } }
        defer { FileDetails.onArrive = nil }

        XCTAssertEqual(shown("HELP.md", "new.txt", by: details), [nil, nil], "nothing is read while rows are made")
        try await wait(for: "the commit times") { shown("HELP.md", by: details)[0]?.committed != nil }
        let rows = shown("HELP.md", "new.txt", by: details)
        XCTAssertEqual(rows.map { $0?.size }, [7, 4])
        XCTAssertNil(rows[1]?.committed, "not committed yet")
        try await wait(for: "word of it") { told > 0 }

        var ignored = [row("HELP.md", isIgnored: true)]
        details.fill(&ignored, root: folder)
        XCTAssertNil(ignored[0].detail, "git never says that an ignored file changed")
    }

    /// A file deleted in the work tree is still in the tree: asked for once, not with every row that is drawn.
    func testAFileThatCannotBeReadIsAskedForOnceUntilItChanges() async throws {
        let details = FileDetails()
        _ = shown("gone.txt", by: details)
        try await wait(for: "both answers") { details.version(root: folder) == 2 } // the file's, the log's
        XCTAssertEqual(shown("gone.txt", by: details), [nil])
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(details.version(root: folder), 2, "not read again")

        try write("# back\n", to: "gone.txt")
        details.changed(["gone.txt"], headMoved: false, root: folder)
        try await wait(for: "the file that is back") { shown("gone.txt", by: details)[0]?.size == 7 }
    }

    /// Something changing while git's log and the files are read must not cost the others their numbers: nothing would
    /// ask for those again.
    func testAChangeWhileReadingLeavesTheOthersTheirNumbers() async throws {
        try await git("init", "-q", "-b", "main")
        let names = (0..<300).map { "f\($0).txt" }
        for name in names { try write("1\n", to: name) }
        try await git("add", "-A")
        try await git("commit", "-q", "-m", "First")
        let details = FileDetails()
        details.request(names, root: folder)
        try write("longer\n", to: "f0.txt")
        details.changed(["f0.txt"], headMoved: false, root: folder)
        details.changed([], headMoved: true, root: folder)
        try await wait(for: "all numbers") {
            var rows = names.map { row($0) }
            details.fill(&rows, root: folder)
            return rows[0].detail?.size == 7 && rows.dropFirst().allSatisfy { $0.detail?.size == 2 && $0.detail?.committed != nil }
        }
    }

    /// The same for the file itself, saved after its size was read and before that was kept.
    func testAFileThatChangesWhileItIsReadIsReadAgain() async throws {
        let isRead = expectation(description: "the old size was read"), goesOn = DispatchSemaphore(value: 0)
        isRead.assertForOverFulfill = false
        let details = FileDetails { path in
            let size = (try? Data(contentsOf: URL(fileURLWithPath: path)))?.count ?? 0
            isRead.fulfill()
            goesOn.wait()
            return .init(size: Int64(size), modified: .distantPast)
        }
        try write("one\n", to: "a.txt")
        _ = shown("a.txt", by: details)
        await fulfillment(of: [isRead], timeout: 5)
        try write("one\ntwo\n", to: "a.txt")
        details.changed(["a.txt"], headMoved: false, root: folder)
        goesOn.signal()
        goesOn.signal()
        try await wait(for: "the new size") { shown("a.txt", by: details)[0]?.size == 8 }
    }

    /// The old numbers stay in place until the new ones have been read, so the column does not blink with every save.
    func testTheOldNumbersStayUntilTheNewOnesAreThere() async throws {
        try write("one\n", to: "a.txt")
        let details = FileDetails()
        _ = shown("a.txt", by: details)
        try await wait(for: "the first size") { shown("a.txt", by: details)[0]?.size == 4 }
        try write("one\ntwo\n", to: "a.txt")
        details.changed(["a.txt"], headMoved: false, root: folder)
        XCTAssertNotNil(shown("a.txt", by: details)[0])
        try await wait(for: "the second size") { shown("a.txt", by: details)[0]?.size == 8 }

        details.forget(root: folder)
        XCTAssertNil(shown("a.txt", by: details)[0])
    }

    /// The whole way, through a project's refreshes: a file saved twice with the same status, rolled back, committed.
    func testAProjectsRowsFollowItsFiles() async throws {
        let before = Settings.shared.treeFileDetails
        Settings.shared.treeFileDetails = true
        defer { Settings.shared.treeFileDetails = before }
        try await git("init", "-q", "-b", "main")
        try write("one\ntwo\n", to: "a.txt")
        try write("other\n", to: "b.txt")
        try await git("add", "-A")
        try await git("commit", "-q", "-m", "First", "--date", "2024-03-05T09:04:00")
        let project = Project(url: folder)
        func detail(_ name: String) -> TreeFileDetail? { project.treeRows().first { $0.path == name }?.detail }
        func refresh() async throws {
            project.refresh()
            try await wait(for: "a refresh") { !project.isRefreshing }
        }
        try await refresh()
        project.loadTree()
        try await wait(for: "the first numbers") { detail("a.txt")?.size == 8 && detail("a.txt")?.committed != nil }

        try write("one\nTWO\n", to: "a.txt")
        try await refresh()
        let status = project.status
        XCTAssertEqual(status.changes.map(\.path), ["a.txt"])
        try write("one\nTWO, and longer\n", to: "a.txt")
        try await refresh()
        XCTAssertEqual(project.status, status, "one line changed, as before")
        try await wait(for: "the second save") { detail("a.txt")?.size == 20 }

        try await git("checkout", "-q", "--", "a.txt")
        try await refresh()
        try await wait(for: "the rollback") { detail("a.txt")?.size == 8 }

        // Committed elsewhere: the status names nothing, only HEAD is another one.
        try write("other, longer\n", to: "b.txt")
        try await git("commit", "-q", "-a", "-m", "Second")
        try await refresh()
        try await wait(for: "the commit") { detail("b.txt")?.size == 14 }
        XCTAssertNotNil(detail("a.txt")?.committed)

        Settings.shared.treeFileDetails = false
        XCTAssertNil(detail("a.txt"))
    }
}
