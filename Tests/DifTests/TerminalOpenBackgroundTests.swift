import XCTest
@testable import DifKit

/// `diffcode terminal --background` and the "terminal tabs take focus" setting (DC-TERM-BG-1231): a background tab is
/// added and its command starts without bringing the window forward, changing the tab on screen or taking the keyboard;
/// with the setting off (the default) every CLI-opened tab opens that way, and an explicit `--background` always does.
final class TerminalOpenBackgroundTests: XCTestCase {
    private var base: URL!

    override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("dif-terminal-bg-\(UUID().uuidString)")
            .resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        // The folder exists now: take its real path past /var → /private/var, as the script's `pwd -P` does.
        base = URL(fileURLWithPath: base.path.withCString { String(cString: realpath($0, nil)) })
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

    func testThreeFourAndFiveFieldsAreReadAndTheBackgroundFlagIsKept() throws {
        let work = try folder("work")
        // Three fields: neither flag.
        let plainBody = TerminalRequest.body(directory: work.path, command: "ls", title: "")
        XCTAssertEqual(plainBody, Data((work.path + "\0ls\0").utf8))
        let plain = try TerminalRequest.parse(plainBody).get()
        XCTAssertFalse(plain.closeOnExit)
        XCTAssertFalse(plain.background)

        // Four fields: close only, byte for byte as before.
        let closingBody = TerminalRequest.body(directory: work.path, command: "ls", title: "T", closeOnExit: true)
        XCTAssertEqual(closingBody, Data((work.path + "\0ls\0T\01").utf8))
        let closing = try TerminalRequest.parse(closingBody).get()
        XCTAssertTrue(closing.closeOnExit)
        XCTAssertFalse(closing.background)
        let explicitZero = try TerminalRequest.parse(Data((work.path + "\0ls\0T\00").utf8)).get()
        XCTAssertFalse(explicitZero.closeOnExit)
        XCTAssertFalse(explicitZero.background)

        // Five fields: background alone, with the close flag an explicit `0`.
        let bgBody = TerminalRequest.body(directory: work.path, command: "ls", title: "T", background: true)
        XCTAssertEqual(bgBody, Data((work.path + "\0ls\0T\00\01").utf8))
        let background = try TerminalRequest.parse(bgBody).get()
        XCTAssertFalse(background.closeOnExit)
        XCTAssertTrue(background.background)

        // Five fields: close and background together.
        let bothBody = TerminalRequest.body(directory: work.path, command: "ls", title: "T", closeOnExit: true, background: true)
        XCTAssertEqual(bothBody, Data((work.path + "\0ls\0T\01\01").utf8))
        let both = try TerminalRequest.parse(bothBody).get()
        XCTAssertTrue(both.closeOnExit)
        XCTAssertTrue(both.background)

        // The fifth field `0` is a request not in the background.
        let notBackground = try TerminalRequest.parse(Data((work.path + "\0ls\0T\01\00").utf8)).get()
        XCTAssertTrue(notBackground.closeOnExit)
        XCTAssertFalse(notBackground.background)
    }

    func testAFieldThatIsNeitherZeroNorOneIsRefused() throws {
        let work = try folder("work")
        // A bad fourth field in four and five fields.
        for body in [work.path + "\0ls\0\0yes", work.path + "\0ls\0\0yes\01", work.path + "\0ls\0\02\01"] {
            if case .failure(let problem) = TerminalRequest.parse(Data(body.utf8)) {
                XCTAssertEqual(problem, .malformed, body)
            } else {
                XCTFail("accepted: \(body)")
            }
        }
        // A bad fifth field.
        for field in ["yes", "2", "", "true"] {
            let body = work.path + "\0ls\0\01\0" + field
            if case .failure(let problem) = TerminalRequest.parse(Data(body.utf8)) {
                XCTAssertEqual(problem, .malformed, field)
            } else {
                XCTFail("a fifth field \(field) was accepted")
            }
        }
        // Six fields are no request.
        if case .failure(let problem) = TerminalRequest.parse(Data((work.path + "\0ls\0\01\01\0x").utf8)) {
            XCTAssertEqual(problem, .malformed)
        } else {
            XCTFail("six fields were accepted")
        }
    }

    // MARK: The setting and which requests open in the background

    @MainActor func testTheSettingIsOffByDefaultAndIsKept() {
        let defaults = ownDefaults()
        XCTAssertFalse(Settings(defaults: defaults).terminalTakesFocus, "off by default")
        let settings = Settings(defaults: defaults)
        settings.terminalTakesFocus = true
        settings.save()
        XCTAssertTrue(Settings(defaults: defaults).terminalTakesFocus, "kept across a restart")
        settings.terminalTakesFocus = false
        settings.save()
        XCTAssertFalse(Settings(defaults: defaults).terminalTakesFocus)
    }

