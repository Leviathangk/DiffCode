import XCTest
@testable import DifKit

/// Repositories on other computers (#13). A local shell stands in for ssh, so the whole conversation with the shell
/// "there" (requests, framed replies, input, git, files) runs here against real repositories; only the login is ssh's.
final class SSHTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default
    private let target = SSHTarget(user: "test", host: "stand-in")
    private static var savedLauncher: (@Sendable (SSHTarget) -> (executable: String, arguments: [String]))?

    override func setUp() async throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        let made = fm.temporaryDirectory.appendingPathComponent("dif-ssh-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: made, withIntermediateDirectories: true)
        // As git names it: /private/var, not /var.
        root = URL(fileURLWithPath: made.path.withCString { String(cString: realpath($0, nil)) })
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
        if let saved = Self.savedLauncher { SSH.launcher = saved }
    }

    private var remote: URL { .ssh(target, path: root.path) }

    private func write(_ path: String, _ text: String = "x\n") throws {
        let url = root.appendingPathComponent(path)
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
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

    func testTargetsAreReadAsSshTakesThem() {
        XCTAssertEqual(SSHTarget(parsing: "server"), SSHTarget(host: "server"))
        XCTAssertEqual(SSHTarget(parsing: " me@build-01.example.com "), SSHTarget(user: "me", host: "build-01.example.com"))
        XCTAssertEqual(SSHTarget(parsing: "me@server:2222"), SSHTarget(user: "me", host: "server", port: 2222))
        XCTAssertEqual(SSHTarget(parsing: "ssh://my_box:22/"), SSHTarget(host: "my_box", port: 22))
        XCTAssertNil(SSHTarget(parsing: "-oProxyCommand=x"))
        XCTAssertNil(SSHTarget(parsing: "me@-x"))
        XCTAssertNil(SSHTarget(parsing: "server:0"))
        XCTAssertNil(SSHTarget(parsing: "two words"))
        XCTAssertNil(SSHTarget(parsing: ""))
        XCTAssertEqual(SSHTarget(user: "me", host: "server", port: 2222).arguments, ["-p", "2222", "me@server"])
    }

    func testWhatTheUserTypesNamesAComputerAndAFolder() throws {
        let typed = try XCTUnwrap(SSHLocation(parsing: "me@server:/srv/app/"))
        XCTAssertEqual(typed.target, SSHTarget(user: "me", host: "server"))
        XCTAssertEqual(typed.path, "/srv/app")
        XCTAssertFalse(typed.fromHome)
        let home = try XCTUnwrap(SSHLocation(parsing: "server:~/code/app"))
        XCTAssertEqual(home.path, "code/app")
        XCTAssertEqual(home.shellWord, "\"$HOME\"/'code/app'")
        XCTAssertEqual(SSHLocation(parsing: "server:")?.shellWord, "\"$HOME\"")
        let port = try XCTUnwrap(SSHLocation(parsing: "ssh://me@server:2222/srv/app"))
        XCTAssertEqual(port.target.port, 2222)
        XCTAssertEqual(port.path, "/srv/app")
        XCTAssertEqual(SSHLocation(parsing: "ssh://server/~/app")?.label, "server:~/app")
        // A path may hold `@`.
        XCTAssertEqual(SSHLocation(parsing: "me@server:/srv/node_modules/@types")?.path, "/srv/node_modules/@types")
        XCTAssertNil(SSHLocation(parsing: "server"))
        XCTAssertNil(SSHLocation(parsing: "server:~other/app"))
    }

    func testAnAddressKeepsItsPartsAndTellsItselfApartFromALocalPath() {
        let url = URL.ssh(SSHTarget(user: "me", host: "server", port: 2222), path: "/srv/my app")
        XCTAssertTrue(url.isSSH)
        XCTAssertEqual(url.path, "/srv/my app")
        XCTAssertEqual(url.sshTarget, SSHTarget(user: "me", host: "server", port: 2222))
        XCTAssertEqual(url.appendingPathComponent("src/a b.txt").path, "/srv/my app/src/a b.txt")
        XCTAssertEqual(url.lastPathComponent, "my app")
        XCTAssertEqual(url.displayPath, "ssh://me@server:2222/srv/my app")
        XCTAssertEqual(URL.ssh(SSHTarget(host: "server"), path: "/srv/app").displayPath, "server:/srv/app")
        XCTAssertNotEqual(url.projectKey, URL(fileURLWithPath: "/srv/my app").projectKey)
        XCTAssertEqual(URL(projectKey: url.projectKey), url)
        XCTAssertEqual(URL(projectKey: "/srv/app"), URL(fileURLWithPath: "/srv/app"))
        XCTAssertEqual(url.sibling(atPath: "/srv/other").sshTarget, url.sshTarget)
        XCTAssertEqual(url.standardizedFileURL, url)
    }

    func testRepliesComeBackByteForByteWithStatusErrorsAndInput() async throws {
        let binary = try await SSH.run("printf 'a\\000b\\n\\377'", on: target)
        XCTAssertEqual(binary.status, 0)
        XCTAssertEqual(binary.output, Data([0x61, 0, 0x62, 0x0A, 0xFF]))

        let failed = try await SSH.run("echo oops >&2; exit 3", on: target)
        XCTAssertEqual(failed.status, 3)
        XCTAssertEqual(failed.errorText, "oops")
        XCTAssertTrue(failed.output.isEmpty)

        // A reply that looks like the framing is only data.
        let tricky = try await SSH.run("printf '\\n@@DC 0 5 0\\nhello'", on: target)
        XCTAssertEqual(String(decoding: tricky.output, as: UTF8.self), "\n@@DC 0 5 0\nhello")

        var input = Data((0..<200_000).map { UInt8($0 % 251) })
        input.append(contentsOf: Array("@@DC-INPUT\n".utf8))
        let echoed = try await SSH.run("cat", on: target, input: input)
        XCTAssertEqual(echoed.output, input)

        // An argument holding quotes and new lines arrives as one word.
        let word = "it's \"quoted\"\nand $HOME `x`"
        let back = try await SSH.run("printf '%s' \(SSH.quote(word))", on: target)
        XCTAssertEqual(String(decoding: back.output, as: UTF8.self), word)
    }

    func testCommandsRunSideBySideOnAFewConnections() async throws {
        let results = try await withThrowingTaskGroup(of: String.self) { group in
            for i in 0..<12 {
                group.addTask { String(decoding: try await SSH.run("sleep 0.1; echo \(i)", on: self.target).output, as: UTF8.self) }
            }
            var all: [String] = []
            for try await result in group { all.append(result.trimmingCharacters(in: .whitespacesAndNewlines)) }
            return all
        }
        XCTAssertEqual(Set(results), Set((0..<12).map(String.init)))
    }

    func testGitRunsThereAndReadsTheRepositoryThere() async throws {
        try write("a.txt", "one\n")
        try git("add", "-A")
        try git("commit", "-q", "-m", "Initial import")
        try write("a.txt", "one\ntwo\n")
        try write("new dir/b.txt", "1\n2\n3")

        let top = await Git.repositoryRoot(for: remote.appendingPathComponent("new dir"))
        XCTAssertEqual(top?.sshTarget, target)
        XCTAssertEqual(top?.path, root.path)
        let repositories = await Git.repositories(for: remote)
        XCTAssertEqual(repositories.map(\.path), [root.path])

        let gitDirectory = await Git.gitDirectory(in: remote)
        XCTAssertEqual(gitDirectory?.sshTarget, target)
        let status = try await Git.status(in: remote, gitDirectory: gitDirectory)
        let byPath = Dictionary(uniqueKeysWithValues: status.changes.map { ($0.path, $0) })
        XCTAssertEqual(byPath["a.txt"]?.additions, 1)
        XCTAssertEqual(byPath["new dir/b.txt"]?.additions, 3, "an untracked file's lines are counted there")
        XCTAssertEqual(status.branch, "main")
        XCTAssertNil(status.operation)
        XCTAssertNotEqual(HostFiles.stamp(of: remote, path: "a.txt"), "remote", "the refresh kept each file's stamp")

        do {
            _ = try await Git.run(["rev-parse", "--verify", "no-such-branch"], in: remote)
            XCTFail("a failing command fails")
        } catch let failure as Git.Failure {
            XCTAssertNotEqual(failure.status, 0)
        }

        // A file's bytes, through git and directly.
        let blob = await Git.blob(rev: "HEAD", path: "a.txt", in: remote)
        XCTAssertEqual(blob, Data("one\n".utf8))
        let worktree = await HostFiles.read(remote.appendingPathComponent("a.txt"))
        XCTAssertEqual(worktree, Data("one\ntwo\n".utf8))
    }

    func testFilesThereCanBeLookedAtAndScratchFilesMade() async throws {
        try write("dir/inner/file.txt", "hello")
        try write("dir/.hidden", "")
        try fm.createSymbolicLink(atPath: root.appendingPathComponent("dir/link").path, withDestinationPath: "inner")

        let file = remote.appendingPathComponent("dir/inner/file.txt")
        let info = await HostFiles.info(file)
        XCTAssertEqual(info?.kind, .file)
        XCTAssertEqual(info?.size, 5)
        XCTAssertEqual(info?.writable, true)
        XCTAssertGreaterThan(info?.modified ?? 0, 0)
        let link = await HostFiles.info(remote.appendingPathComponent("dir/link"))
        XCTAssertEqual(link?.kind, .link)
        let none = await HostFiles.info(remote.appendingPathComponent("nothing"))
        XCTAssertNil(none)
        let exists = await HostFiles.exists(file)
        XCTAssertTrue(exists)
        let missing = await HostFiles.read(remote.appendingPathComponent("dir"))
        XCTAssertNil(missing, "a folder is no file")
        let viaLink = await HostFiles.readRegular(remote.appendingPathComponent("dir/link/file.txt"))
        XCTAssertEqual(viaLink, Data("hello".utf8))

        let entries = await HostFiles.list(remote.appendingPathComponent("dir"))
        XCTAssertEqual(entries?.sorted { $0.name < $1.name },
                       [.init(name: ".hidden", isDirectory: false), .init(name: "inner", isDirectory: true), .init(name: "link", isDirectory: true)])
        let empty = await HostFiles.list(remote.appendingPathComponent("nothing"))
        XCTAssertNil(empty)

        let scratch = try await Scratch.make(for: remote)
        XCTAssertTrue(scratch.url.isSSH)
        let written = try await scratch.write(Data("message\n".utf8), named: "message")
        XCTAssertEqual(try Data(contentsOf: URL(fileURLWithPath: written.path)), Data("message\n".utf8))
        let copied = await scratch.copy(file, named: "copy")
        XCTAssertNotNil(copied)
        XCTAssertTrue(fm.fileExists(atPath: scratch.url.path))
        scratch.discard()
        for _ in 0..<50 where fm.fileExists(atPath: scratch.url.path) { try await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertFalse(fm.fileExists(atPath: scratch.url.path))
    }

    func testAMissingFolderOrGitSaysSo() async throws {
        let gone = URL.ssh(target, path: root.path + "/missing")
        let top = await Git.repositoryRoot(for: gone)
        XCTAssertNil(top)
        do {
            _ = try await SSH.git(["--version"], in: root.path, on: target, environment: ["PATH": "/nonexistent"])
            XCTFail("no git there")
        } catch let error as SSHError {
            XCTAssertEqual(error.kind, .remote)
        }
    }

    func testAConnectionThatCannotStartFailsWithSshsWords() async throws {
        let refused = SSHTarget(host: "refused-\(UUID().uuidString.prefix(8))")
        SSH.launcher = { _ in ("/bin/sh", ["-c", "echo 'me@host: Permission denied (publickey).' >&2; exit 255"]) }
        do {
            _ = try await SSH.run("true", on: refused)
            XCTFail("no connection")
        } catch let error as SSHError {
            XCTAssertEqual(error.kind, .authentication)
            XCTAssertTrue(error.detail.contains("Permission denied"))
        }
        // A refused login is not tried again by itself...
        SSH.launcher = { _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        do {
            _ = try await SSH.run("true", on: refused)
            XCTFail("still the earlier failure")
        } catch let error as SSHError {
            XCTAssertEqual(error.kind, .authentication)
        }
        // ...only when asked.
        SSH.retry(refused)
        let reply = try await SSH.run("echo ok", on: refused)
        XCTAssertEqual(String(decoding: reply.output, as: UTF8.self), "ok\n")
    }

    func testAConnectionThatDropsIsMadeAgain() async throws {
        let first = try await SSH.run("echo $$", on: target)
        // The shell there ends, as when the network goes away.
        _ = try? await SSH.run("kill -9 $$", on: target)
        let again = try await SSH.run("echo $$", on: target)
        XCTAssertEqual(again.status, 0)
        XCTAssertFalse(first.output.isEmpty)
        SSH.dropAllConnections()
        let afterDrop = try await SSH.run("echo fine", on: target)
        XCTAssertEqual(String(decoding: afterDrop.output, as: UTF8.self), "fine\n")
    }
}
