import XCTest
@testable import DifKit

/// The details column's numbers: how they are written, that they are read off the main thread, and that what is shown
/// follows the disk — a file that is gone is not asked for over and over, and a file written again is read again.
final class FileDetailsTests: XCTestCase {
    private func temporaryFolder() throws -> URL {
        let folder = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("DifDetails-" + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return folder
    }

    private func write(_ text: String, to folder: URL, named name: String) throws -> String {
        let file = folder.appendingPathComponent(name)
        try text.write(to: file, atomically: true, encoding: .utf8)
        return file.path
    }

    /// Waits until the details for `root` have arrived at least `count` times, or gives up.
    @MainActor
    private func waitForArrivals(_ count: Int, root: URL, details: FileDetails, timeout: TimeInterval = 10) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        let arrived = expectation(description: "details arrived")
        arrived.assertForOverFulfill = false
        var seen = details.readVersion(root: root)
        FileDetails.onArrive = { arrivedRoot in
            guard arrivedRoot == root else { return }
            seen += 1
            if seen >= count { arrived.fulfill() }
        }
        defer { FileDetails.onArrive = nil }
        let result = await XCTWaiter().fulfillment(of: [arrived], timeout: max(0.1, deadline.timeIntervalSinceNow))
        return result == .completed
    }

    /// Sizes and dates as the column writes them, both platforms alike.
    func testSizesAndDatesAreWrittenCompactly() {
        XCTAssertEqual(FileDetails.sizeText(0), "0 B")
        XCTAssertEqual(FileDetails.sizeText(820), "820 B")
        XCTAssertEqual(FileDetails.sizeText(13_540), "13.2 KB")
        XCTAssertEqual(FileDetails.sizeText(7 * 1024 * 1024), "7.0 MB")
        XCTAssertEqual(FileDetails.sizeText(250 * 1024 * 1024), "250 MB")
        // "2024/10/23 15:14": zero-padded, so it sorts and matches the Windows and Linux builds.
        let text = FileDetails.dateText(Date(timeIntervalSince1970: 1_729_676_040))
        XCTAssertEqual(text.count, 16, text)
        let marks = Array(text)
        XCTAssertEqual(marks[4], "/"); XCTAssertEqual(marks[7], "/"); XCTAssertEqual(marks[10], " "); XCTAssertEqual(marks[13], ":")
        XCTAssertEqual(text, FileDetails.dateText(Date(timeIntervalSince1970: 1_729_676_040)))
    }

    /// A file's numbers are not known until they have been asked for, and asking reads them off the main thread.
    @MainActor
    func testFactsArriveFromTheBackgroundAndAreKept() async throws {
        let folder = try temporaryFolder()
        let path = try write("# help\n", to: folder, named: "HELP.md")
        let details = FileDetails()
        XCTAssertNil(details.knownFacts(atPath: path), "nothing is read before it is asked for")

        details.request(paths: [path], root: folder)
        _ = await waitForArrivals(1, root: folder, details: details)
        XCTAssertEqual(details.knownFacts(atPath: path)?.size, 7)
    }

    /// **A file that cannot be read is asked for once.** A file deleted in the work tree is still listed by the tree,
    /// and asking again on every draw would keep the background task busy forever.
    @MainActor
    func testAFileThatCannotBeReadIsAskedForOnce() async throws {
        let folder = try temporaryFolder()
        let path = folder.appendingPathComponent("gone.txt").path
        let details = FileDetails()
        details.request(paths: [path], root: folder)
        _ = await waitForArrivals(1, root: folder, details: details)
        XCTAssertTrue(details.isUnreadable(path), "the failure itself is remembered")
        XCTAssertNil(details.knownFacts(atPath: path))

        let version = details.readVersion(root: folder)
        details.request(paths: [path], root: folder)
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(details.readVersion(root: folder), version, "not asked for again")

        // Back on disk, and invalidated by a status change: read again, and no longer remembered as unreadable.
        try "# back\n".write(to: URL(fileURLWithPath: path), atomically: true, encoding: .utf8)
        details.invalidate(paths: [path], root: folder)
        XCTAssertFalse(details.isUnreadable(path))
        details.request(paths: [path], root: folder)
        _ = await waitForArrivals(version + 1, root: folder, details: details)
        XCTAssertEqual(details.knownFacts(atPath: path)?.size, 7)
    }

