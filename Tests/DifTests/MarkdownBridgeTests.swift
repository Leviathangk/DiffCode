import AppKit
import XCTest
@testable import DifKit

/// The rendered view of a Markdown file is a second view of the text the viewer edits (#42): what is typed in it
/// is undone, saved and compared like anything typed in the code view, and the file is never rewritten by it.
final class MarkdownBridgeTests: XCTestCase {
    private let fm = FileManager.default
    private var root: URL!
    private var defaultsName = ""

    override func setUpWithError() throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-md-\(UUID().uuidString)").resolvingSymlinksInPath()
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        defaultsName = ownDefaultsName()
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "core.autocrlf", "false")
    }

    override func tearDownWithError() throws {
        try? fm.removeItem(at: root)
    }

    private func write(_ path: String, _ text: String) throws {
        let url = root.appendingPathComponent(path)
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func read(_ path: String) throws -> String {
        String(decoding: try Data(contentsOf: root.appendingPathComponent(path)), as: UTF8.self)
    }

    /// A small picture of one colour.
    private func writePicture(_ path: String, red: Bool) throws {
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 4, pixelsHigh: 4, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                   isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let color = red ? NSColor(deviceRed: 1, green: 0, blue: 0, alpha: 1) : NSColor(deviceRed: 0, green: 0, blue: 1, alpha: 1)
        for x in 0..<4 { for y in 0..<4 { rep.setColor(color, atX: x, y: y) } }
        let url = root.appendingPathComponent(path)
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
    }

    private func gitOutput(_ arguments: String...) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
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

    /// The viewer with both of its views in a window that is never shown.
    @MainActor
    private final class Harness {
        let window: NSWindow
        let viewer = ViewerModel()
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 500, height: 600))
        let markdown: MarkdownView
        var text: MarkdownTextView { markdown.textView }
        var canvas: CodeCanvasView { container.canvas }
        var toasts: [String] = []

        init(defaults: String) {
            let settings = Settings(defaults: UserDefaults(suiteName: defaults)!)
            viewer.settings = settings
            markdown = MarkdownView(theme: MarkdownTheme(dark: true), metrics: MarkdownMetrics(codeSize: 12, codeFamily: nil))
            markdown.frame = NSRect(x: 500, y: 0, width: 500, height: 600)
            let content = NSView(frame: NSRect(x: 0, y: 0, width: 1000, height: 600))
            content.addSubview(container)
            content.addSubview(markdown)
            window = NSWindow(contentRect: content.frame, styleMask: [.borderless], backing: .buffered, defer: true)
            window.isReleasedWhenClosed = false
            window.contentView = content
            content.layoutSubtreeIfNeeded()
            viewer.onToast = { [weak self] in self?.toasts.append($0) }
            viewer.attach(container)
        }

        func open(_ request: DiffRequest) async throws {
            viewer.open(request)
            for _ in 0..<400 where viewer.isLoading || viewer.document == nil { try await Task.sleep(nanoseconds: 10_000_000) }
            XCTAssertFalse(viewer.isLoading)
            if viewer.markdownMode != nil, viewer.markdownView == nil { viewer.attachMarkdown(markdown) }
            markdown.layoutSubtreeIfNeeded()
        }

        func focusRendered() { window.makeFirstResponder(text) }

        func type(_ string: String) {
            for character in string { text.insertText(String(character), replacementRange: NSRange(location: NSNotFound, length: 0)) }
        }

        /// The caret after the first place `needle` is found.
        func caret(after needle: String) {
            let range = (text.source as NSString).range(of: needle)
            XCTAssertNotEqual(range.location, NSNotFound, needle)
            text.setSelectedRange(NSRange(location: NSMaxRange(range), length: 0))
        }

        var lines: [String] { viewer.editor?.buffer.lines ?? [] }

        deinit { MainActor.assumeIsolated { window.close() } }
    }

    private func file(_ path: String) -> DiffRequest { DiffRequest(root: root, path: path, source: .file) }

    @MainActor
    func testAMarkdownFileOpensAsItReadsAndOtherFilesDoNot() async throws {
        try write("notes.md", "# Title\n\nSome *text*.\n")
        try write("code.swift", "let a = 1\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(file("notes.md"))
        XCTAssertEqual(h.viewer.markdownMode, .rendered)
        XCTAssertEqual(h.text.source, "# Title\n\nSome *text*.")
        XCTAssertTrue(h.text.isEditable)
        try await h.open(file("code.swift"))
        XCTAssertNil(h.viewer.markdownMode)
    }

    @MainActor
    func testTheChoiceOfViewIsKeptForFilesAndForDiffsApart() async throws {
        try write("notes.md", "one\n")
        try git("add", ".")
        try git("commit", "-q", "-m", "first")
        try write("notes.md", "one\ntwo\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(DiffRequest(root: root, path: "notes.md", kind: .modified, source: .worktree(base: "HEAD")))
        XCTAssertEqual(h.viewer.markdownMode, .source, "a diff opens as the diff")
        h.viewer.setMarkdownMode(.split)
        XCTAssertEqual(Settings(defaults: UserDefaults(suiteName: defaultsName)!).markdownDiffView, "split")
        XCTAssertEqual(Settings(defaults: UserDefaults(suiteName: defaultsName)!).markdownFileView, "rendered")
        h.viewer.attachMarkdown(h.markdown)
        XCTAssertEqual(h.text.changes, [MarkdownChange(lines: 1..<2, kind: .added)], "what changed is marked beside the text")
    }

    /// The pictures of a commit's version are the commit's, read with git, whatever the working tree has now.
    @MainActor
    func testACommitsVersionShowsTheCommitsPictures() async throws {
        try writePicture("docs/img/dot.png", red: true)
        try write("docs/notes.md", "# Notes\n\n![dot](img/dot.png)\n")
        try git("add", ".")
        try git("commit", "-q", "-m", "first")
        let hash = try gitOutput("rev-parse", "HEAD")
        try writePicture("docs/img/dot.png", red: false)
        let h = Harness(defaults: defaultsName)
        h.viewer.settings.markdownDiffView = "rendered"
        try await h.open(DiffRequest(root: root, path: "docs/notes.md", kind: .added, source: .commit(hash: hash, parent: nil)))
        XCTAssertEqual(h.viewer.markdownMode, .rendered)
        // Read in the background, it takes the place of its name once it is here.
        func picture() -> URL? {
            var found: URL?
            h.text.textStorage?.enumerateAttribute(.markdownBox, in: NSRange(location: 0, length: h.text.textStorage?.length ?? 0)) { value, _, stop in
                if let box = value as? MarkdownBox, case .image(let url) = box.content {
                    found = url
                    stop.pointee = true
                }
            }
            return found
        }
        for _ in 0..<300 where picture() == nil { try await Task.sleep(nanoseconds: 10_000_000) }
        let url = try XCTUnwrap(picture())
        XCTAssertNotEqual(url.standardizedFileURL.path, root.appendingPathComponent("docs/img/dot.png").standardizedFileURL.path)
        let rep = try XCTUnwrap(NSBitmapImageRep(data: try Data(contentsOf: url)))
        let color = try XCTUnwrap(rep.colorAt(x: 1, y: 1))
        XCTAssertGreaterThan(color.redComponent, 0.9)
        XCTAssertLessThan(color.blueComponent, 0.1)
    }

    @MainActor
    func testTypingInTheRenderedViewIsTypingInTheFile() async throws {
        try write("notes.md", "# Title\n\nSome text.\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(file("notes.md"))
        h.focusRendered()
        h.caret(after: "Some")
        h.type(" new")
        XCTAssertEqual(h.lines, ["# Title", "", "Some new text."])
        XCTAssertTrue(h.viewer.isDirty)
        XCTAssertTrue(h.viewer.saveEdits())
        XCTAssertEqual(try read("notes.md"), "# Title\n\nSome new text.\n")
        XCTAssertFalse(h.viewer.isDirty)
    }

    @MainActor
    func testARunOfTypingIsOneStepToUndoAndTheCaretComesBack() async throws {
        try write("notes.md", "First line.\n\nSecond line.\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(file("notes.md"))
        h.focusRendered()
        h.caret(after: "First")
        h.type("abc")
        XCTAssertEqual(h.lines.first, "Firstabc line.")
        // The caret goes elsewhere, and then more is typed: another step.
        h.caret(after: "Second")
        h.type("xy")
        XCTAssertEqual(h.lines, ["Firstabc line.", "", "Secondxy line."])

        h.canvas.undoTyping()
        XCTAssertEqual(h.text.source, "Firstabc line.\n\nSecond line.")
        XCTAssertEqual(h.text.selectedRange(), NSRange(location: 22, length: 0), "where the typing started")
        h.canvas.undoTyping()
        XCTAssertEqual(h.text.source, "First line.\n\nSecond line.")
        XCTAssertEqual(h.text.selectedRange(), NSRange(location: 5, length: 0))
        XCTAssertFalse(h.canvas.canUndoTyping)
        h.canvas.redoTyping()
        XCTAssertEqual(h.text.source, "Firstabc line.\n\nSecond line.")
        XCTAssertEqual(h.text.selectedRange(), NSRange(location: 8, length: 0))
    }

    @MainActor
    func testReturnInAListIsOneChangeOfTheFile() async throws {
        try write("list.md", "- one\n- two\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(file("list.md"))
        h.focusRendered()
        h.caret(after: "one")
        h.text.insertNewline(nil)
        h.type("x")
        XCTAssertEqual(h.lines, ["- one", "- x", "- two"])
        h.canvas.undoTyping()
        h.canvas.undoTyping()
        XCTAssertEqual(h.lines, ["- one", "- two"])
        XCTAssertEqual(h.text.source, "- one\n- two")
    }

    @MainActor
    func testNothingButWhatWasTypedChangesInTheFile() async throws {
        // Line endings of another system, no line break at the end, spaces at line ends, a table written unevenly,
        // markers of several kinds: all of it stays as it is.
        let original = "Title\r\n=====\r\n\r\n* one  \r\n+ two\r\n\r\n|a|b|\r\n|-|:-:|\r\n| 1 |2|\r\n\r\n__bold__ and *it*\r\nlast"
        try write("odd.md", original)
        let h = Harness(defaults: defaultsName)
        try await h.open(file("odd.md"))
        h.focusRendered()
        h.caret(after: "two")
        h.type("!")
        XCTAssertTrue(h.viewer.saveEdits())
        XCTAssertEqual(try read("odd.md"), original.replacingOccurrences(of: "+ two", with: "+ two!"))
    }

    @MainActor
    func testAFileChangedByAnotherProgramShowsAtOnceAndKeepsTheCaretInItsText() async throws {
        try write("notes.md", "alpha\n\nbeta\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(file("notes.md"))
        h.focusRendered()
        h.caret(after: "bet")
        // An agent in the terminal writes the file.
        let data = Data("alpha\n\nnew line\n\nbeta\n".utf8)
        try data.write(to: root.appendingPathComponent("notes.md"))
        h.viewer.takeDiskVersion(data)
        XCTAssertEqual(h.text.source, "alpha\n\nnew line\n\nbeta")
        XCTAssertEqual(h.text.selectedRange(), NSRange(location: 20, length: 0), "still after “bet”")
    }

    @MainActor
    func testTheSameFileReadAgainKeepsTheCaretInItsText() async throws {
        try write("notes.md", "one\n")
        try git("add", ".")
        try git("commit", "-q", "-m", "first")
        try write("notes.md", "one\n\ntwo\n")
        let h = Harness(defaults: defaultsName)
        let request = DiffRequest(root: root, path: "notes.md", kind: .modified, source: .worktree(base: "HEAD"))
        try await h.open(request)
        h.viewer.setMarkdownMode(.rendered)
        h.viewer.attachMarkdown(h.markdown)
        h.focusRendered()
        h.caret(after: "tw")
        // Committed: what it is compared with moved, and the file is read again.
        try git("commit", "-q", "-am", "second")
        h.viewer.reload()
        for _ in 0..<400 where h.viewer.isLoading { try await Task.sleep(nanoseconds: 10_000_000) }
        XCTAssertEqual(h.text.changes, [], "nothing is changed any more")
        XCTAssertEqual(h.text.selectedRange(), NSRange(location: 7, length: 0), "still after “tw”")
        try write("other.md", "other\n")
        try await h.open(file("other.md"))
        XCTAssertEqual(h.text.source, "other")
        try await h.open(request)
        XCTAssertEqual(h.text.selectedRange(), NSRange(location: 0, length: 0), "another file came between: it starts again")
    }

    @MainActor
    func testTypingInTheCodeViewShowsInTheRenderedOne() async throws {
        try write("notes.md", "alpha\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(file("notes.md"))
        h.viewer.setMarkdownMode(.split)
        h.window.makeFirstResponder(h.canvas)
        h.canvas.placeCaret(line: 0, column: 5)
        h.canvas.insertText("!", replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(h.lines, ["alpha!"])
        XCTAssertEqual(h.text.source, "alpha!")
    }

    @MainActor
    func testACommittedVersionCannotBeTypedIn() async throws {
        try write("notes.md", "one\n")
        try git("add", ".")
        try git("commit", "-q", "-m", "first")
        try write("notes.md", "one\ntwo\n")
        try git("commit", "-q", "-am", "second")
        let h = Harness(defaults: defaultsName)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["rev-parse", "HEAD", "HEAD~1"]
        process.currentDirectoryURL = root
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        process.waitUntilExit()
        let hashes = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).split(separator: "\n").map(String.init)
        try await h.open(DiffRequest(root: root, path: "notes.md", kind: .modified, source: .commit(hash: hashes[0], parent: hashes[1])))
        h.viewer.setMarkdownMode(.rendered)
        h.viewer.attachMarkdown(h.markdown)
        XCTAssertEqual(h.text.source, "one\ntwo")
        XCTAssertFalse(h.text.isEditable)
    }
}
