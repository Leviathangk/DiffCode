import XCTest
@testable import DifKit

/// New Worktree… and Remove Worktree (#104).
final class WorktreeTests: XCTestCase {
    private var base: URL!
    private var repo: URL!

    override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("dif-worktrees-\(UUID().uuidString)")
            .resolvingSymlinksInPath()
        repo = base.appendingPathComponent("shop")
        try FileManager.default.createDirectory(at: repo, withIntermediateDirectories: true)
        try git(repo, "init", "-q", "-b", "main")
        try Data("one\n".utf8).write(to: repo.appendingPathComponent("a.txt"))
        try git(repo, "add", "-A")
        try git(repo, "commit", "-q", "-m", "Start")
        try git(repo, "branch", "existing")
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: base)
    }

    private func git(_ directory: URL, _ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = directory
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    private func branches() async -> [String] {
        await Git.worktrees(in: repo).dropFirst().compactMap { $0.branch?.replacingOccurrences(of: "refs/heads/", with: "") }
    }

    /// A new name makes the branch there; a branch already there is checked out as it is.
    func testNewWorktreesOfANewAndAnExistingBranch() async throws {
        let fresh = base.appendingPathComponent("feature-cart").path
        try await Git.addWorktree(at: fresh, branch: "feature/cart", create: true, in: repo)
        let other = base.appendingPathComponent("existing").path
        try await Git.addWorktree(at: other, branch: "existing", create: false, in: repo)
        let names = await branches()
        XCTAssertEqual(Set(names), ["feature/cart", "existing"])
        XCTAssertTrue(FileManager.default.fileExists(atPath: fresh + "/a.txt"))
        // Git checks a branch out in one worktree only, and says so.
        do {
            try await Git.addWorktree(at: base.appendingPathComponent("again").path, branch: "existing", create: false, in: repo)
            XCTFail("a branch checked out twice")
        } catch {
            XCTAssertFalse(((error as? Git.Failure)?.message ?? "").isEmpty)
        }
    }

    /// A clean worktree goes at once; one with changes only when forced. The branch stays either way.
    func testRemovingAWorktreeKeepsItsBranch() async throws {
        let path = base.appendingPathComponent("existing").path
        try await Git.addWorktree(at: path, branch: "existing", create: false, in: repo)
        try Data("new\n".utf8).write(to: URL(fileURLWithPath: path).appendingPathComponent("b.txt"))
        do {
            try await Git.removeWorktree(at: path, force: false, in: repo)
            XCTFail("removed with changes")
        } catch {}
        XCTAssertTrue(FileManager.default.fileExists(atPath: path))
        try await Git.removeWorktree(at: path, force: true, in: repo)
        XCTAssertFalse(FileManager.default.fileExists(atPath: path))
        let names = await branches()
        XCTAssertEqual(names, [])
        let refs = try await Git.refs(in: repo).filter { $0.kind == .local }.map(\.shortName)
        XCTAssertTrue(refs.contains("existing"))
    }

    /// The folder suggested: beside the repository, after the branch; and the folders git cannot take.
    func testTheFolderForANewWorktree() throws {
        XCTAssertEqual(AppStore.worktreeFolder(for: "feature/cart", beside: base), base.appendingPathComponent("feature-cart").path)
        XCTAssertEqual(AppStore.worktreeFolder(for: " ", beside: base), "")
        XCTAssertNil(AppStore.worktreeFolderProblem(base.appendingPathComponent("not-there/yet").path))
        let empty = base.appendingPathComponent("empty")
        try FileManager.default.createDirectory(at: empty, withIntermediateDirectories: true)
        XCTAssertNil(AppStore.worktreeFolderProblem(empty.path))
        XCTAssertNotNil(AppStore.worktreeFolderProblem(repo.path), "a folder with files")
        XCTAssertNotNil(AppStore.worktreeFolderProblem(repo.appendingPathComponent("a.txt").path), "a file")
        XCTAssertNotNil(AppStore.worktreeFolderProblem("relative/path"))
        XCTAssertNotNil(AppStore.worktreeFolderProblem(""))
    }
}
