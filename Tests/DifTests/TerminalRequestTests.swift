import XCTest
@testable import DifKit

/// `diffcode terminal` (#226): what the command leaves for the app, what it refuses, which project gets the tab, what
/// runs in it, and what a tab opened in the background leaves alone.
final class TerminalRequestTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        let made = FileManager.default.temporaryDirectory.appendingPathComponent("dif-terminal-\(UUID().uuidString)")
        for folder in ["shop/app", "blog", "notes"] {
            try FileManager.default.createDirectory(at: made.appendingPathComponent(folder), withIntermediateDirectories: true)
        }
        // As `pwd -P` says it.
        root = URL(fileURLWithPath: try XCTUnwrap(realpath(made.path, nil).map { String(cString: $0) }))
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    private func request(_ fields: String...) -> TerminalRequest? {
        TerminalRequest(Data(fields.map { $0 + "\0" }.joined().utf8))
    }

    // MARK: The request

    func testARequestIsReadAsItWasLeft() throws {
        let folder = root.path
        let plain = try XCTUnwrap(request(folder, "", "0", "0", "npm run dev"))
        XCTAssertEqual(plain, TerminalRequest(directory: root, words: ["npm run dev"]))
        XCTAssertEqual([plain.closesTab, plain.inBackground], [false, false])
        XCTAssertEqual(request(folder, "Fix the login", "1", "0", "agent", "", "a\nb", "it's $HOME; 中文"),
                       TerminalRequest(directory: root, title: "Fix the login", closesTab: true, words: ["agent", "", "a\nb", "it's $HOME; 中文"]))
        XCTAssertEqual(request(folder, "", "0", "1", "ls")?.inBackground, true)
    }

    func testWhatIsNoRequestOpensNothing() throws {
        let folder = root.path, file = root.appendingPathComponent("a.txt")
        try Data("a".utf8).write(to: file)
        XCTAssertNil(TerminalRequest(Data(folder.utf8)), "a folder alone")
        XCTAssertNil(TerminalRequest(Data([0xFF, 0])))
        XCTAssertNil(TerminalRequest(Data((folder + "\0\00\00\0ls").utf8)), "cut off")
        XCTAssertNil(request(folder, "", "0", "0"), "nothing to run")
        XCTAssertNil(request(folder, "", "0", "0", " \t"))
        XCTAssertNil(request(folder, "", "yes", "0", "ls"))
        XCTAssertNil(request(folder, "", "0", "", "ls"))
        XCTAssertNil(request("shop", "", "0", "0", "ls"), "from which folder?")
        XCTAssertNil(request(folder + "/gone", "", "0", "0", "ls"))
        XCTAssertNil(request(file.path, "", "0", "0", "ls"))
    }

    func testATitleIsOneShortLine() {
        XCTAssertNil(TerminalRequest.title("  "))
        XCTAssertEqual(TerminalRequest.title(" Fix\nthe \u{1B}]0;login\u{07} "), "Fix the  ]0;login")
        XCTAssertEqual(TerminalRequest.title(String(repeating: "长", count: 300))?.count, TerminalRequest.longestTitle)
        XCTAssertEqual(TerminalRequest(directory: root, words: ["echo a\necho \u{1B}[31mb"]).banner, "$ echo a\r\necho  [31mb")
        XCTAssertEqual(TerminalRequest(directory: root, words: ["echo", "a b"]).banner, "$ echo 'a b'")
    }

    func testALinkTakesItsRequestOnce() throws {
        let requests = root.appendingPathComponent("requests"), id = UUID().uuidString
        try FileManager.default.createDirectory(at: requests, withIntermediateDirectories: true)
        try Data((root.path + "\0Dev\00\00\0ls\0").utf8).write(to: requests.appendingPathComponent(id))
        let link = URL(string: "diffcode://terminal/\(id)")!
        XCTAssertEqual(OpenRequest(link, requests: requests), .terminal(TerminalRequest(directory: root, title: "Dev", words: ["ls"])))
        XCTAssertNil(OpenRequest(link, requests: requests), "taken")
        XCTAssertNil(OpenRequest(URL(string: "diffcode://terminal/echo%20hi")!, requests: requests), "what to run is never in the link")
        XCTAssertNil(OpenRequest(URL(string: "diffcode://terminal/..%2Foutside")!, requests: requests))
    }

    // MARK: Whose tab it is

    func testTheTabGoesToTheProjectThatHoldsTheFolder() throws {
        let work = URL(fileURLWithPath: "/work")
        let projects: [(id: String, folder: URL)] = [("work", work), ("app", work.appendingPathComponent("app")), ("app-old", work.appendingPathComponent("app-old"))]
        func owner(_ path: String) -> String? { TerminalRequest.owner(of: URL(fileURLWithPath: path), among: projects) }
        XCTAssertEqual(["/work/app", "/work/app/src/ui", "/work/app-old/x", "/work/other", "/work2", "/"].map(owner), ["app", "app", "app-old", "work", nil, nil])

        // Between a group's projects: the one on screen, if it is one of them.
        let groups = [(folder: work, members: ["api", "web"])]
        let inGroup = { (path: String, current: String?) in
            TerminalRequest.owner(of: URL(fileURLWithPath: path), among: [("api", work.appendingPathComponent("api"))], groups: groups, current: current)
        }
        XCTAssertEqual([inGroup("/work/docs", "web"), inGroup("/work/docs", "blog"), inGroup("/work/docs", nil), inGroup("/work/api/x", "web"), inGroup("/tmp", "web")],
                       ["web", "api", "api", "api", nil])

        // The list may have the folder by way of a link.
        let link = root.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: root.appendingPathComponent("shop"))
        XCTAssertEqual(TerminalRequest.owner(of: root.appendingPathComponent("shop/app"), among: [("shop", link)]), "shop")
    }

    // MARK: What runs

    /// The line, run for real: what a program gets, and what comes after it.
    private func run(_ words: [String], closes: Bool, shell: Shell.Launch) throws -> String {
        let process = Process(), out = Pipe()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", ScriptCommand.localLine(words: words, shell: shell, closes: closes)]
        process.currentDirectoryURL = root
        (process.standardInput, process.standardOutput, process.standardError) = (FileHandle.nullDevice, out, FileHandle.nullDevice)
        try process.run()
        let said = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        return said.replacingOccurrences(of: "\u{1B}]2;\(ScriptCommand.overTitle)\u{07}", with: "<over>") + "\(process.terminationStatus)"
    }

    func testSeveralWordsReachTheProgramAsTheyAreAndOneIsReadAsTyped() throws {
        // Stands for the user's shell: says that it came, and with `-c` runs what it is given.
        let shell = root.appendingPathComponent("zsh")
        try Data("#!/bin/sh\n[ \"$1\" = -c ] && exec /bin/sh -c \"$2\"\necho shell\n".utf8).write(to: shell)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: shell.path)
        let launch = Shell.Launch(executable: shell.path, arguments: [], login: true)

        // A task's title is no command, whatever is in it.
        let task = "Fix it; touch made $(touch made) `touch made` && touch made\n'\"x\"' *"
        XCTAssertEqual(try run(["printf", "[%s]", task, "", "-n"], closes: true, shell: launch), "[\(task)][][-n]0")
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("made").path))
        // One word is a line of its own: two commands, a variable.
        XCTAssertEqual(try run(["A=1; echo \"$A\" && echo two"], closes: true, shell: launch), "1\ntwo\n0")
        // However it ends, the tab closes; without `--close` the shell comes.
        XCTAssertEqual(try run(["exit 3"], closes: true, shell: launch), "0")
        XCTAssertEqual(try run(["exit 3"], closes: false, shell: launch), "<over>shell\n0")
        XCTAssertEqual(try run(["echo", "one"], closes: false, shell: launch), "one\n<over>shell\n0")
    }

    // MARK: The command

    private struct Said: Equatable {
        var status: Int32
        var open: [String]
        var asked: String
        var error: String
    }

    /// Runs the script as it is installed, with `open`, `getconf` and `defaults` of the test's own in front.
    private func command(_ arguments: [String], allowed: Bool = true, in folder: String = "shop") throws -> Said {
        let app = root.appendingPathComponent("DiffCode.app/Contents/Resources"), bin = root.appendingPathComponent("bin")
        if !FileManager.default.fileExists(atPath: bin.path) {
            for made in [app, bin, root.appendingPathComponent("tmp")] { try FileManager.default.createDirectory(at: made, withIntermediateDirectories: true) }
            let script = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../Scripts/diffcode").standardizedFileURL
            try FileManager.default.copyItem(at: script, to: app.appendingPathComponent("diffcode"))
            let stands = ["open": "for a; do printf '%s\\n' \"$a\"; done", "getconf": "printf '%s/' \"$TEST_ROOT/tmp\"",
                          "defaults": "case \"$2 $3\" in *Contents/Info\\ CFBundleIdentifier) echo test.app ;; test.app\\ terminalFromCommandLine) echo \"$TEST_ALLOWED\" ;; esac"]
            for (name, text) in stands {
                try Data("#!/bin/sh\n\(text)\n".utf8).write(to: bin.appendingPathComponent(name))
                try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: bin.appendingPathComponent(name).path)
            }
        }
        let process = Process(), out = Pipe(), error = Pipe()
        process.executableURL = app.appendingPathComponent("diffcode")
        process.arguments = arguments
        process.currentDirectoryURL = root.appendingPathComponent(folder)
        process.environment = ["PATH": bin.path + ":/usr/bin:/bin", "HOME": root.path, "TEST_ROOT": root.path, "TEST_ALLOWED": allowed ? "1" : "0"]
        (process.standardOutput, process.standardError) = (out, error)
        try process.run()
        let said = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        let wrong = String(decoding: error.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        var lines = said.split(separator: "\n").map(String.init), asked = ""
        if let link = lines.last, link.hasPrefix("diffcode://"), let id = link.split(separator: "/").last {
            asked = (try? String(contentsOf: root.appendingPathComponent("tmp/DiffCode-open/\(id)"), encoding: .utf8)) ?? "no request"
            lines[lines.count - 1] = String(link.dropLast(id.count + 1))
        }
        return Said(status: process.terminationStatus, open: lines, asked: asked, error: wrong.split(separator: "\n").first.map(String.init) ?? "")
    }

    func testTheCommandLeavesWhatItWasGiven() throws {
        let app = root.appendingPathComponent("DiffCode.app").path, shop = root.appendingPathComponent("shop").path
        XCTAssertEqual(try command(["terminal", "--", "npm run dev && echo $HOME"]),
                       Said(status: 0, open: ["-a", app, "diffcode://terminal"], asked: "\(shop)\0\00\00\0npm run dev && echo $HOME\0", error: ""))
        let all = try command(["terminal", "--cwd", "app", "--title=Fix the login", "--close", "--background", "--", "agent", "--", "a\nb", "", "it's; $(x) 中文"])
        XCTAssertEqual(all, Said(status: 0, open: ["-g", "-a", app, "diffcode://terminal"],
                                 asked: "\(shop)/app\0Fix the login\01\01\0agent\0--\0a\nb\0\0it's; $(x) 中文\0", error: ""))
        XCTAssertEqual(TerminalRequest(Data(all.asked.utf8)),
                       TerminalRequest(directory: root.appendingPathComponent("shop/app"), title: "Fix the login", closesTab: true, inBackground: true,
                                       words: ["agent", "--", "a\nb", "", "it's; $(x) 中文"]))
        XCTAssertEqual(try command(["terminal", "--cwd=\(root.path)/blog", "--title", "-x", "--", "ls"]).asked, "\(root.path)/blog\0-x\00\00\0ls\0")
    }

    func testTheCommandAsksForNothingUntilItIsAllowed() throws {
        let said = try command(["terminal", "--", "ls"], allowed: false)
        XCTAssertEqual([said.open, [said.asked]], [[], [""]])
        XCTAssertEqual(said.status, 1)
        XCTAssertTrue(said.error.contains("Allow diffcode terminal") && said.error.contains("允许 diffcode terminal"), said.error)
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("tmp/DiffCode-open").path), "no request is left behind")
    }

    func testTheCommandSaysWhatIsWrong() throws {
        for (arguments, words) in [(["terminal"], "no command"), (["terminal", "--"], "no command"), (["terminal", "--close"], "no command"), (["terminal", "--", " "], "no command"),
                                   (["terminal", "--cwd"], "needs a value"), (["terminal", "--fast", "--", "ls"], "unknown option: --fast"),
                                   (["terminal", "--close", "ls"], "write -- before the command"), (["terminal", "ls"], "write -- before the command"),
                                   (["terminal", "npm", "run", "dev"], "write -- before the command")] {
            let said = try command(arguments)
            XCTAssertEqual([said.status, Int32(said.open.count)], [2, 0], "\(arguments)")
            XCTAssertTrue(said.error.hasPrefix("diffcode terminal: ") && said.error.contains(words), "\(arguments): \(said.error)")
        }
        let gone = try command(["terminal", "--cwd", "gone", "--", "ls"])
        XCTAssertEqual(gone, Said(status: 1, open: [], asked: "", error: "diffcode: no such folder: gone"))
        let help = try command(["terminal", "--help"])
        XCTAssertEqual([help.status, help.open.contains { $0.contains("--background") } ? 1 : 0], [0, 1])
    }

    /// A folder called `terminal` opens as any other does, and stands on either side of a comparison.
    func testAFolderOfThatNameStillOpens() throws {
        let app = root.appendingPathComponent("DiffCode.app").path, blog = root.appendingPathComponent("blog").path
        for name in ["terminal", "other"] { try FileManager.default.createDirectory(atPath: blog + "/" + name, withIntermediateDirectories: true) }
        XCTAssertEqual(try command(["terminal"], in: "blog"), Said(status: 0, open: ["-a", app, "diffcode://open"], asked: blog + "/terminal", error: ""))
        XCTAssertEqual(try command(["terminal", "other"], in: "blog").asked, "\(blog)/terminal\0\(blog)/other")
        XCTAssertEqual(try command(["terminal", "--", "ls"], in: "blog").asked, "\(blog)\0\00\00\0ls\0")
    }

    @MainActor func testItIsOffUntilTurnedOn() {
        let defaults = ownDefaults(), settings = Settings(defaults: defaults)
        XCTAssertFalse(settings.terminalFromCommandLine)
        settings.terminalFromCommandLine = true
        settings.save()
        XCTAssertTrue(Settings(defaults: defaults).terminalFromCommandLine)
        XCTAssertEqual(defaults.integer(forKey: "terminalFromCommandLine"), 1, "as the command reads it")
    }

    // MARK: The tabs

    @MainActor private func makeStore() -> (AppStore, shop: Project, blog: Project) {
        let store = AppStore()
        let shop = Project(url: root.appendingPathComponent("shop")), blog = Project(url: root.appendingPathComponent("blog"))
        store.projects = [shop, blog]
        store.select(shop)
        return (store, shop, blog)
    }

    private func start(_ command: String, name: String? = nil) -> TerminalStart {
        TerminalStart(line: command, banner: "", name: name, script: nil)
    }

    @MainActor func testOneInTheBackgroundRunsAndLeavesTheScreenAlone() throws {
        let (store, shop, blog) = makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let first = try XCTUnwrap(terminals.open(in: shop, takeFocus: false)), tab = try XCTUnwrap(terminals.tab(of: first)).id
        terminals.isVisible = false

        let made = root.appendingPathComponent("made")
        let beside = try XCTUnwrap(terminals.open(start("echo done > made; sleep 30", name: "Task"), in: shop, directory: root, background: true))
        XCTAssertEqual([terminals.selectedID, terminals.shownTab(in: shop)?.id], [tab, tab])
        XCTAssertFalse(terminals.isVisible)
        XCTAssertFalse(beside.wantsFocus)
        XCTAssertEqual(beside.displayTitle, "Task")
        XCTAssertTrue(terminals.listShown, "its row is there")
        // Nobody looked at it, and it ran.
        let end = Date().addingTimeInterval(10)
        while !FileManager.default.fileExists(atPath: made.path), Date() < end { RunLoop.main.run(until: Date().addingTimeInterval(0.02)) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: made.path))

        // In another project, whose tabs from last time open with it: the one used last there stays that.
        terminals.pendingTabs = [SavedTerminalTab(project: blog.key, directory: blog.url.path, active: true), SavedTerminalTab(project: blog.key, directory: root.path, active: false)]
        _ = try XCTUnwrap(terminals.open(start("sleep 30"), in: blog, directory: blog.url, background: true))
        XCTAssertEqual(terminals.sessions(for: blog).count, 3)
        XCTAssertEqual(terminals.active(for: blog)?.directory.path, blog.url.path)
        XCTAssertFalse(terminals.active(for: blog)?.isStarted ?? true, "the one from last time, still to start")
        XCTAssertEqual([store.currentProject?.id, terminals.shownTab(in: shop)?.projectID], [shop.id, shop.id])
        XCTAssertFalse(terminals.isVisible)

        // Without that it is the tab that shows, with the keyboard.
        let front = try XCTUnwrap(terminals.open(start("sleep 30"), in: shop, directory: root, background: false))
        XCTAssertEqual(terminals.shown(in: shop)?.id, front.id)
        XCTAssertTrue(front.wantsFocus && terminals.isVisible)
        let quiet = try XCTUnwrap(terminals.open(start("sleep 30"), in: shop, directory: root, background: false, takeFocus: false))
        XCTAssertFalse(quiet.wantsFocus, "a dialog has the keyboard")
    }

    /// Tabs in folders of no project are listed with the project on screen, as there is no other way to them; the home
    /// folder's bring no list, as before (#76).
    @MainActor func testTabsInFoldersOfNoProjectAreListed() throws {
        let (store, shop, _) = makeStore()
        let terminals = store.terminals, notes = root.appendingPathComponent("notes")
        defer { terminals.terminateAll() }
        _ = try XCTUnwrap(terminals.open(in: shop, takeFocus: false))
        let home = try XCTUnwrap(terminals.openHome(takeFocus: false))
        XCTAssertFalse(terminals.listShown, "the home folder's")
        terminals.close(home)

        let task = try XCTUnwrap(terminals.open(start("sleep 30"), in: nil, directory: notes, background: true))
        XCTAssertNil(task.projectID)
        XCTAssertTrue(terminals.listShown)
        XCTAssertNotEqual(terminals.shown(in: shop)?.id, task.id)
        terminals.select(number: 2)
        XCTAssertEqual(terminals.shown(in: shop)?.id, task.id)

        // Alone it needs no list while it shows, and needs one when it does not.
        let own = try XCTUnwrap(terminals.sessions(for: shop).first)
        terminals.close(own)
        XCTAssertEqual(terminals.shown(in: shop)?.id, task.id)
        XCTAssertFalse(terminals.listShown)
        store.select(store.projects[1])
        XCTAssertNil(terminals.shown(in: store.currentProject))
        XCTAssertTrue(terminals.listShown)
    }
}
