import XCTest
@testable import DifKit

/// Managing remotes (#41): reading them with their URLs, the names git takes, and adding, renaming, pointing
/// elsewhere and removing one with everything undo needs to put it back, here and over ssh (a local shell stands in).
final class RemoteConfigTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default
    private let target = SSHTarget(user: "test", host: "stand-in")
    private static var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))?

    override func setUp() async throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        let made = fm.temporaryDirectory.appendingPathComponent("dif-remote-config-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: made, withIntermediateDirectories: true)
        root = URL(fileURLWithPath: made.path.withCString { String(cString: realpath($0, nil)) })
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
        try Data("one\n".utf8).write(to: root.appendingPathComponent("a.txt"))
        try git("add", "a.txt")
        try git("commit", "-q", "-m", "First")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
        if let saved = Self.savedLauncher { SSH.launcher = saved }
    }

    @discardableResult
    private func git(_ arguments: String...) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        let out = Pipe()
        process.standardOutput = out
        process.standardError = FileHandle.nullDevice
        try process.run()
        let data = out.fileHandleForReading.readDataToEndOfFile()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func config(_ key: String) -> String? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["config", "--get-all", key]
        process.currentDirectoryURL = root
        let out = Pipe()
        process.standardOutput = out
        process.standardError = FileHandle.nullDevice
        try? process.run()
        let data = out.fileHandleForReading.readDataToEndOfFile()
        process.waitToEnd()
        guard process.terminationStatus == 0 else { return nil }
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .newlines)
    }

    // MARK: Reading

    func testRemotesAreReadWithTheirURLsOriginFirst() {
        let config = [
            "remote.gitlab.url\nhttps://gitlab.com/me/app.git",
            "remote.gitlab.fetch\n+refs/heads/*:refs/remotes/gitlab/*",
            "remote.origin.url\ngit@github.com:me/app.git",
            "remote.origin.pushurl\ngit@github.com:me/app.git",
            "remote.my.mirror.url\nhttps://example.com/one.git",
            "remote.my.mirror.pushurl\nssh://example.com/two.git",
            "remote.pushdefault\norigin",
        ].joined(separator: "\0") + "\0"
        let remotes = Git.parseRemotes(names: ["gitlab", "my.mirror", "origin", "bare"], config: config)
        XCTAssertEqual(remotes, [
            GitRemote(name: "origin", url: "git@github.com:me/app.git", pushURL: nil),
            GitRemote(name: "gitlab", url: "https://gitlab.com/me/app.git", pushURL: nil),
            GitRemote(name: "my.mirror", url: "https://example.com/one.git", pushURL: "ssh://example.com/two.git"),
            GitRemote(name: "bare", url: "", pushURL: nil),
        ])
    }

    func testConfigKeysKeepTheDotsAndCaseOfTheirSubsection() {
        XCTAssertEqual(Git.ConfigKey("remote.My.Mirror.URL"), Git.ConfigKey(section: "remote", subsection: "My.Mirror", variable: "url"))
        XCTAssertEqual(Git.ConfigKey("Remote.pushDefault"), Git.ConfigKey(section: "remote", subsection: nil, variable: "pushdefault"))
        XCTAssertNil(Git.ConfigKey("nodots"))
        let entries = Git.configEntries("a.b\nvalue\0c.d\0e.f\n\0")
        XCTAssertEqual(entries.map(\.key), ["a.b", "c.d", "e.f"])
        XCTAssertEqual(entries.map(\.value), ["value", nil, ""])
    }

    func testNamesGitRefusesAreToldApart() {
        XCTAssertNil(Git.remoteNameProblem("gitlab", taken: ["origin"]))
        XCTAssertNil(Git.remoteNameProblem("team/mirror", taken: []))
        XCTAssertNil(Git.remoteNameProblem("my.remote", taken: []))
        XCTAssertNotNil(Git.remoteNameProblem("", taken: []))
        XCTAssertNotNil(Git.remoteNameProblem("origin", taken: ["origin"]))
        for bad in ["my remote", "a..b", "-f", "a:b", "x~1", "a^", "q?", "s*", "b[1", "back\\slash", "x@{1}", "/lead", "trail/",
                    "dou//ble", ".hidden", "a/.b", "end.", "x.lock", "a/b.lock/c", "tab\there"] {
            XCTAssertNotNil(Git.remoteNameProblem(bad, taken: []), bad)
        }
        XCTAssertNotNil(Git.remoteURLProblem(""))
        XCTAssertNotNil(Git.remoteURLProblem("https://a\nb"))
        XCTAssertNil(Git.remoteURLProblem("../other"))
    }

    func testWhatRemovingTakesAwayIsReadFromTheConfigAndRefs() {
        let remoteConfig = ["remote.origin.url\nu1", "remote.gitlab.url\nu2", "remote.gitlab.fetch\nf2", "remote.gitlab.mirror",
                            "remote.pushdefault\ngitlab"].joined(separator: "\0") + "\0"
        let branchConfig = ["branch.main.remote\ngitlab", "branch.main.merge\nrefs/heads/main", "branch.feature.x.remote\norigin",
                            "branch.feature.x.merge\nrefs/heads/x", "branch.feature.x.pushremote\ngitlab"].joined(separator: "\0") + "\0"
        let refs = "1111\0refs/remotes/gitlab/main\0\n1111\0refs/remotes/gitlab/HEAD\0refs/remotes/gitlab/main\n"
        let removed = Git.removedRemote("gitlab", remoteConfig: remoteConfig, branchConfig: branchConfig, refs: refs)
        XCTAssertEqual(removed.settings, [.init(key: "remote.gitlab.url", value: "u2"), .init(key: "remote.gitlab.fetch", value: "f2"),
                                          .init(key: "remote.gitlab.mirror", value: nil)])
        XCTAssertTrue(removed.wasPushDefault)
        XCTAssertEqual(removed.refs, [.init(name: "refs/remotes/gitlab/main", target: "1111"),
                                      .init(name: "refs/remotes/gitlab/HEAD", target: "refs/remotes/gitlab/main", isSymbolic: true)])
        XCTAssertEqual(removed.tracking, [.init(branch: "main", merge: "refs/heads/main", tracked: true, pushedTo: false),
                                          .init(branch: "feature.x", merge: nil, tracked: false, pushedTo: true)])
    }

    // MARK: Changing

    func testRemotesAreAddedRenamedPointedElsewhereAndRemovedHere() async throws {
        try await addRenameRepointRemoveAndRestore(in: root)
    }

    func testTheSameWorksOverSSH() async throws {
        try await addRenameRepointRemoveAndRestore(in: .ssh(target, path: root.path))
    }

    private func addRenameRepointRemoveAndRestore(in dir: URL) async throws {
        try await Git.addRemote("origin", url: "https://example.com/app.git", in: dir)
        try await Git.addRemote("work.mirror", url: "git@example.com:team/app.git", in: dir)
        var remotes = try await Git.remoteList(in: dir)
        XCTAssertEqual(remotes.map(\.name), ["origin", "work.mirror"])
        XCTAssertEqual(remotes.last?.url, "git@example.com:team/app.git")

        // What a fetch from it would have left: its branches, its HEAD, and a branch tracking it.
        let head = try git("rev-parse", "HEAD")
        try git("update-ref", "refs/remotes/work.mirror/main", head)
        try git("update-ref", "refs/remotes/work.mirror/topic/one", head)
        try git("symbolic-ref", "refs/remotes/work.mirror/HEAD", "refs/remotes/work.mirror/main")
        try git("config", "branch.main.remote", "work.mirror")
        try git("config", "branch.main.merge", "refs/heads/main")
        try git("config", "remote.pushDefault", "work.mirror")

        try await Git.renameRemote("work.mirror", to: "mirror", in: dir)
        XCTAssertEqual(try git("rev-parse", "--abbrev-ref", "main@{upstream}"), "mirror/main")
        try await Git.setRemoteURL("mirror", url: "ssh://example.com/elsewhere.git", in: dir)
        remotes = try await Git.remoteList(in: dir)
        XCTAssertEqual(remotes.last, GitRemote(name: "mirror", url: "ssh://example.com/elsewhere.git", pushURL: nil))

        let removed = try await Git.removeRemote("mirror", in: dir)
        remotes = try await Git.remoteList(in: dir)
        XCTAssertEqual(remotes.map(\.name), ["origin"])
        XCTAssertEqual(try git("for-each-ref", "refs/remotes/mirror"), "")
        XCTAssertNil(config("branch.main.remote"))
        XCTAssertNil(config("remote.pushDefault"))
        XCTAssertEqual(removed.refs.count, 3)

        try await Git.restoreRemote(removed, in: dir)
        remotes = try await Git.remoteList(in: dir)
        XCTAssertEqual(remotes.map(\.name), ["origin", "mirror"])
        XCTAssertEqual(config("remote.mirror.url"), "ssh://example.com/elsewhere.git")
        XCTAssertEqual(config("remote.mirror.fetch"), "+refs/heads/*:refs/remotes/mirror/*")
        XCTAssertEqual(try git("rev-parse", "refs/remotes/mirror/topic/one"), head)
        XCTAssertEqual(try git("symbolic-ref", "refs/remotes/mirror/HEAD"), "refs/remotes/mirror/main")
        XCTAssertEqual(try git("rev-parse", "--abbrev-ref", "main@{upstream}"), "mirror/main")
        XCTAssertEqual(config("remote.pushDefault"), "mirror")

        // Undo again, with the name taken meanwhile, says so and changes nothing.
        do {
            try await Git.restoreRemote(removed, in: dir)
            XCTFail("restored over a remote of the same name")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("mirror"), error.localizedDescription)
        }
        XCTAssertEqual(config("remote.mirror.url"), "ssh://example.com/elsewhere.git")
    }

    func testGitsRefusalComesBackInItsOwnWords() async throws {
        try await Git.addRemote("origin", url: "https://example.com/app.git", in: root)
        do {
            try await Git.addRemote("origin", url: "https://example.com/other.git", in: root)
            XCTFail("added a second origin")
        } catch let failure as Git.Failure {
            XCTAssertTrue(failure.message.contains("origin"), failure.message)
        }
        do {
            try await Git.renameRemote("nothing", to: "else", in: root)
            XCTFail("renamed a remote that is not there")
        } catch let failure as Git.Failure {
            XCTAssertFalse(failure.message.isEmpty)
        }
    }

    func testARemoteWithoutAURLGetsOne() async throws {
        try git("config", "remote.bare.fetch", "+refs/heads/*:refs/remotes/bare/*")
        try await Git.setRemoteURL("bare", url: "https://example.com/bare.git", in: root)
        XCTAssertEqual(config("remote.bare.url"), "https://example.com/bare.git")
    }
}
