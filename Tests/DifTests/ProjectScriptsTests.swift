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
        return String(decoding: said, as: UTF8.self)
    }

    /// In place of the shell that comes after: it says that its turn came.
    private let after = Shell.Launch(executable: "/bin/echo", arguments: ["then", "a shell"], login: false)

    func testAFileRunsWithAnyNameAndAShellComesAfter() throws {
        let name = "it's \"报告\" $HOME `x`;.sh"
        let file = folder.appendingPathComponent(name)
        try "#!/bin/sh\nprintf '%s|' \"$0\" ran; exit 3\n".write(to: file, atomically: true, encoding: .utf8)
        let line = ScriptCommand.localLine(file: try XCTUnwrap(ScriptCommand.fileLine(path: name, firstLine: "#!/bin/sh")), shell: after)
        XCTAssertEqual(try run(line), "./\(name)|ran|then a shell\n", "not a program itself: through its interpreter")
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
        XCTAssertEqual(try run(line), "./\(name)|ran|then a shell\n")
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
        XCTAssertEqual(try run(line), "it's,$HOME,then a shell\n")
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
        XCTAssertEqual(try run(local(command)), "it's there\nit's\nlogin -l\n")

        try "basename \"$0\"\n".write(to: there.appendingPathComponent("my build.sh"), atomically: true, encoding: .utf8)
        let file = ScriptCommand.remoteLine(file: try XCTUnwrap(ScriptCommand.fileLine(path: "my build.sh", firstLine: "")), target: target, directory: there.path)
        XCTAssertEqual(try run(local(file)), "my build.sh\nlogin -l\n")
        // The folder is gone: nothing runs, the shell comes all the same.
        let gone = ScriptCommand.remoteLine(command: "echo ran", target: target, directory: there.path + "/gone")
        XCTAssertEqual(try run(local(gone)), "login -l\n")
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

    @MainActor func testAWorktreeHasItsRepositorysScripts() {
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let shop = Project(url: folder.appendingPathComponent("shop")), feature = Project(url: folder.appendingPathComponent("elsewhere/feature"))
        feature.worktreeOf = shop.id
        store.projects = [shop, feature]
        let before = store.settings.projectScripts
        defer { store.settings.projectScripts = before }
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
        let before = store.settings.projectScripts
        defer {
            store.settings.projectScripts = before
            store.settings.save()
        }
        let names = { store.scripts(of: project).map(\.name) }
        func add(_ name: String, _ command: String) throws {
            store.answerDialogAlternate()
            try XCTUnwrap(store.dialog?.onAnswer)(.init(text: name, choice: 0, option: false, secondText: command))
        }
        store.editScripts(of: project)
        XCTAssertEqual(store.dialog?.items.count, 0)
        try add("Build", "make")
        try add("Dev", " npm run dev ")
        try add("Test", "make test")
        XCTAssertEqual(store.dialog?.items.map(\.detail), ["make", "npm run dev", "make test"], "the list comes back")
        XCTAssertNotNil(AppStore.scriptNameProblem("Dev ", taken: names()))
        XCTAssertNotNil(AppStore.scriptNameProblem(" ", taken: []))
        XCTAssertNil(AppStore.scriptNameProblem("Deploy", taken: names()))

        store.answerDialogItemAction(item: 0, action: 1)
        XCTAssertEqual(names(), ["Build", "Dev", "Test"], "the first one can't go up")
        store.answerDialogItemAction(item: 2, action: 1)
        XCTAssertEqual(names(), ["Build", "Test", "Dev"])
        store.answerDialogItemAction(item: 0, action: 2)
        XCTAssertEqual(names(), ["Test", "Build", "Dev"])
        store.answerDialogItemAction(item: 1, action: 3)
        try XCTUnwrap(store.dialog?.onAnswer)(.init(text: "Package", choice: 0, option: false, secondText: "make dist"))
        XCTAssertEqual(store.scripts(of: project)[1], ProjectScript(name: "Package", command: "make dist"))
        XCTAssertEqual(store.scriptCommands.map(\.id), [], "no project on screen")
        store.selectedProjectID = project.id
        XCTAssertEqual(store.scriptCommands.count, 3)
        for _ in 0..<3 { store.answerDialogItemAction(item: 0, action: 4) }
        XCTAssertEqual(names(), [])
        XCTAssertNil(store.settings.projectScripts[project.key])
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