    @MainActor func testAnExplicitBackgroundAlwaysWinsAndTheSettingDecidesOtherwise() {
        // Setting off (the default): both open in the background.
        XCTAssertTrue(TerminalRequest.opensInBackground(background: false, settingTakesFocus: false))
        XCTAssertTrue(TerminalRequest.opensInBackground(background: true, settingTakesFocus: false))
        // Setting on: only an explicit `--background` does.
        XCTAssertTrue(TerminalRequest.opensInBackground(background: true, settingTakesFocus: true))
        XCTAssertFalse(TerminalRequest.opensInBackground(background: false, settingTakesFocus: true))
    }

    // MARK: The command

    private func command() throws -> (script: URL, base: URL, bin: URL, work: URL, temporary: URL, app: URL) {
        let app = base.appendingPathComponent("DiffCode.app/Contents/Resources"), bin = base.appendingPathComponent("bin")
        let work = try folder("work"), temporary = try folder("tmp")
        for directory in [app, bin] { try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true) }
        let script = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../Scripts/diffcode").standardizedFileURL
        try FileManager.default.copyItem(at: script, to: app.appendingPathComponent("diffcode"))
        func stand(_ name: String, _ text: String) throws {
            let url = bin.appendingPathComponent(name)
            try Data("#!/bin/sh\n\(text)\n".utf8).write(to: url)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        }
        // The fake `open` prints every argument on its own line: the whole argv, and the URL as the last line.
        try stand("open", #"for a in "$@"; do printf '%s\n' "$a"; done"#)
        try stand("getconf", "printf '%s/' \"$TEST_TEMP\"")
        return (app.appendingPathComponent("diffcode"), base, bin, work, temporary, base.appendingPathComponent("DiffCode.app"))
    }

