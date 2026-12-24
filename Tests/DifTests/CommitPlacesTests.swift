import XCTest
@testable import DifKit

/// Where commits are (#82): which are on no remote yet, which branches hold one, and what tells GitHub hosts a
/// repository, whose authors' pictures it then shows.
final class CommitPlacesTests: XCTestCase {
    private var base: URL!

    override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("dif-places-\(UUID().uuidString)")
            .resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        try git(base, "init", "-q", "--bare", "-b", "main", "origin.git")
        try git(base, "clone", "-q", "origin.git", "app")
        try commit("one")
        try git(app, "push", "-q", "origin", "HEAD:main")
        try git(app, "fetch", "-q")
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: base)
    }

    private var app: URL { base.appendingPathComponent("app") }

    func testUnpushedAreTheCommitsNoRemoteBranchHas() async throws {
        let pushed = try output("rev-parse", "HEAD")
        try commit("two")
        try git(app, "checkout", "-q", "-b", "feature/new")
        try commit("three")
        let two = try output("rev-parse", "main"), three = try output("rev-parse", "HEAD")
        try git(app, "checkout", "-q", "main")

        let remotes = await Git.remoteURLs(in: app)
        let unpushed = await Git.unpushedCommits(in: app, remotes: remotes)
        XCTAssertEqual(unpushed, [two, three], "on main and on a branch never pushed")
        XCTAssertFalse(unpushed.contains(pushed))
        let none = await Git.unpushedCommits(in: app, remotes: [:])
        XCTAssertEqual(none, [], "no remote: nothing stands out")

        try git(app, "push", "-q", "origin", "main")
        let after = await Git.unpushedCommits(in: app, remotes: remotes)
        XCTAssertEqual(after, [three])
    }

    func testTheBranchesThatHoldACommitLocalOnesFirst() async throws {
        let first = try output("rev-parse", "HEAD")
        try git(app, "branch", "topic")
        try commit("two")
        let second = try output("rev-parse", "HEAD")
        let holdingFirst = await Git.branches(containing: first, in: app)
        let holdingSecond = await Git.branches(containing: second, in: app)
        XCTAssertEqual(holdingFirst, ["main", "topic", "origin/main"])
        XCTAssertEqual(holdingSecond, ["main"])
        XCTAssertEqual(Git.parseBranchRefs("refs/remotes/origin/HEAD\nrefs/remotes/origin/x\nrefs/heads/y\n"), ["y", "origin/x"])
    }

    func testGitHubIsToldByTheRemotesHost() {
        XCTAssertTrue(Git.isOnGitHub(["origin": "git@github.com:me/app.git"]))
        XCTAssertTrue(Git.isOnGitHub(["upstream": "https://gitlab.com/x/y.git", "origin": "https://github.com/me/app"]))
        XCTAssertFalse(Git.isOnGitHub(["origin": "https://gitlab.com/me/app.git"]))
        XCTAssertFalse(Git.isOnGitHub(["origin": "git@git.example.com:github.com/app.git"]), "the host, not the path")
        XCTAssertFalse(Git.isOnGitHub([:]))
    }

    func testAPicturesAddressEscapesWhatAnEmailMayHold() {
        XCTAssertEqual(AuthorPictures.url(for: "41898282+github-actions[bot]@users.noreply.github.com")?.absoluteString,
                       "https://avatars.githubusercontent.com/u/e?email=41898282%2Bgithub-actions%5Bbot%5D@users.noreply.github.com&s=64")
        XCTAssertEqual(AuthorPictures.key("  Mia@Example.COM \n"), "mia@example.com")
        XCTAssertEqual(AuthorPictures.digest(Data()), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
    }

    func testTheBranchLineNamesAFewAndCountsTheRest() {
        XCTAssertEqual(CommitBranchesLine.text([]), L("On no branch", "不在任何分支上"))
        let many = (1...8).map { "b\($0)" }
        XCTAssertEqual(CommitBranchesLine.text(Array(many.prefix(2))), L("b1, b2", "b1、b2"))
        XCTAssertEqual(CommitBranchesLine.text(many), L("b1, b2, b3, b4, b5, b6 and 2 more", "b1、b2、b3、b4、b5、b6 等 8 个分支"))
    }

    private func commit(_ text: String) throws {
        try Data("\(text)\n".utf8).write(to: app.appendingPathComponent("file.txt"))
        try git(app, "add", "-A")
        try git(app, "commit", "-q", "-m", text)
    }

    private func output(_ arguments: String...) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = app
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitToEnd()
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
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }
}
