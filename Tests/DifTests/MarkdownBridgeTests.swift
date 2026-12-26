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
        process.waitToEnd()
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
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    /// The viewer with both of its views in a window that is never shown.
    @MainActor
    private final class Harness {
        let window: NSWindow
        let viewer = ViewerModel()
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 500, height: 600))
        private(set) var markdown = Harness.page()
        var text: MarkdownTextView { markdown.textView }
        var canvas: CodeCanvasView { container.canvas }
        var toasts: [String] = []

        init(defaults: String) {
            let settings = Settings(defaults: UserDefaults(suiteName: defaults)!)
            viewer.settings = settings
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

        private static func page() -> MarkdownView {
            let view = MarkdownView(theme: MarkdownTheme(dark: true), metrics: MarkdownMetrics(codeSize: 12, codeFamily: nil))
            view.frame = NSRect(x: 500, y: 0, width: 500, height: 600)
            return view
        }

        func open(_ request: DiffRequest, line: Int? = nil, place: ViewerPlace? = nil) async throws {
            viewer.open(request, line: line, place: place)
            try await settle()
        }

        /// As the window does when no Markdown shows as it reads: the page goes, and the next one is made anew.
        func dropPage() {
            markdown.removeFromSuperview()
            viewer.markdownView = nil
            markdown = Harness.page()
            window.contentView?.addSubview(markdown)
        }

        /// A line of the text, by what it holds.
        func line(_ needle: String) -> Int { text.source.components(separatedBy: "\n").firstIndex { $0.contains(needle) } ?? -1 }

        func shows(_ needle: String) -> Bool {
            guard let rect = text.markRect(line(needle)) else { return false }
            return text.visibleRect.contains(rect.offsetBy(dx: text.textContainerOrigin.x, dy: text.textContainerOrigin.y))
        }

        /// The wheel of an ordinary mouse, turned until the line shows.
        func wheel(to needle: String, down: Bool) {
            for _ in 0..<400 where !shows(needle) {
                let event = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: down ? -5 : 5, wheel2: 0, wheel3: 0)!
                markdown.scrollView.scrollWheel(with: NSEvent(cgEvent: event)!)
            }
            XCTAssertTrue(shows(needle), needle)
        }

        func settle() async throws {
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

    /// A page of 60 parts, with what each of `changed` says changed.
    private func parts(changed: Set<Int> = []) -> String {
        (1...60).map { "## Part \($0)\n\nWhat part \($0) is about\(changed.contains($0) ? ", said otherwise" : "").\n" }.joined(separator: "\n")
    }

    /// `files` as they were committed and as they are now, in a viewer that shows comparisons of Markdown as they read.
    @MainActor
    private func reader(_ files: [(path: String, before: String, after: String)]) throws -> Harness {
        for file in files { try write(file.path, file.before) }
        try git("add", ".")
        try git("commit", "-q", "-m", "first")
        for file in files { try write(file.path, file.after) }
        let h = Harness(defaults: defaultsName)
        h.viewer.settings.markdownDiffView = "rendered"
        return h
    }

    private func diff(_ path: String) -> DiffRequest { DiffRequest(root: root, path: path, kind: .modified, source: .worktree(base: "HEAD")) }

    /// Shown as it reads, a comparison starts at its first change, like the code view and the two side by side: it stayed at the
    /// top of the page, and F7 then passed over a change that had not been seen.
    @MainActor
    func testAComparisonShownAsItReadsStartsAtItsFirstChange() async throws {
        let h = try reader([("notes.md", parts(), parts(changed: [20, 50])), ("other.md", parts(), parts(changed: [40])), ("code.swift", "let a = 1\n", "let a = 2\n")])
        // The page is made once the file is there.
        try await h.open(diff("notes.md"))
        XCTAssertEqual(h.viewer.markdownMode, .rendered)
        XCTAssertTrue(h.shows("part 20 is"))
        XCTAssertEqual(h.viewer.focusedHunk, 0)
        h.viewer.stepDifference(1)
        XCTAssertTrue(h.shows("part 50 is"))

        // Another file in the page that is there.
        try await h.open(diff("other.md"))
        XCTAssertTrue(h.shows("part 40 is"))
        XCTAssertFalse(h.shows("part 50 is"))

        // Back with ⇧F7: at the last change.
        h.viewer.onStepFile = { _ in
            h.viewer.open(self.diff("notes.md"))
            return true
        }
        h.viewer.stepDifference(-1)
        h.viewer.stepDifference(-1)
        XCTAssertEqual(h.viewer.request, diff("notes.md"))
        try await h.settle()
        XCTAssertTrue(h.shows("part 50 is"))
        XCTAssertEqual(h.viewer.focusedHunk, 1)

        // At a line asked for, be it a change or not, in the page that is there and in one made for it.
        try await h.open(diff("code.swift"))
        try await h.open(diff("other.md"), line: 4 * 30 - 1)
        XCTAssertTrue(h.shows("part 30 is"))
        XCTAssertFalse(h.shows("part 40 is"))
        try await h.open(diff("code.swift"))
        h.dropPage()
        try await h.open(diff("other.md"), line: 4 * 10 - 1)
        XCTAssertTrue(h.shows("part 10 is"))
        XCTAssertFalse(h.shows("part 40 is"))

        // A file on its own starts at its top.
        try await h.open(file("notes.md"))
        XCTAssertEqual(h.markdown.scrollView.contentView.bounds.minY, 0)
    }

    /// The caret is where the change is, though it does not show until it is put somewhere: what is typed goes there, and not to
    /// the start of the file, out of sight.
    @MainActor
    func testTypingStartsWhereThePageDoes() async throws {
        let h = try reader([("notes.md", parts(), parts(changed: [20]))])
        try await h.open(diff("notes.md"))
        h.focusRendered()
        XCTAssertFalse(h.text.shouldDrawInsertionPoint, "nobody has put the caret anywhere")
        h.type("X")
        XCTAssertEqual(h.lines[4 * 20 - 2], "XWhat part 20 is about, said otherwise.")
        XCTAssertEqual(h.lines[0], "## Part 1")
        XCTAssertTrue(h.shows("part 20 is"))
    }

    /// A tab comes back at the place its page was left at, also one left again before it was read, and shown the other way by now.
    @MainActor
    func testATabComesBackToItsPlaceInThePage() async throws {
        let h = try reader([("notes.md", parts(), parts(changed: [20])), ("other.md", parts(), parts(changed: [40])), ("code.swift", "let a = 1\n", "let a = 2\n")])
        var places: [String: ViewerPlace] = [:]
        h.viewer.onLeave = { places[$0.path] = $1 }
        try await h.open(diff("notes.md"))
        h.wheel(to: "part 45 is", down: true)
        let top = h.text.topLinePosition().line
        XCTAssertGreaterThan(top, 4 * 30)
        try await h.open(diff("code.swift"))
        h.dropPage()
        try await h.open(diff("notes.md"), place: places["notes.md"])
        XCTAssertEqual(h.text.topLinePosition().line, top)

        // On the way to it, and away again.
        try await h.open(diff("code.swift"))
        let kept = try XCTUnwrap(places["notes.md"])
        places = [:]
        h.viewer.open(diff("notes.md"), place: kept)
        try await h.open(diff("code.swift"))
        XCTAssertEqual(places["notes.md"], kept)
        try await h.open(diff("notes.md"), place: places["notes.md"])
        XCTAssertEqual(h.text.topLinePosition().line, top)

        // Markdown was made to show as text in another tab, and as it reads again.
        try await h.open(diff("other.md"))
        h.viewer.setMarkdownMode(.source)
        try await h.open(diff("notes.md"), place: places["notes.md"])
        XCTAssertEqual(h.viewer.markdownMode, .source)
        XCTAssertEqual(h.canvas.topLinePosition().line, top)
        try await h.open(diff("other.md"))
        h.viewer.setMarkdownMode(.rendered)
        h.dropPage()
        try await h.open(diff("notes.md"), place: places["notes.md"])
        XCTAssertEqual(h.text.topLinePosition().line, top)
    }

    /// F7 goes on from what shows, once the page was scrolled by hand.
    @MainActor
    func testStepsGoOnFromWhereThePageWasScrolledTo() async throws {
        let h = try reader([("notes.md", parts(), parts(changed: [10, 30, 50]))])
        try await h.open(diff("notes.md"))
        XCTAssertTrue(h.shows("part 10 is"))
        h.wheel(to: "part 40 is", down: true)
        h.viewer.stepDifference(1)
        XCTAssertEqual(h.viewer.focusedHunk, 2)
        XCTAssertTrue(h.shows("part 50 is"))
        h.wheel(to: "part 40 is", down: false)
        h.viewer.stepDifference(-1)
        XCTAssertEqual(h.viewer.focusedHunk, 1)
        XCTAssertTrue(h.shows("part 30 is"))
        h.viewer.stepDifference(-1)
        XCTAssertEqual(h.viewer.focusedHunk, 0)
    }

    /// The wheel of an ordinary mouse, which sends no gesture, and the keys that scroll a text that cannot be typed in are scrolling
    /// by hand, in the text and in the page.
    @MainActor
    func testTheWheelAndTheKeysScrollByHand() async throws {
        let h = try reader([("notes.md", parts(), parts(changed: [10, 30, 50]))])
        try git("commit", "-q", "-a", "-m", "second")
        let hash = try gitOutput("rev-parse", "HEAD")
        let request = DiffRequest(root: root, path: "notes.md", kind: .modified, source: .commit(hash: hash, parent: "\(hash)^"))
        for mode in [MarkdownMode.source, .rendered] {
            h.viewer.settings.markdownDiffView = mode.rawValue
            try await h.open(file("notes.md"))
            try await h.open(request)
            XCTAssertEqual(h.viewer.markdownMode, mode)
            let (view, scroll): (NSView, NSScrollView) = mode == .source ? (h.canvas, h.container.scrollView) : (h.text, h.markdown.scrollView)
            h.viewer.focus(hunk: 0, animated: false)
            XCTAssertFalse(h.viewer.detachedFromFocus)
            let event = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: -5, wheel2: 0, wheel3: 0)!
            scroll.scrollWheel(with: NSEvent(cgEvent: event)!)
            for _ in 0..<100 where !h.viewer.detachedFromFocus { try await Task.sleep(nanoseconds: 10_000_000) }
            XCTAssertTrue(h.viewer.detachedFromFocus, "\(mode)")
            h.viewer.focus(hunk: 0, animated: false)
            let pageDown = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .function, timestamp: 0, windowNumber: h.window.windowNumber,
                                            context: nil, characters: "\u{F72D}", charactersIgnoringModifiers: "\u{F72D}", isARepeat: false, keyCode: 121)!
            view.keyDown(with: pageDown)
            XCTAssertTrue(h.viewer.detachedFromFocus, "\(mode)")
        }
    }

    /// The rows of a table stand in its first line's place: a change in one further down is where that row is.
    @MainActor
    func testAChangeInALongTableShows() async throws {
        func table(_ changed: Set<Int>) -> String {
            "# Table\n\n| Name | Value |\n| --- | --- |\n" + (1...80).map { "| Row \($0) | \(changed.contains($0) ? "said otherwise" : "as ever") |\n" }.joined() + "\nThe end.\n"
        }
        let h = try reader([("one.md", table([]), table([60])), ("three.md", table([]), table([10, 40, 70]))])
        try await h.open(diff("three.md"))
        XCTAssertTrue(h.shows("Row 10 "))
        // Scrolled by hand, F7 goes from what shows of it, not from its start.
        h.wheel(to: "Row 65 ", down: true)
        XCTAssertFalse(h.shows("Row 40 "))
        h.viewer.stepDifference(1)
        XCTAssertEqual(h.viewer.focusedHunk, 2)
        XCTAssertTrue(h.shows("Row 70 "))
        h.wheel(to: "Row 45 ", down: false)
        h.viewer.stepDifference(-1)
        XCTAssertEqual(h.viewer.focusedHunk, 1)
        XCTAssertTrue(h.shows("Row 40 "))

        try await h.open(diff("one.md"))
        XCTAssertTrue(h.shows("Row 60 "))
        XCTAssertFalse(h.shows("Row 1 "))
        // What is typed goes into the row's first cell, not before the bar the row starts with.
        h.focusRendered()
        h.type("X")
        XCTAssertEqual(h.lines[3 + 60], "| XRow 60 | said otherwise |")
    }

    /// Lines taken away at the end of the file: at its last one.
    @MainActor
    func testLinesTakenAwayAtTheEndShowThere() async throws {
        let text = parts()
        let kept = text.components(separatedBy: "\n").prefix(4 * 55 - 1).joined(separator: "\n") + "\n"
        let h = try reader([("notes.md", text, kept)])
        try await h.open(diff("notes.md"))
        XCTAssertTrue(h.shows("part 55 is"))
    }

    /// The text goes on where the page was, and the page where the text was, with what is typed in sight.
    @MainActor
    func testTheTextAndThePageTakeTurnsAtTheSameLine() async throws {
        let h = try reader([("notes.md", parts(), parts(changed: [10, 30, 50]))])
        try await h.open(diff("notes.md"))
        h.viewer.stepDifference(1)
        let top = h.text.topLinePosition().line
        h.viewer.setMarkdownMode(.source)
        for _ in 0..<100 where h.canvas.topLinePosition().line != top { try await Task.sleep(nanoseconds: 10_000_000) }
        XCTAssertEqual(h.canvas.topLinePosition().line, top)
        XCTAssertEqual(h.viewer.focusedHunk, 1)
        h.dropPage()
        h.viewer.setMarkdownMode(.rendered)
        try await h.settle()
        XCTAssertEqual(h.text.topLinePosition().line, top)
        h.focusRendered()
        h.type("X")
        XCTAssertTrue(h.lines[top].contains("X"), h.lines[top])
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

    /// Data no compression makes small, written as a picture's: the page only needs it to be long.
    private func picture(_ letter: String) -> String { "iVBORw0KGgoAAAANSUhEUgAA" + String(repeating: letter + "kQ3", count: 3000) }

    /// A file with lines far too long is only read, and its page does not hold them whole; the rest works as on any page.
    @MainActor
    func testAPageOfLinesFarTooLongIsShortAndTheFileIsNot() async throws {
        let answer = String(repeating: "{\"名\":\"甲乙\"},", count: 12_000) + "{\"last\":1}"
        let source = "# 标题\n\n图 ![图](data:image/png;base64,\(picture("a"))) 之后\n\n```json\n\(answer)\n```\n\n## 结尾"
        try write("notes.md", source + "\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(file("notes.md"))
        XCTAssertEqual(h.viewer.markdownMode, .rendered)
        XCTAssertNil(h.viewer.editor)
        XCTAssertFalse(h.text.isEditable)
        XCTAssertLessThan((h.text.source as NSString).length, MarkdownExcerpt.longestLine + 200)
        XCTAssertEqual(h.viewer.markdownOutline().entries.map(\.title), ["标题", "结尾"])
        XCTAssertEqual(h.viewer.markdownOutline().entries.map(\.line), [0, 8])
        // What is exported is the file.
        let exported = try XCTUnwrap(h.viewer.markdownForExport())
        XCTAssertEqual(String(decoding: exported.text, as: UTF16.self), source)

        // Find goes by the file, and marks what it is at where that is in the page.
        func marked(_ query: String) -> [(text: String, current: Bool)] {
            h.viewer.findVisible = true
            h.viewer.findQuery = query
            h.viewer.runFind(reveal: false)
            var found: [(String, Bool)] = []
            let page = h.text.source as NSString, manager = h.text.layoutManager!
            var at = 0
            while at < page.length {
                var run = NSRange()
                let color = manager.temporaryAttribute(.backgroundColor, atCharacterIndex: at, longestEffectiveRange: &run, in: NSRange(location: 0, length: page.length)) as? NSColor
                if let color { found.append((page.substring(with: run), color == h.text.theme.searchCurrent)) }
                at = NSMaxRange(run)
            }
            return found
        }
        XCTAssertEqual(marked("之后").map(\.text), ["之后"], "behind the picture")
        XCTAssertEqual(h.viewer.findCount, 1)
        let last = marked("\"last\"")
        XCTAssertEqual(last.map(\.text), [" …"], "in the rest of the line, which the page does not show")
        XCTAssertEqual(last.map(\.current), [true])
        XCTAssertEqual(marked("{\"名\"").count, h.text.source.components(separatedBy: "{\"名\"").count - 1, "none for those in the rest of the line")
        XCTAssertEqual(h.viewer.findCount, 12_000)
    }

    /// Two versions of a file that differ in the data of a picture alone: the page shows each one's.
    @MainActor
    func testAnotherVersionsPictureTakesThePlaceOfTheLast() async throws {
        try write("notes.md", "![图](data:image/png;base64,\(picture("a")))\n")
        try git("add", ".")
        try git("commit", "-q", "-m", "first")
        let first = try gitOutput("rev-parse", "HEAD")
        try write("notes.md", "![图](data:image/png;base64,\(picture("b")))\n")
        try git("commit", "-q", "-a", "-m", "second")
        let second = try gitOutput("rev-parse", "HEAD")
        let h = Harness(defaults: defaultsName)
        h.viewer.settings.markdownDiffView = "rendered"
        try await h.open(DiffRequest(root: root, path: "notes.md", kind: .added, source: .commit(hash: first, parent: nil)))
        XCTAssertEqual(h.text.excerpt.map { Array($0.data.values) }, [picture("a")])
        let before = h.text.source
        try await h.open(DiffRequest(root: root, path: "notes.md", kind: .modified, source: .commit(hash: second, parent: first)))
        XCTAssertEqual(h.text.excerpt.map { Array($0.data.values) }, [picture("b")])
        XCTAssertNotEqual(h.text.source, before)
        // And a file without any afterwards has nothing of it.
        try write("plain.md", "Text.\n")
        try await h.open(file("plain.md"))
        XCTAssertNil(h.text.excerpt)
        XCTAssertTrue(h.text.images.data.isEmpty)
        XCTAssertTrue(h.text.isEditable)
    }

    /// A line that gets far too long while the file is being edited is on the page whole: the page hands back what it holds.
    @MainActor
    func testAPageThatIsTypedInHoldsAllOfTheText() async throws {
        try write("notes.md", "# Title\n\nText.\n")
        let h = Harness(defaults: defaultsName)
        try await h.open(file("notes.md"))
        XCTAssertTrue(h.text.isEditable)
        let long = "![图](data:image/png;base64,\(picture("a")))"
        h.focusRendered()
        h.caret(after: "Text.")
        h.text.insertText(long, replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertEqual(h.lines, ["# Title", "", "Text." + long])
        XCTAssertNil(h.text.excerpt)
        XCTAssertEqual(h.text.source, "# Title\n\nText." + long)
        h.viewer.syncMarkdown()
        XCTAssertNil(h.text.excerpt)
        XCTAssertEqual(h.text.source, "# Title\n\nText." + long)
        h.type("!")
        XCTAssertEqual(h.lines.last, "Text." + long + "!")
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
        process.waitToEnd()
        let hashes = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).split(separator: "\n").map(String.init)
        try await h.open(DiffRequest(root: root, path: "notes.md", kind: .modified, source: .commit(hash: hashes[0], parent: hashes[1])))
        h.viewer.setMarkdownMode(.rendered)
        h.viewer.attachMarkdown(h.markdown)
        XCTAssertEqual(h.text.source, "one\ntwo")
        XCTAssertFalse(h.text.isEditable)
    }
}