    private func run(_ tool: (script: URL, base: URL, bin: URL, work: URL, temporary: URL, app: URL), _ arguments: [String]) throws
        -> (status: Int32, argv: [String], link: String, body: Data, output: String, error: String) {
        let process = Process(), out = Pipe(), error = Pipe()
        process.executableURL = tool.script
        process.arguments = arguments
        process.currentDirectoryURL = tool.work
        process.environment = ["PATH": tool.bin.path + ":/usr/bin:/bin", "HOME": tool.base.path, "TEST_TEMP": tool.temporary.path]
        (process.standardOutput, process.standardError) = (out, error)
        try process.run()
        let said = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        let wrong = String(decoding: error.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        let lines = said.split(separator: "\n").map(String.init)
        let link = lines.last(where: { $0.contains("diffcode://") }) ?? ""
        let id = link.split(separator: "/").last.map(String.init) ?? "-"
        let body = (try? Data(contentsOf: tool.temporary.appendingPathComponent("DiffCode-open/" + id))) ?? Data()
        return (process.terminationStatus, lines, link, body, said, wrong)
    }

    func testTheCommandPassesBackgroundInAFileAndOpensWithoutBringingTheAppForward() throws {
        let tool = try command()
        // --background without --close: five fields with close `0` and background `1`, opened with `open -g`.
        let bg = try run(tool, ["terminal", "--background", "--title", "BG", "--", "orch", "view", "ID-1"])
        XCTAssertEqual(bg.status, 0, bg.error)
        XCTAssertEqual(bg.argv, ["-g", "-a", tool.app.path, bg.link], "open -g -a <app> <url>")
        XCTAssertTrue(bg.link.hasPrefix("diffcode://terminal/"), bg.link)
        let fields = bg.body.split(separator: 0, omittingEmptySubsequences: false).map { String(decoding: $0, as: UTF8.self) }
        XCTAssertEqual(fields, [tool.work.path, "orch view ID-1", "BG", "0", "1"])
        let request = try TerminalRequest.parse(bg.body).get()
        XCTAssertTrue(request.background)
        XCTAssertFalse(request.closeOnExit)

        // --background with --close: the fourth field is `1` too.
        let both = try run(tool, ["terminal", "--background", "--close", "--", "echo", "hi"])
        XCTAssertEqual(both.status, 0, both.error)
        XCTAssertEqual(both.argv, ["-g", "-a", tool.app.path, both.link])
        let bothFields = both.body.split(separator: 0, omittingEmptySubsequences: false).map { String(decoding: $0, as: UTF8.self) }
        XCTAssertEqual(bothFields, [tool.work.path, "echo hi", "", "1", "1"])
        let bothRequest = try TerminalRequest.parse(both.body).get()
        XCTAssertTrue(bothRequest.background)
        XCTAssertTrue(bothRequest.closeOnExit)

        // --background alongside --cwd.
        let nested = try folder("work/sub")
        let cwd = try run(tool, ["terminal", "--cwd", nested.path, "--background", "--", "pwd"])
        XCTAssertEqual(cwd.status, 0, cwd.error)
        let cwdFields = cwd.body.split(separator: 0, omittingEmptySubsequences: false).map { String(decoding: $0, as: UTF8.self) }
        XCTAssertEqual(cwdFields.last, "1")
        XCTAssertEqual(cwdFields[0], nested.path.withCString { String(cString: realpath($0, nil)) })
    }

    func testWithoutBackgroundTheCommandIsByteForByteAsBefore() throws {
        let tool = try command()
        // No flag: three fields, plain `open -a <app> <url>` with no `-g`.
        let plain = try run(tool, ["terminal", "--", "ls"])
        XCTAssertEqual(plain.status, 0, plain.error)
        XCTAssertEqual(plain.argv, ["-a", tool.app.path, plain.link])
        XCTAssertEqual(plain.body.split(separator: 0, omittingEmptySubsequences: false).count, 3)

        // --close alone: four fields, still no `-g`.
        let closing = try run(tool, ["terminal", "--close", "--", "ls"])
        XCTAssertEqual(closing.status, 0, closing.error)
        XCTAssertEqual(closing.argv, ["-a", tool.app.path, closing.link])
        let fields = closing.body.split(separator: 0, omittingEmptySubsequences: false).map { String(decoding: $0, as: UTF8.self) }
        XCTAssertEqual(fields, [tool.work.path, "ls", "", "1"])
    }

    func testTheHelpNamesBackgroundBothAtTheTopAndForTerminal() throws {
        let tool = try command()
        let top = try run(tool, ["--help"])
        XCTAssertEqual(top.status, 0)
        XCTAssertTrue(top.output.contains("--background"), top.output)
        XCTAssertTrue(top.output.contains("diffcode terminal"), top.output)
        let help = try run(tool, ["terminal", "--help"])
        XCTAssertEqual(help.status, 0)
        XCTAssertTrue(help.output.contains("--background"), help.output)
    }

    // MARK: The manager

    @MainActor private func makeStore() throws -> (AppStore, shop: Project, blog: Project) {
        _ = try folder("shop")
        _ = try folder("blog")
        let store = AppStore()
        let shop = Project(url: base.appendingPathComponent("shop")), blog = Project(url: base.appendingPathComponent("blog"))
        store.projects = [shop, blog]
        store.select(shop)
        return (store, shop, blog)
    }

    @MainActor func testABackgroundTabLeavesTheSelectionVisibilityAndKeyboardAsTheyWere() throws {
        let (store, shop, blog) = try makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let marker = base.appendingPathComponent("ran.txt")
        let line = "printf bg-ran > '\(marker.path)'"

        let first = try XCTUnwrap(terminals.open(in: shop, takeFocus: false))
        let firstTab = try XCTUnwrap(terminals.tab(of: first)).id
        XCTAssertEqual(terminals.selectedID, firstTab)
        terminals.isVisible = false

        // A background tab in the project on screen: added, its command started, nothing shown moved.
        let background = try XCTUnwrap(terminals.open(in: shop, start: TerminalStart(line: line, banner: "", name: "bg", script: nil),
                                                      takeFocus: false, background: true))
        XCTAssertEqual(terminals.openTabs.count, 2, "the tab is in the list")
        XCTAssertEqual(terminals.selectedID, firstTab, "the selected tab stays")
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, firstTab, "so does the tab on screen")
        XCTAssertNil(terminals.focusedID, "no keyboard")
        XCTAssertFalse(terminals.isVisible, "a hidden panel stays hidden")
        XCTAssertFalse(background.wantsFocus)
        // The last-used tab of the project is still the first one.
        let saved = terminals.tabsToSave().filter { $0.project == shop.key }
        XCTAssertEqual(saved.map(\.active), [true, false])

        // The command runs without anyone focusing the tab.
        XCTAssertTrue(background.isStarted, "started without being laid out")
        let deadline = Date().addingTimeInterval(5)
        while !FileManager.default.fileExists(atPath: marker.path), Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        XCTAssertEqual(try? String(contentsOf: marker, encoding: .utf8), "bg-ran")

        // A tab in another project opens in the background with the panel shown: the project, panel and selection stay.
        terminals.isVisible = true
        let second = try XCTUnwrap(terminals.open(in: shop, takeFocus: false))
        let secondTab = try XCTUnwrap(terminals.tab(of: second)).id
        XCTAssertEqual(terminals.selectedID, secondTab)
        _ = try XCTUnwrap(terminals.open(in: blog, takeFocus: false, background: true))
        XCTAssertEqual(store.currentProject?.id, shop.id, "the project on screen stays")
        XCTAssertEqual(terminals.selectedID, secondTab)
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, secondTab)
        XCTAssertTrue(terminals.isVisible)
        XCTAssertNil(terminals.focusedID)
    }

    @MainActor func testABackgroundTabStillRestoresTheProjectsSavedTabs() throws {
        let (store, shop, blog) = try makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let first = try XCTUnwrap(terminals.open(in: shop, takeFocus: false))
        let firstTab = try XCTUnwrap(terminals.tab(of: first)).id
        terminals.isVisible = false
        terminals.pendingTabs = [SavedTerminalTab(project: blog.key, directory: blog.url.path, active: true)]

        _ = try XCTUnwrap(terminals.open(in: blog, takeFocus: false, background: true))
        XCTAssertTrue(terminals.pendingTabs.isEmpty, "the project's saved tab was restored")
        XCTAssertEqual(terminals.sessions(for: blog).count, 2, "the restored tab and the new one")
        XCTAssertEqual(terminals.selectedID, firstTab, "the selection did not move")
        XCTAssertEqual(store.currentProject?.id, shop.id)
        XCTAssertFalse(terminals.isVisible, "the panel did not open")
    }
}
