import XCTest
@testable import DifKit

/// Repositories on other computers (#13). A local shell stands in for ssh, so the whole conversation with the shell
/// "there" (requests, framed replies, input, git, files) runs here against real repositories; only the login is ssh's.
final class SSHTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default
    private let target = SSHTarget(user: "test", host: "stand-in")
    private static var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))?

    override func setUp() async throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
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

    /// A Windows computer (#70) names its folders by drive; they are kept and read back as the same folder, and a
    /// Unix folder is untouched by any of it.
    func testAWindowsComputerNamesItsFoldersWithADriveLetter() throws {
        let home = SSHTarget(host: "home")
        for typed in ["home:E:/work/app", "home:e:\\work\\app\\", "ssh://home/E:/work/app"] {
            let location = try XCTUnwrap(SSHLocation(parsing: typed), typed)
            XCTAssertEqual(location, SSHLocation(target: home, path: "E:/work/app", fromHome: false), typed)
        }
        XCTAssertEqual(SSHLocation(parsing: "home:E:/")?.path, "E:/")
        XCTAssertEqual(SSHLocation(parsing: "home:E")?.fromHome, true, "a single letter is a folder in the home one")
        XCTAssertEqual(SSHLocation(parsing: "home:E:/work/app")?.shellWord, "'E:/work/app'")

        let url = URL.ssh(home, path: "E:/work/app")
        XCTAssertEqual(url.projectKey, "ssh://home/E:/work/app")
        XCTAssertEqual(URL(projectKey: url.projectKey), url)
        XCTAssertEqual(url.remotePath, "E:/work/app")
        XCTAssertEqual(url.appendingPathComponent("src").appendingPathComponent("a.txt").remotePath, "E:/work/app/src/a.txt")
        XCTAssertEqual(url.displayPath, "home:E:/work/app")
        // Saved before Windows computers were served: read back unchanged, and a folder named `a:` stays a folder.
        for key in ["ssh://me@server:2222/srv/app", "ssh://home/srv/my%20app", "ssh://home/a:/b"] {
            let saved = URL(projectKey: key)
            XCTAssertEqual(saved.projectKey, key)
            XCTAssertEqual(saved.remotePath, saved.path, key)
        }
        XCTAssertTrue(SSH.isAbsolutePath("E:/work/app"))
        XCTAssertTrue(SSH.isAbsolutePath("E:\\work"))
        XCTAssertTrue(SSH.isAbsolutePath("/srv/app"))
        XCTAssertFalse(SSH.isAbsolutePath("E:"))
        XCTAssertFalse(SSH.isAbsolutePath("src/app"))
    }

    /// What `cmd.exe` prints for the question asked of a computer that refused `exec /bin/sh`, and what one that is
    /// not Windows prints.
    func testAWindowsComputerIsToldByWhatCmdPrints() {
        let usual = "PROBE_Windows_NT \r\nBASH=C:\\Program Files\\Git\\bin\\bash.exe\r\nBASH=C:\\Program Files\\Git\\cmd\\..\\bin\\bash.exe\r\n"
        XCTAssertEqual(SSH.gitBash(inAnswer: usual), "C:\\Program Files\\Git\\bin\\bash.exe")
        XCTAssertEqual(SSH.gitBash(inAnswer: "PROBE_Windows_NT \r\nBASH=E:\\Tools\\Git\\cmd\\..\\bin\\bash.exe\r\n"), "E:\\Tools\\Git\\bin\\bash.exe")
        XCTAssertEqual(SSH.gitBash(inAnswer: "PROBE_Windows_NT \r\n"), "", "Windows, but no Git Bash")
        XCTAssertNil(SSH.gitBash(inAnswer: "PROBE_%OS%\n"))
        XCTAssertNil(SSH.gitBash(inAnswer: ""))
        XCTAssertFalse(SSH.askWindows.contains(">"), "a redirection would leave a file called nul on a Unix computer")
        XCTAssertEqual(SSH.windowsShell("C:\\Program Files\\Git\\bin\\bash.exe"), "\"C:\\Program Files\\Git\\bin\\bash.exe\" -s")
        // Every request opens with the comment a Windows computer may eat, its input included, and keeps its command
        // in a subshell, whose `exit` ends only it.
        for request in [SSH.request("cd -- '/srv/app' || exit 4", input: nil), SSH.request("cat", input: Data("x".utf8))] {
            XCTAssertTrue(request.hasPrefix(SSH.pad), request)
        }
        XCTAssertTrue(SSH.request("cd -- '/srv/app' || exit 4", input: nil).contains("( cd -- '/srv/app' || exit 4\n)"))
        // The folders `find` printed in a workspace there, without hidden ones.
        let found = SSH.repositories(found: "./business/.git\n./infra/.git\n./.cache/old/.git\n./sub/.hidden/.git\n",
                                     in: .ssh(SSHTarget(host: "home"), path: "E:/work"))
        XCTAssertEqual(found.map(\.projectKey), ["ssh://home/E:/work/business", "ssh://home/E:/work/infra"])
    }

    /// What `conhost.exe` makes of a command it starts in a terminal: the words a C program would get, each put in quotes
    /// again only when it has a space in it.
    private func throughConhost(_ line: String) -> String {
        var words: [String] = [], word = "", quoted = false, begun = false
        for c in line {
            if c == "\"" {
                (quoted, begun) = (!quoted, true)
            } else if c == " ", !quoted {
                if begun { words.append(word) }
                (word, begun) = ("", false)
            } else {
                word.append(c)
                begun = true
            }
        }
        if begun { words.append(word) }
        return words.map { $0.contains(" ") || $0.isEmpty ? "\"\($0)\"" : $0 }.joined(separator: " ")
    }

    /// A terminal on a computer that runs Windows gets a line `cmd.exe` takes (#168), which starts its Git Bash in the
    /// folder and comes through `conhost.exe` as it was written.
    func testATerminalOnAWindowsComputerStartsItsGitBash() {
        let new = SSHTarget(user: "me", host: "terminal-new"), known = SSHTarget(user: "me", host: "terminal-known")
        // Not connected yet: the drive tells, and Git is where it usually is.
        XCTAssertEqual(SSH.terminalCommand(in: "D:/code/app", on: new),
                       #"set CHERE_INVOKING=1& cd /d D:\code\app & if exist "C:\Program Files\Git\bin\bash.exe" ( "C:\Program Files\Git\bin\bash.exe" --login -i ) else cmd"#)
        // Where the connection found it; a folder with a space is quoted, one without has its odd characters marked.
        SSHShell.remember(.windows(#"E:\Git\bin\bash.exe"#), for: known)
        XCTAssertEqual(SSH.terminalCommand(in: "D:/R&D (new)/app", on: known),
                       #"set CHERE_INVOKING=1& cd /d "D:\R&D (new)\app" & if exist E:\Git\bin\bash.exe ( E:\Git\bin\bash.exe --login -i ) else cmd"#)
        XCTAssertTrue(SSH.terminalCommand(in: "D:/R&D(1)^x", on: known).contains(#"cd /d D:\R^&D^(1^)^^x & "#))
        for path in ["D:/", "D:/code/app", "D:/R&D (new) ^x!", "D:/R&D(1)^x", "D:/50% off", "D:/登录 页/app"] {
            for target in [new, known] {
                let line = SSH.terminalCommand(in: path, on: target)
                XCTAssertEqual(throughConhost(line), line)
            }
        }
        // A Windows computer whose sshd starts a bash by itself takes the line of a Unix one, as it did.
        let bash = SSHTarget(user: "me", host: "terminal-bash")
        SSHShell.remember(.posix, for: bash)
        XCTAssertEqual(SSH.terminalCommand(in: "D:/code/app", on: bash), "cd -- 'D:/code/app' 2>/dev/null; exec \"${SHELL:-/bin/sh}\" -l")
        XCTAssertEqual(SSH.terminalCommand(in: "/srv/my app", on: new), "cd -- '/srv/my app' 2>/dev/null; exec \"${SHELL:-/bin/sh}\" -l")
    }

    func testAFolderOfRepositoriesThereIsFoundByOneCommand() async throws {
        // Outside the test's own repository, which would be found as the folder's.
        let workspace = fm.temporaryDirectory.appendingPathComponent("dif-ssh-workspace-\(UUID().uuidString)")
        addTeardownBlock { try? FileManager.default.removeItem(at: workspace) }
        for folder in ["one", "two", ".hidden"] {
            try fm.createDirectory(at: workspace.appendingPathComponent(folder), withIntermediateDirectories: true)
            let process = Process()
            process.executableURL = URL(fileURLWithPath: Git.executable)
            process.arguments = ["init", "-q", workspace.appendingPathComponent(folder).path]
            try process.run()
            process.waitUntilExit()
        }
        let found = await Git.repositories(for: .ssh(target, path: workspace.path))
        XCTAssertEqual(found.map(\.lastPathComponent), ["one", "two"])
        XCTAssertTrue(found.allSatisfy { $0.isSSH })
    }

    /// #125: a workspace there that is a repository itself brings those inside it, the same ones as on this Mac.
    func testARepositoryThereBringsTheRepositoriesInsideIt() async throws {
        let base = URL(fileURLWithPath: root.path + "-base")
        addTeardownBlock { try? FileManager.default.removeItem(at: base) }
        let workspace = base.appendingPathComponent("workspace")
        func git(_ folder: String, _ arguments: String...) throws {
            let at = folder.isEmpty ? workspace : workspace.appendingPathComponent(folder)
            try fm.createDirectory(at: at, withIntermediateDirectories: true)
            let process = Process()
            process.executableURL = URL(fileURLWithPath: Git.executable)
            process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false",
                                 "-c", "protocol.file.allow=always"] + arguments
            process.currentDirectoryURL = at
            process.standardOutput = FileHandle.nullDevice
            process.standardError = FileHandle.nullDevice
            try process.run()
            process.waitUntilExit()
            XCTAssertEqual(process.terminationStatus, 0, "\(folder): git \(arguments.joined(separator: " "))")
        }
        // Ignored ones, one below an untracked folder, one in another, and a submodule; not those below an ignored folder
        // that is no repository, in a hidden folder, or in a linked work tree.
        try git("", "init", "-q", "-b", "main")
        try Data("api/\nweb/\nnode_modules/\n".utf8).write(to: workspace.appendingPathComponent(".gitignore"))
        try git("", "add", "-A")
        try git("", "commit", "-q", "-m", "Workspace")
        for folder in ["api", "api/services/core", "web", "tools/it's (new)/x y", "node_modules/package", ".cache/clone"] {
            try git(folder, "init", "-q", "-b", "main")
        }
        try git("web", "commit", "-q", "--allow-empty", "-m", "Web")
        try git("", "submodule", "--quiet", "add", workspace.appendingPathComponent("web").path, "libs/shared kit")
        try git("", "worktree", "add", "-q", "linked", "-b", "linked")
        try git("linked/inner", "init", "-q", "-b", "main")

        let expected = ["", "/api", "/api/services/core", "/libs/shared kit", "/tools/it's (new)/x y", "/web"].map { workspace.path + $0 }
        let here = await Git.repositories(for: workspace)
        XCTAssertEqual(here.map(\.path), expected, "on this Mac")
        let there = await Git.repositories(for: .ssh(target, path: workspace.path))
        XCTAssertEqual(there.map(\.remotePath), expected, "over SSH")
        XCTAssertTrue(there.allSatisfy { $0.sshTarget == target })
        // A plain folder there also lists the linked work trees in it, as it did.
        let all = await Git.repositories(for: .ssh(target, path: base.path)).map(\.remotePath)
        XCTAssertEqual(Array(all.prefix(expected.count)), expected)
        XCTAssertTrue(all.contains(workspace.path + "/linked"))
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
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "echo 'me@host: Permission denied (publickey).' >&2; exit 255"]) }
        do {
            _ = try await SSH.run("true", on: refused)
            XCTFail("no connection")
        } catch let error as SSHError {
            XCTAssertEqual(error.kind, .authentication)
            XCTAssertTrue(error.detail.contains("Permission denied"))
        }
        // A refused login is not tried again by itself...
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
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
        // The shell there ends, as when the network goes away. Killed, it cannot take its folder with it.
        let folder = try await folderThere(target)
        defer { try? fm.removeItem(atPath: folder) }
        _ = try? await SSH.run("kill -9 $$", on: target)
        let again = try await SSH.run("echo $$", on: target)
        XCTAssertEqual(again.status, 0)
        XCTAssertFalse(first.output.isEmpty)
        SSH.dropAllConnections()
        let afterDrop = try await SSH.run("echo fine", on: target)
        XCTAssertEqual(String(decoding: afterDrop.output, as: UTF8.self), "fine\n")
    }

    /// The folder a connection has there for its outputs.
    private func folderThere(_ target: SSHTarget) async throws -> String {
        let folder = String(decoding: try await SSH.run("printf %s \"$__dc_d\"", on: target).output, as: UTF8.self)
        XCTAssertTrue(fm.fileExists(atPath: folder), folder)
        return folder
    }

    private func waitUntilGone(_ folders: [String]) async throws {
        let start = Date()
        while folders.contains(where: { fm.fileExists(atPath: $0) }), Date().timeIntervalSince(start) < 10 {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertEqual(folders.filter { fm.fileExists(atPath: $0) }, [])
    }

    /// The folder goes with the connection, also when that waited for a while before it was closed.
    func testAClosedConnectionLeavesNothingThere() async throws {
        var folders: [String] = []
        for _ in 0..<6 {
            folders.append(try await folderThere(target))
            try await Task.sleep(for: .milliseconds(100))
            SSH.dropAllConnections()
        }
        XCTAssertEqual(Set(folders).count, 6)
        try await waitUntilGone(folders)
    }

    func testGitBashBefore36WaitsBadly() {
        for old in ["3.4.10-bc1f6498.x86_64", "3.5.4-395fda67.x86_64", "3.5.7-463ebcdc.x86_64", "2.11.2(0.329/5/3)"] {
            XCTAssertTrue(SSH.waitsBadly(runtime: old), old)
        }
        for fine in ["3.6.3-086201ea.x86_64", "3.6.5-22c95533.x86_64", "3.10.0-1.x86_64", "4.0.1", "", "3", "unknown"] {
            XCTAssertFalse(SSH.waitsBadly(runtime: fine), fine)
        }
    }

    /// The Git Bash of Git for Windows before 2.50 hangs while it waits for a command (PR #122), so a connection to one
    /// is closed soon after its last; any other stays open.
    func testAShellThatWaitsBadlyIsNotLeftWaiting() async throws {
        let bin = root.appendingPathComponent("old-bin")
        try fm.createDirectory(at: bin, withIntermediateDirectories: true)
        try Data("#!/bin/sh\necho 3.5.4-395fda67.x86_64\n".utf8).write(to: bin.appendingPathComponent("uname"))
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: bin.appendingPathComponent("uname").path)
        let old = SSHTarget(host: "old-git-bash-\(UUID().uuidString.prefix(8))")
        SSH.launcher = { target, _ in
            ("/bin/sh", ["-c", target == old ? "export OSTYPE=msys PATH=\"\(bin.path):$PATH\"; exec /bin/sh" : "exec /bin/sh"])
        }
        func shell(_ target: SSHTarget) async throws -> String {
            String(decoding: try await SSH.run("echo $$", on: target).output, as: UTF8.self)
        }
        let kept = try await shell(target)
        // Commands right after each other share a connection, as those of a refresh do.
        let first = try await shell(old), second = try await shell(old)
        XCTAssertEqual(first, second)
        XCTAssertEqual(SSHConnection.shared(old).openCount, 1)
        let folder = try await folderThere(old)
        // Left alone it is closed, and the next command makes another.
        let start = Date()
        while SSHConnection.shared(old).openCount > 0, Date().timeIntervalSince(start) < 10 { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(SSHConnection.shared(old).openCount, 0)
        XCTAssertGreaterThan(Date().timeIntervalSince(start), SSH.closeAfter / 2)
        let next = try await shell(old), still = try await shell(target)
        XCTAssertNotEqual(next, first)
        XCTAssertEqual(still, kept)
        try await waitUntilGone([folder])
    }

    /// On Unix a connection takes the PATH its login shell has, from `~/.profile` and the interactive `~/.bashrc` both
    /// (where nvm and `~/.local/bin` go); a Windows computer's Git Bash keeps its own, so its `~/.bashrc` is not run for
    /// every connection (#97).
    func testTheLoginShellsPathIsTakenExceptOnGitBash() throws {
        XCTAssertTrue(SSH.prelude.contains("case ${OSTYPE-} in\n  msys*|cygwin*) __dc_v=$(uname -r);;\n  *) ( \"${SHELL:-/bin/sh}\" -ilc 'printenv PATH'"))
        let home = root.appendingPathComponent("home")
        try fm.createDirectory(at: home, withIntermediateDirectories: true)
        try Data(". ~/.profile\n. ~/.bashrc\n".utf8).write(to: home.appendingPathComponent(".bash_profile"))
        try Data("PATH=\"$HOME/.local/bin:$PATH\"\n".utf8).write(to: home.appendingPathComponent(".profile"))
        try Data("PATH=\"$HOME/nvm/bin:$PATH\"\n".utf8).write(to: home.appendingPathComponent(".bashrc"))
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-s"]
        process.environment = ["HOME": home.path, "PATH": "/usr/bin:/bin", "SHELL": "/bin/bash"]
        let input = Pipe(), output = Pipe()
        process.standardInput = input
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        try process.run()
        input.fileHandleForWriting.write(Data((SSH.prelude + "\nprintf 'P=%s\\n' \"$PATH\"\nexit 0\n").utf8))
        try input.fileHandleForWriting.close()
        let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        let path = text.split(separator: "\n").first { $0.hasPrefix("P=") }.map { String($0.dropFirst(2)) } ?? ""
        XCTAssertTrue(path.contains(home.path + "/.local/bin") && path.contains(home.path + "/nvm/bin"), text)
    }
}
