import XCTest
@testable import DifKit

/// A project's scripts and ▶ beside a script file's first line (#121).
final class ProjectScriptsTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("scripts-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: folder) }

    // MARK: Files

    func testWhatRunsAFile() {
        let of = { (path: String, line: String) in ScriptCommand.interpreter(path: path, firstLine: line) }
        XCTAssertEqual(of("build.sh", "echo hi"), ["bash"])
        XCTAssertEqual(of("build.sh", "#!/bin/sh -e"), ["/bin/sh", "-e"], "a .sh file names its shell")
        XCTAssertEqual(of("build.sh", "#!/usr/bin/env zsh"), ["/usr/bin/env", "zsh"])
        XCTAssertEqual(of("build.sh", "#!/usr/bin/make -f"), ["bash"])
        XCTAssertEqual(of("a/b.BASH", ""), ["bash"])
        XCTAssertEqual(of("b.zsh", "#!/bin/bash"), ["zsh"])
        XCTAssertEqual(of("tool.py", "#!/usr/bin/python"), ["python3"])
        XCTAssertEqual(of("bin/deploy", "#!/usr/bin/env -S node --no-warnings\r"), ["/usr/bin/env", "-S", "node", "--no-warnings"])
        XCTAssertNil(of("bin/deploy", "deploy"))
        XCTAssertNil(of("main.rs", "#![allow(dead_code)]"), "Rust, not a script")
        XCTAssertNil(of("build.ps1", "Write-Host hi"), "Windows' own scripts run only there")
        XCTAssertNil(of("build.bat", "@echo off"))
        XCTAssertNil(of("main.swift", ""))
    }

    func testTheLineForAFile() {
        XCTAssertEqual(ScriptCommand.fileLine(path: "scripts/build.sh", firstLine: ""), "bash ./scripts/build.sh")
        XCTAssertEqual(ScriptCommand.fileLine(path: "my tools/it's 报告.py", firstLine: ""), "python3 './my tools/it'\"'\"'s 报告.py'")
        XCTAssertEqual(ScriptCommand.fileLine(path: "-x.sh", firstLine: "#!/bin/sh"), "if [ -x ./-x.sh ]; then ./-x.sh; else /bin/sh ./-x.sh; fi")
        XCTAssertNil(ScriptCommand.fileLine(path: "a.txt", firstLine: "hi"))
    }

    // MARK: Lines, run for real

    /// What `sh` prints for `line`, run in the test's folder.
    private func run(_ line: String) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", line]
        process.currentDirectoryURL = folder
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        try process.run()
        let said = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(decoding: said, as: UTF8.self).replacingOccurrences(of: "\u{1B}]2;\(ScriptCommand.overTitle)\u{7}", with: "<over>")
    }

    /// In place of the shell that comes after: it says that its turn came.
    private let after = Shell.Launch(executable: "/bin/echo", arguments: ["then", "a shell"], login: false)

    func testAFileRunsWithAnyNameAndAShellComesAfter() throws {
        let name = "it's \"报告\" $HOME `x`;.sh"
        let file = folder.appendingPathComponent(name)
        try "#!/bin/sh\nprintf '%s|' \"$0\" ran; exit 3\n".write(to: file, atomically: true, encoding: .utf8)
        let line = ScriptCommand.localLine(file: try XCTUnwrap(ScriptCommand.fileLine(path: name, firstLine: "#!/bin/sh")), shell: after)
        XCTAssertEqual(try run(line), "./\(name)|ran|<over>then a shell\n", "not a program itself: through its interpreter")
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
        XCTAssertEqual(try run(line), "./\(name)|ran|<over>then a shell\n")
    }

    func testACommandIsReadByTheShellOfTheTerminals() throws {
        let command = "for w in \"it's\" '$HOME'; do printf '%s,' \"$w\"; done; false"
        var shell = Shell.Launch(executable: "/bin/zsh", arguments: ["-l"], login: false)
        var line = ScriptCommand.localLine(command: command, shell: shell)
        XCTAssertTrue(line.contains("; /bin/zsh -c 'for w in "), line)
        XCTAssertTrue(line.hasSuffix("; exec /bin/zsh -l"), line)
        // A program that takes no command of ours comes after all the same.
        shell = after
        line = ScriptCommand.localLine(command: command, shell: shell)
        XCTAssertTrue(line.contains("; /bin/sh -c 'for w in "), line)
        XCTAssertEqual(try run(line), "it's,$HOME,<over>then a shell\n")
    }

    func testOverSSHItRunsInTheProjectsFolderThere() throws {
        let there = folder.appendingPathComponent("it's there")
        try FileManager.default.createDirectory(at: there, withIntermediateDirectories: true)
        let target = SSHTarget(user: "me", host: "server", port: 2222)
        // A computer of our own in the place of ssh: what it is given after the destination, run by a shell.
        let fake = folder.appendingPathComponent("ssh")
        try "#!/bin/sh\nfor last; do :; done\nSHELL='\(folder.path)/login' exec /bin/sh -c \"$last\"\n".write(to: fake, atomically: true, encoding: .utf8)
        // Its login shell: runs what follows `-l -c`, or says that it is there.
        try "#!/bin/sh\n[ \"$2\" = -c ] && exec /bin/sh -c \"$3\"\necho \"login $*\"\n".write(to: folder.appendingPathComponent("login"), atomically: true, encoding: .utf8)
        for name in ["ssh", "login"] {
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: folder.appendingPathComponent(name).path)
        }
        let local = { (line: String) -> String in
            XCTAssertTrue(line.hasPrefix("exec /usr/bin/ssh "), line)
            XCTAssertTrue(line.contains(" -t -p 2222 me@server "), line)
            return line.replacingOccurrences(of: "exec /usr/bin/ssh ", with: "exec '\(fake.path)' ")
        }
        let command = ScriptCommand.remoteLine(command: "basename \"$PWD\"; echo 'it'\\''s'", target: target, directory: there.path)
        XCTAssertEqual(try run(local(command)), "it's there\nit's\n<over>login -l\n")

        try "basename \"$0\"\n".write(to: there.appendingPathComponent("my build.sh"), atomically: true, encoding: .utf8)
        let file = ScriptCommand.remoteLine(file: try XCTUnwrap(ScriptCommand.fileLine(path: "my build.sh", firstLine: "")), target: target, directory: there.path)
        XCTAssertEqual(try run(local(file)), "my build.sh\n<over>login -l\n")
        // The folder is gone: nothing runs, the shell comes all the same.
        let gone = ScriptCommand.remoteLine(command: "echo ran", target: target, directory: there.path + "/gone")
        XCTAssertEqual(try run(local(gone)), "login -l\n")
    }

    // MARK: The tab

    /// Real shells: run again, a script takes the tab of its last run once that is over and nothing else runs there, and
    /// only then (#153). Over SSH, what runs is out of sight: a terminal typed in since is left alone.
    @MainActor func testRunAgainAScriptTakesTheTabOfARunThatIsOver() throws {
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let shop = Project(url: folder), far = Project(url: try XCTUnwrap(URL(string: "ssh://tester@example.com/srv/app")))
        store.projects = [shop, far]
        store.selectedProjectID = shop.id
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let shell = Shell.Launch(executable: "/bin/sh", arguments: [], login: false)
        func run(_ command: String, _ script: String = "script Dev", in project: Project? = nil) throws -> TerminalSession {
            terminals.run(TerminalStart(line: ScriptCommand.localLine(command: command, shell: shell), banner: "", name: "Dev", script: script),
                          in: project ?? shop)
            let session = try XCTUnwrap(terminals.sessions.last)
            session.startIfNeeded()
            return session
        }
        func wait(_ what: String, line: UInt = #line, until done: () -> Bool) {
            for _ in 0..<200 where !done() { RunLoop.main.run(until: Date().addingTimeInterval(0.05)) }
            XCTAssertTrue(done(), what, line: line)
        }
        func tab(_ session: TerminalSession) -> UUID? { terminals.tab(of: session)?.id }

        let first = try run("/bin/sleep 0.4"), second = try run("/bin/sleep 0.4")
        XCTAssertEqual(terminals.openTabs.count, 2, "the first still runs")
        wait("both are over") { first.canRunAgain("script Dev") && second.canRunAgain("script Dev") }
        XCTAssertEqual(second.title, "", "not for the user to read")
        XCTAssertFalse(second.canRunAgain("file Dev"))
        // Something else runs in the tab on screen: the other one.
        let (rowOfFirst, rowOfSecond) = (tab(first), tab(second))
        second.view.send(txt: "cat\n")
        wait("cat runs") { second.hasForegroundJob }
        let third = try run("/bin/sleep 0.1")
        XCTAssertEqual(tab(third), rowOfFirst)
        XCTAssertEqual(terminals.openTabs.map(\.id), [rowOfFirst, rowOfSecond], "each where it was")
        XCTAssertTrue(first.hasEnded)
        XCTAssertFalse(terminals.sessions.contains { $0 === first })
        XCTAssertEqual(terminals.selectedID, rowOfFirst)
        XCTAssertFalse(second.hasEnded)
        // Back at the prompt, that tab will do again; the one on screen goes before it.
        second.view.send(txt: "\u{4}")
        wait("both are free") { third.canRunAgain("script Dev") && second.canRunAgain("script Dev") }
        terminals.focus(second)
        let fourth = try run("/bin/sleep 0.1")
        XCTAssertEqual(tab(fourth), rowOfSecond)
        // Another script has a tab of its own.
        _ = try run("/bin/sleep 0.1", "script Build")
        XCTAssertEqual(terminals.openTabs.count, 3)

        let there = try run("/bin/sleep 0.2", in: far)
        there.view.send(txt: "\u{3}")
        wait("over there too") { there.canRunAgain("script Dev") }
        // What the terminal answers a program by itself is nobody's typing.
        there.view.getTerminal().sendResponse(text: "\u{1B}[1;1R")
        XCTAssertTrue(there.canRunAgain("script Dev"))
        let again = try run("/bin/sleep 0.2", in: far)
        XCTAssertTrue(there.hasEnded)
        wait("over again") { again.canRunAgain("script Dev") }
        again.view.send(txt: "top\n")
        XCTAssertFalse(again.canRunAgain("script Dev"))
        _ = try run("/bin/sleep 0.2", in: far)
        XCTAssertFalse(again.hasEnded)
        XCTAssertEqual(terminals.openTabs.count, 5)
    }

    // MARK: The store

    @MainActor func testScriptsAreSavedAndReadBack() throws {
        let name = "scripts-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let scripts = [ProjectScript(name: "Dev server", command: "npm run dev"), ProjectScript(name: "测试", command: "echo \"a=b\" && ./it's")]
        let settings = Settings(defaults: defaults)
        XCTAssertEqual(settings.projectScripts, [:])
        settings.projectScripts = ["/code/shop": scripts, "ssh://me@server/srv/app": [scripts[0]]]
        settings.save()
        XCTAssertEqual(Settings(defaults: defaults).projectScripts, settings.projectScripts)
    }

    /// As saved before there were scripts for every project (#136): they are the project's still.
    @MainActor func testTheScriptsOfEveryProjectAreKeptOnce() throws {
        let name = "scripts-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let dev = ProjectScript(name: "Dev server", command: "npm run dev")
        defaults.set(["/code/shop": [dev.plist]], forKey: "projectScripts")
        let settings = Settings(defaults: defaults)
        XCTAssertEqual(settings.projectScripts, ["/code/shop": [dev]])
        XCTAssertEqual(settings.globalScripts, [])
        settings.globalScripts = [ProjectScript(name: "拉取", command: "git pull"), ProjectScript(name: "A", command: "a")]
        settings.save()
        let read = Settings(defaults: defaults)
        XCTAssertEqual(read.globalScripts, settings.globalScripts)
        XCTAssertEqual(read.projectScripts, ["/code/shop": [dev]])
    }

    @MainActor func testAWorktreeHasItsRepositorysScripts() {
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let shop = Project(url: folder.appendingPathComponent("shop")), feature = Project(url: folder.appendingPathComponent("elsewhere/feature"))
        feature.worktreeOf = shop.id
        store.projects = [shop, feature]
        let before = store.settings.projectScripts, everyones = store.settings.globalScripts
        defer { (store.settings.projectScripts, store.settings.globalScripts) = (before, everyones) }
        store.settings.globalScripts = []
        store.settings.projectScripts[shop.key] = [ProjectScript(name: "Test", command: "make test")]
        XCTAssertEqual(store.scripts(of: feature).map(\.name), ["Test"])
        XCTAssertEqual(store.scriptsOwner(of: feature), shop.key)
        XCTAssertTrue(store.canRunScripts(in: feature))

        // One in the list without its repository: git's folder of it says whose it is.
        let of = { (path: String) in AppStore.mainRepository(gitDirectory: URL(fileURLWithPath: path)) }
        XCTAssertEqual(of("/code/shop/.git/worktrees/feature"), "/code/shop")
        XCTAssertEqual(of("/code/shop.git/worktrees/feature"), "/code/shop.git")
        XCTAssertNil(of("/code/shop/.git"))
        XCTAssertNil(of("/code/app/.git/modules/lib"), "a submodule has scripts of its own")
    }

    @MainActor func testScriptsAreAddedMovedAndDeletedInTheirWindow() throws {
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let project = Project(url: folder.appendingPathComponent("shop"))
        store.projects = [project]
        let before = store.settings.projectScripts, everyones = store.settings.globalScripts
        defer {
            (store.settings.projectScripts, store.settings.globalScripts) = (before, everyones)
            store.settings.save()
        }
        store.settings.globalScripts = []
        let names = { store.scripts(of: project).map(\.name) }
        func add(_ name: String, _ command: String) throws {
            store.answerDialogAlternate()
            try XCTUnwrap(store.dialog?.onAnswer)(.init(text: name, choice: ScriptScope.thisProject.rawValue, option: false, secondText: command))
        }
        store.editScripts(of: project)
        XCTAssertEqual(store.dialog?.items.count, 0)
        try add("Build", "make")
        try add("Dev", " npm run dev ")
        try add("Test", "make test")
        XCTAssertEqual(store.dialog?.items.dropFirst().map(\.detail), ["make", "npm run dev", "make test"], "the list comes back, under a heading")
        XCTAssertNotNil(AppStore.scriptNameProblem("Dev ", taken: names()))
        XCTAssertNotNil(AppStore.scriptNameProblem(" ", taken: []))
        XCTAssertNil(AppStore.scriptNameProblem("Deploy", taken: names()))

        store.answerDialogItemAction(item: 1, action: 1)
        XCTAssertEqual(names(), ["Build", "Dev", "Test"], "the first one can't go up")
        store.answerDialogItemAction(item: 3, action: 1)
        XCTAssertEqual(names(), ["Build", "Test", "Dev"])
        store.answerDialogItemAction(item: 1, action: 2)
        XCTAssertEqual(names(), ["Test", "Build", "Dev"])
        store.answerDialogItemAction(item: 2, action: 3)
        XCTAssertEqual(store.dialog?.choice, ScriptScope.thisProject.rawValue, "as it is")
        try XCTUnwrap(store.dialog?.onAnswer)(.init(text: "Package", choice: ScriptScope.thisProject.rawValue, option: false, secondText: "make dist"))
        XCTAssertEqual(store.scripts(of: project)[1], ProjectScript(name: "Package", command: "make dist"))
        XCTAssertEqual(store.scriptCommands.map(\.id), [], "no project on screen")
        store.selectedProjectID = project.id
        XCTAssertEqual(store.scriptCommands.count, 3)
        for _ in 0..<3 { store.answerDialogItemAction(item: 1, action: 4) }
        XCTAssertEqual(names(), [])
        XCTAssertNil(store.settings.projectScripts[project.key])
    }

    /// All projects or this one only (#136): new ones are for all, and each kind has its own order.
    @MainActor func testAScriptIsForEveryProjectUnlessSaidOtherwise() throws {
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let shop = Project(url: folder.appendingPathComponent("shop")), blog = Project(url: folder.appendingPathComponent("blog"))
        store.projects = [shop, blog]
        let before = store.settings.projectScripts, everyones = store.settings.globalScripts
        defer {
            (store.settings.projectScripts, store.settings.globalScripts) = (before, everyones)
            store.settings.save()
        }
        store.settings.globalScripts = []
        store.settings.projectScripts[shop.key] = [ProjectScript(name: "Dev", command: "npm run dev")]
        let names = { (project: Project) in store.scripts(of: project).map(\.name) }
        func answer(_ name: String, _ command: String, _ scope: ScriptScope? = nil) throws {
            let dialog = try XCTUnwrap(store.dialog)
            try XCTUnwrap(dialog.onAnswer)(.init(text: name, choice: scope?.rawValue ?? dialog.choice, option: false, secondText: command))
        }
        store.editScripts(of: shop)
        for (name, command) in [("Pull", "git pull"), ("Log", "git log -5")] {
            store.answerDialogAlternate()
            XCTAssertEqual(store.dialog?.choices.map(\.title), ScriptScope.allCases.map(\.title))
            try answer(name, command)
        }
        XCTAssertEqual(names(shop), ["Dev", "Pull", "Log"], "its own first")
        XCTAssertEqual(names(blog), ["Pull", "Log"])
        XCTAssertEqual(store.dialog?.items.map(\.isHeader), [true, false, true, false, false])
        store.answerDialogAlternate()
        XCTAssertNotNil(store.dialog?.input?.problem("Dev"), "one name for one script in the menu, whichever kind it is")
        XCTAssertNotNil(store.dialog?.input?.problem("Pull"))
        store.answerDialog(confirmed: false)

        store.answerDialogItemAction(item: 3, action: 1)
        XCTAssertEqual(names(blog), ["Pull", "Log"], "the first of its kind")
        store.answerDialogItemAction(item: 4, action: 1)
        XCTAssertEqual(names(shop), ["Dev", "Log", "Pull"])

        // The project's own for all of them, and one of theirs for this project only.
        store.answerDialogItemAction(item: 1, action: 3)
        try answer("Dev", "npm run dev", .everyProject)
        XCTAssertEqual(names(blog), ["Log", "Pull", "Dev"])
        XCTAssertNil(store.settings.projectScripts[shop.key])
        store.answerDialogItemAction(item: 1, action: 3)
        try answer("Log here", "git log -5", .thisProject)
        XCTAssertEqual(names(shop), ["Log here", "Pull", "Dev"])
        XCTAssertEqual(names(blog), ["Pull", "Dev"])

        store.answerDialogItemAction(item: 3, action: 4)
        XCTAssertEqual(names(blog), ["Dev"])
        try XCTUnwrap(store.toastAction).handler()
        XCTAssertEqual(names(blog), ["Pull", "Dev"], "undone for every project")
        store.selectedProjectID = shop.id
        XCTAssertEqual(store.scriptCommands.count, 3)
        XCTAssertEqual(Set(store.scriptCommands.map(\.id)).count, 3)
        XCTAssertFalse(store.canRunScripts(in: Project(url: URL(projectKey: "ssh://tester@example.com/E:/work/app"))))
    }

    // MARK: ▶

    private final class Recorder: CodeCanvasDelegate {
        var runs = 0
        func canvasDidRequestRun(_ canvas: CodeCanvasView) { runs += 1 }
        func canvasDidRequestExit(_ canvas: CodeCanvasView) {}
        func canvasContextMenu(_ canvas: CodeCanvasView) -> NSMenu? { nil }
        func canvasDidMagnify(_ canvas: CodeCanvasView, by delta: CGFloat) {}
        func canvas(_ canvas: CodeCanvasView, revertHunk index: Int) {}
        func canvas(_ canvas: CodeCanvasView, resolveConflict index: Int, choice: ConflictChoice) {}
        func canvas(_ canvas: CodeCanvasView, toggleCommitHunk index: Int) {}
        func canvasDidEdit(_ canvas: CodeCanvasView) {}
        func canvas(_ canvas: CodeCanvasView, hoverAnnotation entry: LineAnnotations.Entry?, anchor: CGPoint) {}
        func canvas(_ canvas: CodeCanvasView, openAnnotation entry: LineAnnotations.Entry) {}
        func canvas(_ canvas: CodeCanvasView, didMoveDividerTo fraction: CGFloat?) {}
    }

    @MainActor func testTheMarkRunsTheFileAndLeavesTheGutterItsOwnClicks() throws {
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 900, height: 400))
        let window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = container
        container.layoutSubtreeIfNeeded()
        let recorder = Recorder(), canvas = container.canvas
        canvas.delegate = recorder
        // Its first line starts a block of code as well: ▶ and the fold arrow are side by side.
        let right = ["def main():"] + (0..<8).map { "    step(\($0))" } + ["main()"]
        for mode in [CodeCanvasView.Mode.sideBySide, .unified] {
            for path in [nil, "main.txt", "tools/main.py"] as [String?] {
                let doc = DiffDocument(left: TextBuffer(lines: ["old"] + right), right: TextBuffer(lines: right),
                                       hunks: [Hunk(leftStart: 0, leftCount: 1, rightStart: 0, rightCount: 0)],
                                       language: .detect(path: path ?? "main.py"))
                canvas.runnablePath = path
                container.show(doc, mode: mode, preserveScroll: false)
                canvas.flush()
                XCTAssertEqual(canvas.showsRun, path == "tools/main.py", "\(mode) \(path ?? "-")")
            }
            let rect = try XCTUnwrap(canvas.runRect)
            func click(_ point: CGPoint, releasedAt end: CGPoint? = nil) throws {
                for (type, at) in [(NSEvent.EventType.leftMouseDown, point), (.leftMouseUp, end ?? point)] {
                    let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: canvas.convert(at, to: nil), modifierFlags: [], timestamp: 0,
                                                                 windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
                    if type == .leftMouseDown { canvas.handleMouseDown(event) } else { canvas.handleMouseUp(event) }
                }
            }
            recorder.runs = 0
            try click(CGPoint(x: rect.midX, y: rect.midY))
            XCTAssertEqual(recorder.runs, 1)
            try click(CGPoint(x: rect.midX, y: rect.midY), releasedAt: CGPoint(x: rect.midX + 200, y: rect.midY + 60))
            XCTAssertEqual(recorder.runs, 1, "let go elsewhere, it does nothing")
            try click(CGPoint(x: rect.midX, y: rect.maxY + 3))
            XCTAssertEqual(recorder.runs, 1, "only the first line has it")
            XCTAssertTrue(canvas.foldedBlocks.isEmpty)
            let arrow = try XCTUnwrap(canvas.arrowPoint(line: 0, side: .right))
            XCTAssertFalse(rect.contains(arrow))
            try click(arrow)
            XCTAssertEqual(canvas.foldedBlocks.count, 1, "the fold arrow beside it still folds")
            XCTAssertEqual(recorder.runs, 1)
            try click(arrow)
        }
    }
}
