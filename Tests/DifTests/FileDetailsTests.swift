import XCTest
@testable import DifKit

/// The details column's numbers: what is written beside a file's name, and that reading them never touches the disk on
/// the caller's thread.
final class FileDetailsTests: XCTestCase {
    private func temporaryFolder() throws -> URL {
        let folder = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("DifDetails-" + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return folder
    }

    /// Sizes and dates as the column writes them.
    func testSizesAndDatesAreWrittenCompactly() {
        XCTAssertEqual(FileDetails.sizeText(0), "0 B")
        XCTAssertEqual(FileDetails.sizeText(820), "820 B")
        XCTAssertEqual(FileDetails.sizeText(13_540), "13.2 KB")
        XCTAssertEqual(FileDetails.sizeText(7 * 1024 * 1024), "7.0 MB")
        XCTAssertEqual(FileDetails.sizeText(250 * 1024 * 1024), "250 MB")
        let date = Date(timeIntervalSince1970: 1_729_676_040)
        let text = FileDetails.dateText(date)
        XCTAssertTrue(text.contains("/"), text)
        XCTAssertEqual(text, FileDetails.dateText(date))
    }

    /// A file's numbers are not known until they have been asked for, and asking does not read them on this thread:
    /// `knownFacts` is nil, `request` fills it in on a background task, and the window is woken once it is done.
    func testFactsArriveFromTheBackgroundAndAreKept() async throws {
        let folder = try temporaryFolder()
        let file = folder.appendingPathComponent("HELP.md")
        try "# help\n".write(to: file, atomically: true, encoding: .utf8)
        let details = FileDetails()
        XCTAssertNil(details.knownFacts(atPath: file.path), "nothing is read before it is asked for")

        let arrived = expectation(description: "the numbers arrived")
        let before = details.readVersion
        await MainActor.run { FileDetails.onArrive = { arrived.fulfill() } }
        details.request(paths: [file.path], root: folder)
        await fulfillment(of: [arrived], timeout: 10)
        await MainActor.run { FileDetails.onArrive = nil }

        XCTAssertGreaterThan(details.readVersion, before)
        let facts = try XCTUnwrap(details.knownFacts(atPath: file.path))
        XCTAssertEqual(facts.size, 7)
    }

    /// A write makes the numbers stale: the cache is dropped until the next ask reads them again.
    func testAWriteDropsTheNumbersSoTheNextLookReadsThemAgain() async throws {
        let folder = try temporaryFolder()
        let file = folder.appendingPathComponent("a.txt")
        try "one\n".write(to: file, atomically: true, encoding: .utf8)
        let details = FileDetails()
        let arrived = expectation(description: "arrived")
        await MainActor.run { FileDetails.onArrive = { arrived.fulfill() } }
        details.request(paths: [file.path], root: folder)
        await fulfillment(of: [arrived], timeout: 10)
        await MainActor.run { FileDetails.onArrive = nil }
        XCTAssertEqual(try XCTUnwrap(details.knownFacts(atPath: file.path)).size, 4)

        try "one\ntwo\n".write(to: file, atomically: true, encoding: .utf8)
        details.invalidate(atPath: file.path)
        XCTAssertNil(details.knownFacts(atPath: file.path), "dropped, so the next draw asks again")

        let again = expectation(description: "arrived again")
        await MainActor.run { FileDetails.onArrive = { again.fulfill() } }
        details.request(paths: [file.path], root: folder)
        await fulfillment(of: [again], timeout: 10)
        await MainActor.run { FileDetails.onArrive = nil }
        XCTAssertEqual(try XCTUnwrap(details.knownFacts(atPath: file.path)).size, 8)
    }

    /// A commit makes the commit times stale: they are dropped, and asked for again.
    func testACommitDropsTheCommitTimes() async throws {
        let folder = try temporaryFolder()
        try "x\n".write(to: folder.appendingPathComponent("a.txt"), atomically: true, encoding: .utf8)
        _ = try await Git.run(["init", "-q"], in: folder)
        _ = try await Git.run(["add", "-A"], in: folder)
        _ = try await Git.run(["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "-m", "first"], in: folder)

        let details = FileDetails()
        let arrived = expectation(description: "arrived")
        await MainActor.run { FileDetails.onArrive = { arrived.fulfill() } }
        details.request(paths: [], root: folder)
        await fulfillment(of: [arrived], timeout: 20)
        await MainActor.run { FileDetails.onArrive = nil }
        XCTAssertNotNil(details.commitDates(root: folder))

        details.forgetCommits(root: folder)
        XCTAssertNil(details.commitDates(root: folder))
    }
}
