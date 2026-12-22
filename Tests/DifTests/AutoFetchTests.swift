import XCTest
@testable import DifKit

/// The automatic fetch (#51): which projects it fetches, and how often.
@MainActor
final class AutoFetchTests: XCTestCase {
    private var base: URL!

    override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("dif-autofetch-\(UUID().uuidString)")
            .resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        try git(base, "init", "-q", "--bare", "-b", "main", "origin.git")
        try git(base, "clone", "-q", "origin.git", "author")
        try commit("one")
        // Clones that know only the first commit.
        for name in ["listed", "broken"] { try git(base, "clone", "-q", "origin.git", name) }
        try commit("two")
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: base)
    }

    func testFetchesWhatIsDueAndSkipsWhatItCannotAsk() async throws {
        let store = AppStore(single: SingleRepository(folder: URL(fileURLWithPath: "/"), roots: [], inRepository: false))
        store.settings.autoFetchMinutes = 10
        let listed = loaded("listed"), broken = loaded("broken")
        broken.errorMessage = "not a git repository"
        store.projects = [broken, listed]

        store.autoFetcher.runDue(force: true)
        try await waitForFetches()
        XCTAssertEqual(try remoteHead("listed"), try head("author"))
        XCTAssertNotEqual(try remoteHead("broken"), try head("author"), "a project git could not read is left alone")

        // Fetched a moment ago: not again until the interval has passed.
        try commit("three")
        store.autoFetcher.runDue(force: true)
        try await waitForFetches()
        XCTAssertNotEqual(try remoteHead("listed"), try head("author"))
        XCTAssertNil(AutoFetcher.giveWay(listed), "nothing running to give way")
    }

    func testOffFetchesNothing() async throws {
        let store = AppStore(single: SingleRepository(folder: URL(fileURLWithPath: "/"), roots: [], inRepository: false))
        store.settings.autoFetchMinutes = 0
        store.projects = [loaded("listed")]
        store.autoFetcher.runDue(force: true)
        try await waitForFetches()
        XCTAssertNotEqual(try remoteHead("listed"), try head("author"))
    }

    func testTheSettingKeepsOnlyOfferedIntervals() {
        let defaults = ownDefaults()
        XCTAssertEqual(Settings(defaults: defaults).autoFetchMinutes, 10, "on by default")
        defaults.set(7, forKey: "autoFetchMinutes")
        XCTAssertEqual(Settings(defaults: defaults).autoFetchMinutes, 10)
        defaults.set(0, forKey: "autoFetchMinutes")
        XCTAssertEqual(Settings(defaults: defaults).autoFetchMinutes, 0)
    }

    private func loaded(_ name: String) -> Project {
        let project = Project(url: base.appendingPathComponent(name))
        project.hasLoaded = true
        return project
    }

    private func waitForFetches() async throws {
        for _ in 0..<500 where AutoFetcher.fetchingCount > 0 {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertEqual(AutoFetcher.fetchingCount, 0)
    }

    private func commit(_ text: String) throws {
        let author = base.appendingPathComponent("author")
        try Data("\(text)\n".utf8).write(to: author.appendingPathComponent("file.txt"))
        try git(author, "add", "-A")
        try git(author, "commit", "-q", "-m", text)
        try git(author, "push", "-q", "origin", "HEAD:main")
    }

    private func head(_ name: String) throws -> String { try output(name, "rev-parse", "HEAD") }
    private func remoteHead(_ name: String) throws -> String { try output(name, "rev-parse", "origin/main") }

    private func output(_ name: String, _ arguments: String...) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = base.appendingPathComponent(name)
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func git(_ directory: URL, _ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = directory
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }
}
