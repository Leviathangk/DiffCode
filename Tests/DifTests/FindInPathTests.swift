import XCTest
@testable import DifKit

/// Find in Files (⌘⇧F) opened again in another project searches that project: the results left from the last one
/// would switch back to it when opened. Against two real repositories.
final class FindInPathTests: XCTestCase {
    private var base: URL!
    private let fm = FileManager.default

    override func setUpWithError() throws {
        base = fm.temporaryDirectory.appendingPathComponent("dif-find-tests-\(UUID().uuidString)")
        for name in ["alpha", "beta"] {
            let root = base.appendingPathComponent(name)
            try fm.createDirectory(at: root, withIntermediateDirectories: true)
            for args in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                         ["config", "commit.gpgsign", "false"]] { try git(args, in: root) }
            try Data("val widgetCount = 3 // \(name)\n".utf8).write(to: root.appendingPathComponent("\(name).kt"))
            try git(["add", "-A"], in: root)
            try git(["commit", "-q", "-m", "first"], in: root)
        }
    }

    override func tearDownWithError() throws {
        try? fm.removeItem(at: base)
    }

    private func git(_ arguments: [String], in root: URL) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0)
    }

    @MainActor private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<200 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTFail("timed out", file: file, line: line)
    }

    @MainActor func testOpeningTheSearchInAnotherProjectSearchesThatProject() async throws {
        let store = AppStore(single: SingleRepository(folder: base, roots: [], inRepository: false))
        let alpha = Project(url: base.appendingPathComponent("alpha"))
        let beta = Project(url: base.appendingPathComponent("beta"))
        store.addInstalled(alpha)
        store.addInstalled(beta)
        defer { alpha.stopWatching(); beta.stopWatching() }
        let finder = store.finder
        func found() -> [String] { finder.hits.map(\.path) }

        store.select(alpha)
        finder.query = "widgetCount"
        finder.search()
        try await waitUntil { !finder.isSearching }
        XCTAssertEqual(found(), ["alpha.kt"])

        // Opened again in the same project: the results stay as they are.
        finder.prepare(seed: nil)
        XCTAssertFalse(finder.isSearching)
        XCTAssertEqual(found(), ["alpha.kt"])

        // Opened again in another project with the same words: that project's results.
        store.select(beta)
        finder.prepare(seed: nil)
        try await waitUntil { !finder.isSearching }
        XCTAssertEqual(found(), ["beta.kt"])
        XCTAssertEqual(finder.hits.first?.projectID, beta.id)

        // Every project: results from both, kept when the project on screen changes.
        finder.allProjects = true
        finder.search()
        try await waitUntil { !finder.isSearching }
        XCTAssertEqual(Set(found()), ["alpha.kt", "beta.kt"])
        store.select(alpha)
        finder.prepare(seed: nil)
        XCTAssertFalse(finder.isSearching)
        XCTAssertEqual(Set(found()), ["alpha.kt", "beta.kt"])
    }
}
