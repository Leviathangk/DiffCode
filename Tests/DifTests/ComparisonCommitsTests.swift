import XCTest
@testable import DifKit

/// A branch comparison's commits (#37): how many each side has that the other does not, and the Log listing one side.
final class ComparisonCommitsTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default

    override func setUp() async throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-compare-commits-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
    }

    private func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    private func commit(_ file: String, _ message: String) throws {
        try Data("\(message)\n".utf8).write(to: root.appendingPathComponent(file))
        try git("add", "-A")
        try git("commit", "-q", "-m", message)
    }

    /// main: Initial import, Add billing, Fix crash; feature (checked out) forked after the first with Add login, Polish login.
    private func forked() throws {
        try commit("a.txt", "Initial import")
        try git("branch", "feature")
        try commit("b.txt", "Add billing")
        try commit("c.txt", "Fix crash")
        try git("checkout", "-q", "feature")
        try commit("d.txt", "Add login")
        try commit("e.txt", "Polish login")
    }

    func testEachSideCountsTheCommitsTheOtherDoesNotHave() async throws {
        try forked()
        let counts = await Git.leftRightCounts("refs/heads/main", "HEAD", in: root)
        XCTAssertEqual(counts?.left, 2, "main has Add billing and Fix crash")
        XCTAssertEqual(counts?.right, 2, "feature has the two login commits")
        let none = await Git.leftRightCounts("refs/heads/nope", "HEAD", in: root)
        XCTAssertNil(none)
    }

    func testTheLogListsOneSideOfTheComparison() async throws {
        try forked()
        let ahead = LogRange(include: "HEAD", exclude: "refs/heads/main", includeTitle: "feature", excludeTitle: "main", newerSide: true)
        let behind = LogRange(include: "refs/heads/main", exclude: "HEAD", includeTitle: "main", excludeTitle: "feature", newerSide: false)
        let mine = try await Git.log(in: root, skip: 0, limit: 50, query: "", scope: ahead.revisions)
        XCTAssertEqual(mine.map(\.subject), ["Polish login", "Add login"])
        let theirs = try await Git.log(in: root, skip: 0, limit: 50, query: "", scope: behind.revisions)
        XCTAssertEqual(theirs.map(\.subject), ["Fix crash", "Add billing"])
        let searched = try await Git.log(in: root, skip: 0, limit: 50, query: "crash", scope: behind.revisions)
        XCTAssertEqual(searched.map(\.subject), ["Fix crash"])
    }
}