    /// **A file saved a second time shows the new size.** The status a save produces can equal the one before it, so the
    /// numbers cannot depend on a status changing: every status that names the file drops what was read.
    @MainActor
    func testASecondSaveIsReadAgain() async throws {
        let folder = try temporaryFolder()
        let path = try write("one\n", to: folder, named: "a.txt")
        let details = FileDetails()
        details.request(paths: [path], root: folder)
        _ = await waitForArrivals(1, root: folder, details: details)
        XCTAssertEqual(details.knownFacts(atPath: path)?.size, 4)

        var version = details.readVersion(root: folder)
        try write("one\ntwo\n", to: folder, named: "a.txt")
        details.invalidate(paths: [path], root: folder)
        XCTAssertNil(details.knownFacts(atPath: path), "dropped, so the next draw reads it")
        details.request(paths: [path], root: folder)
        _ = await waitForArrivals(version + 1, root: folder, details: details)
        XCTAssertEqual(details.knownFacts(atPath: path)?.size, 8)

        // A third write, again with the very same status: still read again.
        version = details.readVersion(root: folder)
        try write("one\ntwo\nthree\n", to: folder, named: "a.txt")
        details.invalidate(paths: [path], root: folder)
        details.request(paths: [path], root: folder)
        _ = await waitForArrivals(version + 1, root: folder, details: details)
        XCTAssertEqual(details.knownFacts(atPath: path)?.size, 14)
    }

    /// A rollback takes the file out of the status, so the list after it alone would never drop the old numbers: the
    /// paths of the list before are dropped too. This is that path dropping, and the read that follows.
    @MainActor
    func testAPathThatLeftTheStatusIsDroppedToo() async throws {
        let folder = try temporaryFolder()
        let path = try write("a\n", to: folder, named: "rolled-back.txt")
        let details = FileDetails()
        details.request(paths: [path], root: folder)
        _ = await waitForArrivals(1, root: folder, details: details)
        XCTAssertEqual(details.knownFacts(atPath: path)?.size, 2)

        // As `Project.status` does: the union of the paths before and after, not the new list alone.
        try write("a\nrestored, longer\n", to: folder, named: "rolled-back.txt")
        let before = ["rolled-back.txt"], after: [String] = []
        let touched = Set(before).union(after).map { folder.appendingPathComponent($0).path }
        details.invalidate(paths: touched, root: folder)
        details.request(paths: touched, root: folder)
        _ = await waitForArrivals(2, root: folder, details: details)
        XCTAssertEqual(details.knownFacts(atPath: path)?.size, 19)
    }

    /// A commit drops the commit times; a checkout drops every size and write time.
    @MainActor
    func testACommitDropsTheCommitTimesAndACheckoutDropsTheFacts() async throws {
        let folder = try temporaryFolder()
        let path = try write("x\n", to: folder, named: "a.txt")
        _ = try await Git.run(["init", "-q"], in: folder)
        _ = try await Git.run(["add", "-A"], in: folder)
        _ = try await Git.run(["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "-m", "first"], in: folder)

        let details = FileDetails()
        details.request(paths: [path], root: folder)
        _ = await waitForArrivals(1, root: folder, details: details)
        XCTAssertNotNil(details.commitDates(root: folder))

        details.forgetCommits(root: folder)
        XCTAssertNil(details.commitDates(root: folder))

        details.invalidateAll(root: folder)
        XCTAssertNil(details.knownFacts(atPath: path))
    }

    /// A read that started before an invalidation is thrown away rather than stored: the answer is about a file that has
    /// since been written.
    @MainActor
    func testAReadFromBeforeAnInvalidationIsNotStored() async throws {
        let folder = try temporaryFolder()
        let path = try write("before\n", to: folder, named: "a.txt")
        let details = FileDetails()
        // The invalidation lands before the read finishes, since it is taken while the task is in flight.
        details.request(paths: [path], root: folder)
        details.invalidate(paths: [path], root: folder)
        try await Task.sleep(nanoseconds: 400_000_000)
        XCTAssertNil(details.knownFacts(atPath: path), "the stale answer was dropped")
    }
}
