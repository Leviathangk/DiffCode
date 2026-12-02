import XCTest
@testable import DifKit

/// Git and its hooks get the PATH of the user's login shell (#25): opened from the Dock or Finder, the app itself
/// has only launchd's bare `/usr/bin:/bin:/usr/sbin:/sbin`.
final class ShellPathTests: XCTestCase {
    private let fm = FileManager.default
    private var home: URL!

    override func setUp() async throws {
        home = fm.temporaryDirectory.appendingPathComponent("dif-shell-path-\(UUID().uuidString)")
        try fm.createDirectory(at: home, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        ShellPath.set(nil)
        try? fm.removeItem(at: home)
    }

    /// What launchd hands an app opened from the Dock, with the test's own home holding zsh's startup files.
    private var launchdEnvironment: [String: String] {
        ["HOME": home.path, "ZDOTDIR": home.path, "USER": NSUserName(), "SHELL": "/bin/zsh", "PATH": "/usr/bin:/bin:/usr/sbin:/sbin"]
    }

    private func write(_ name: String, _ text: String, executable: Bool = false, in folder: URL? = nil) throws {
        let file = (folder ?? home).appendingPathComponent(name)
        try fm.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: file)
        if executable { try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path) }
    }

    func testThePathIsTakenFromBetweenTheMarkers() {
        let output = "Good morning!\n\(ShellPath.begin)\n/opt/homebrew/bin:/usr/bin\n\(ShellPath.end)\n"
        XCTAssertEqual(ShellPath.parse(output), "/opt/homebrew/bin:/usr/bin")
        XCTAssertNil(ShellPath.parse("no markers"))
        XCTAssertNil(ShellPath.parse("\(ShellPath.begin)\n\n\(ShellPath.end)\n"), "an empty PATH")
        XCTAssertNil(ShellPath.parse("\(ShellPath.begin)\n/usr/bin"), "cut off before the end marker")
    }

    func testMergingKeepsTheFirstOrderAndEachFolderOnce() {
        XCTAssertEqual(ShellPath.merge("/a:/usr/bin::/b", "/usr/bin:/bin:/a"), "/a:/usr/bin:/b:/bin")
    }

    func testTheCommandIsFoundPastGitsOwnOptions() {
        XCTAssertEqual(Git.subcommand(["--literal-pathspecs", "commit", "--quiet"]), "commit")
        XCTAssertEqual(Git.subcommand(["-c", "core.hooksPath=x", "-C", "/tmp", "push", "origin"]), "push")
        XCTAssertEqual(Git.subcommand(["status", "--porcelain"]), "status")
        XCTAssertNil(Git.subcommand(["--version"]))
        XCTAssertTrue(Git.hookCommands.isSuperset(of: ["commit", "push", "merge", "rebase", "checkout"]))
        XCTAssertFalse(Git.hookCommands.contains("status"))
    }

    /// A terminal's shell is both a login shell (it reads `.zprofile`) and an interactive one (`.zshrc`).
    func testBothOfTheLoginShellsStartupFilesAreRead() throws {
        try write(".zprofile", "export PATH=\"/login-tools:$PATH\"\n")
        try write(".zshrc", "echo 'Good morning'\nexport PATH=\"/interactive-tools:$PATH\"\n")
        let path = try XCTUnwrap(ShellPath.read(shell: "/bin/zsh", environment: launchdEnvironment))
        let folders = path.split(separator: ":").map(String.init)
        XCTAssertEqual(folders.first, "/interactive-tools")
        XCTAssertTrue(folders.contains("/login-tools"))
        XCTAssertTrue(folders.contains("/usr/bin"))
        XCTAssertFalse(path.contains("Good morning"))
    }

    /// An update prompt in a startup file reads end of file and the shell carries on.
    func testAStartupFileThatAsksSomethingGetsNoAnswer() throws {
        try write(".zshrc", "read -q 'answer?Update now? [y/N] '\nexport PATH=\"/after-the-prompt:$PATH\"\n")
        let path = try XCTUnwrap(ShellPath.read(shell: "/bin/zsh", environment: launchdEnvironment, timeout: 5))
        XCTAssertTrue(path.hasPrefix("/after-the-prompt:"))
    }

    /// Read once at launch; a hook that starts meanwhile waits for it.
    func testTheLaunchReadIsWaitedForAndHappensOnce() throws {
        try write(".zshrc", "sleep 0.3\nexport PATH=\"/first-read:$PATH\"\n")
        ShellPath.readInBackground(shell: "/bin/zsh", environment: launchdEnvironment)
        XCTAssertNil(ShellPath.value(), "not waiting: still being read")
        let path = try XCTUnwrap(ShellPath.value(waitingUpTo: 5))
        XCTAssertTrue(path.hasPrefix("/first-read:"))
        try write(".zshrc", "export PATH=\"/second-read:$PATH\"\n")
        ShellPath.readInBackground(shell: "/bin/zsh", environment: launchdEnvironment)
        XCTAssertEqual(ShellPath.value(), path, "read only once")
    }

    func testAShellThatHangsIsGivenUpOn() throws {
        try write(".zshrc", "sleep 4\n")
        let start = Date()
        XCTAssertNil(ShellPath.read(shell: "/bin/zsh", environment: launchdEnvironment, timeout: 0.5))
        XCTAssertLessThan(Date().timeIntervalSince(start), 2.5)
    }

    func testToolsGetTheLoginShellsPathInFront() {
        ShellPath.set("/login-tools:/usr/bin")
        let folders = (AppEnvironment.toolEnvironment()["PATH"] ?? "").split(separator: ":").map(String.init)
        XCTAssertEqual(folders.first, "/login-tools")
        XCTAssertEqual(folders.filter { $0 == "/usr/bin" }.count, 1)
        ShellPath.set(nil)
        // Not read (yet): the app's own PATH, with Homebrew's folders where they exist.
        let fallback = AppEnvironment.toolEnvironment()["PATH"] ?? ""
        XCTAssertFalse(fallback.contains("/login-tools"))
        for folder in AppEnvironment.homebrewFolders where fm.fileExists(atPath: folder) {
            XCTAssertTrue(fallback.split(separator: ":").contains(Substring(folder)), folder)
        }
    }

    /// The failed commit of #25: a pre-commit hook calls a tool that only the login shell's PATH has.
    func testAHookFindsTheToolsOnTheLoginShellsPath() async throws {
        let tools = home.appendingPathComponent("tools")
        try write("lint-probe", "#!/bin/sh\nexit 0\n", executable: true, in: tools)
        let repo = home.appendingPathComponent("repo")
        try fm.createDirectory(at: repo, withIntermediateDirectories: true)
        // No settings of the machine's: a global core.hooksPath would skip the hook, a signing key would ask for it.
        let isolated = ["GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"]
        for args in [["init", "-q", "-b", "main"], ["config", "user.name", "Dif Tests"], ["config", "user.email", "tests@example.invalid"]] {
            _ = try await Git.run(args, in: repo, environment: isolated)
        }
        try write("pre-commit", "#!/bin/sh\nexec lint-probe\n", executable: true, in: repo.appendingPathComponent(".git/hooks"))
        try write("a.txt", "a\n", in: repo)
        _ = try await Git.run(["add", "a.txt"], in: repo, environment: isolated)

        ShellPath.set(nil)
        do {
            _ = try await Git.run(["commit", "-q", "-m", "Without the login shell's PATH"], in: repo, environment: isolated)
            XCTFail("the hook found a tool that is on no PATH it has")
        } catch let failure as Git.Failure {
            XCTAssertTrue(failure.message.contains("lint-probe"), failure.message)
        }

        ShellPath.set(tools.path + ":/usr/bin:/bin")
        _ = try await Git.run(["commit", "-q", "-m", "With it"], in: repo, environment: isolated)
        let subject = try await Git.runString(["log", "-1", "--format=%s"], in: repo, environment: isolated)
        XCTAssertEqual(subject.trimmingCharacters(in: .whitespacesAndNewlines), "With it")
    }
}
