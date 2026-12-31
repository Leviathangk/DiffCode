import XCTest
@testable import DifKit

/// `diffcode terminal --close` (DC-TERM-CLOSE-1230): a request may ask for its tab to close once the command is over,
/// the line the tab runs then starts no shell after the command, and without the flag both stay as they were.
final class TerminalOpenCloseTests: XCTestCase {
    private var base: URL!

    override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("dif-terminal-close-\(UUID().uuidString)")
            .resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: base)
    }

    private func folder(_ path: String) throws -> URL {
        let url = base.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    // MARK: The request

    func testAThreeFieldRequestStaysAsBeforeAndAFourthFieldOneAsksToClose() throws {
        let work = try folder("work")
        // Old request: three fields, the tab stays open.
        let old = try TerminalRequest.parse(TerminalRequest.body(directory: work.path, command: "ls", title: "Dev")).get()
        XCTAssertFalse(old.closeOnExit)
        XCTAssertEqual(old.title, "Dev")
        let legacy = Data((work.path + "\0ls\0Dev").utf8)
        let parsedLegacy = try TerminalRequest.parse(legacy).get()
        XCTAssertEqual(parsedLegacy, old)

        // New request with the flag: a fourth field `1`.
        let body = TerminalRequest.body(directory: work.path, command: "orch view ID-1", title: "", closeOnExit: true)
        XCTAssertEqual(body, Data((work.path + "\0orch view ID-1\0\01").utf8))
        let closing = try TerminalRequest.parse(body).get()
        XCTAssertTrue(closing.closeOnExit)
        XCTAssertNil(closing.title)
        XCTAssertEqual(closing.command, "orch view ID-1")

        // An explicit `0` means the tab stays open.
        let zero = try TerminalRequest.parse(Data((work.path + "\0ls\0\00").utf8)).get()
        XCTAssertFalse(zero.closeOnExit)
    }

    func testAFourthFieldThatIsNeitherZeroNorOneIsRefused() throws {
        let work = try folder("work")
        for field in ["yes", "2", "", " ", "true"] {
            let data = Data((work.path + "\0ls\0\0" + field).utf8)
            if case .failure(let problem) = TerminalRequest.parse(data) {
                XCTAssertEqual(problem, .malformed, field)
            } else {
                XCTFail("a fourth field \(field) was accepted")
            }
        }
        // More fields than four are not a request either.
        if case .failure(let problem) = TerminalRequest.parse(Data((work.path + "\0ls\0\0" + "1\0x").utf8)) {
            XCTAssertEqual(problem, .malformed)
        } else {
            XCTFail("five fields were accepted")
        }
    }

    // MARK: The line the tab runs

    func testTheClosingLineStartsNoShellAfterTheCommand() {
        let zsh = Shell.launch("/bin/zsh")
        let open = ScriptCommand.localLine(command: "orch view ID-1", shell: zsh)
        XCTAssertTrue(open.contains("exec /bin/zsh -l"), open)

        let closing = ScriptCommand.localLine(command: "orch view ID-1", shell: zsh, closeOnExit: true)
        XCTAssertFalse(closing.contains("exec /bin/zsh"), closing)
        XCTAssertFalse(closing.contains("exec "), "nothing takes the shell's place: \(closing)")
        XCTAssertTrue(closing.hasSuffix("; exit"), closing)
        // The command still runs through the user's shell with `-c`, as in the open tab.
        XCTAssertTrue(closing.contains("/bin/zsh -c 'orch view ID-1'"), closing)
        // The terminal is put back as it was (set +m, stty) before the shell exits, and ⌃C stops the job, not the wrapper.
        XCTAssertTrue(closing.contains("set +m; stty"), closing)
        XCTAssertTrue(closing.contains("trap - INT"), closing)

        // A shell that takes no -c runs the command with /bin/sh, and still no shell after it.
        let other = Shell.Launch(executable: "/opt/my/tmux", arguments: [], login: true)
        let fish = ScriptCommand.localLine(command: "ls", shell: other, closeOnExit: true)
        XCTAssertFalse(fish.contains("exec "), fish)
        XCTAssertTrue(fish.hasSuffix("; exit"), fish)
        XCTAssertTrue(fish.contains("/bin/sh -c ls"), fish)
    }

    func testDefaultsKeepTheShellAfterTheCommand() {
        let start = TerminalStart(line: "x", banner: "", name: nil, script: nil)
        XCTAssertFalse(start.closeOnExit)
        let line = ScriptCommand.line("'zsh' -c 'true'", then: "/bin/zsh -l")
        XCTAssertTrue(line.contains("exec /bin/zsh -l"), line)
    }

    // MARK: The command

    private func command() throws -> (script: URL, base: URL, bin: URL, work: URL, temporary: URL) {
        let app = base.appendingPathComponent("DiffCode.app/Contents/Resources"), bin = base.appendingPathComponent("bin")
        let work = try folder("work"), temporary = try folder("tmp")
        for folder in [app, bin] { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
        let script = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../Scripts/diffcode").standardizedFileURL
        try FileManager.default.copyItem(at: script, to: app.appendingPathComponent("diffcode"))
        func stand(_ name: String, _ text: String) throws {
            let url = bin.appendingPathComponent(name)
            try Data("#!/bin/sh\n\(text)\n".utf8).write(to: url)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        }
        try stand("open", "printf '%s' \"$3\"")
        try stand("getconf", "printf '%s/' \"$TEST_TEMP\"")
        return (app.appendingPathComponent("diffcode"), base, bin, work, temporary)
    }

    private func run(_ command: (script: URL, base: URL, bin: URL, work: URL, temporary: URL), _ arguments: [String]) throws
        -> (status: Int32, link: String, body: Data, output: String, error: String) {
        let process = Process(), out = Pipe(), error = Pipe()
        process.executableURL = command.script
        process.arguments = arguments
        process.currentDirectoryURL = command.work
        process.environment = ["PATH": command.bin.path + ":/usr/bin:/bin", "HOME": command.base.path, "TEST_TEMP": command.temporary.path]
        (process.standardOutput, process.standardError) = (out, error)
        try process.run()
        let said = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        let wrong = String(decoding: error.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        let id = said.split(separator: "/").last.map(String.init) ?? "-"
        let body = (try? Data(contentsOf: command.temporary.appendingPathComponent("DiffCode-open/" + id))) ?? Data()
        let link = said.contains("diffcode://") ? said : ""
        return (process.terminationStatus, link, body, said, wrong)
    }

    func testTheCommandPassesTheCloseFlagToTheRequestOnlyWhenAsked() throws {
        let tool = try command()
        // --close before --: a fourth field, read back as closeOnExit.
        let closed = try run(tool, ["terminal", "--close", "--title", "Orch view", "--", "orch", "view", "ID-1"])
        XCTAssertEqual(closed.status, 0, closed.error)
        XCTAssertTrue(closed.link.hasPrefix("diffcode://terminal/"), closed.link)
        let closing = try XCTUnwrap(try? TerminalRequest.parse(closed.body).get())
        XCTAssertTrue(closing.closeOnExit)
        XCTAssertEqual(closing.command, "orch view ID-1")
        XCTAssertEqual(closing.title, "Orch view")
        XCTAssertEqual(closed.body.split(separator: 0, omittingEmptySubsequences: false).count, 4)

        // Without it: the usual three fields, the tab stays open.
        let open = try run(tool, ["terminal", "--", "orch", "view", "ID-1"])
        XCTAssertEqual(open.status, 0, open.error)
        let staying = try XCTUnwrap(try? TerminalRequest.parse(open.body).get())
        XCTAssertFalse(staying.closeOnExit)
        XCTAssertEqual(open.body.split(separator: 0, omittingEmptySubsequences: false).count, 3)

        // The help names the flag, both at the top and for terminal.
        let top = try run(tool, ["--help"])
        XCTAssertTrue(top.output.contains("--close"), top.output)
        let help = try run(tool, ["terminal", "--help"])
        XCTAssertEqual(help.status, 0)
        XCTAssertTrue(help.output.contains("--close"), help.output)
    }
}
