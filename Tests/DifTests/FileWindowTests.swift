import AppKit
import XCTest
@testable import DifKit

/// A file in a window of its own: what is given to DiffCode at once, the window's commands and links, and the file read again as
/// other programs write it.
@MainActor
final class FileWindowTests: XCTestCase {
    private var base: URL!
    private var stores: [AppStore] = []
    private var windows: [NSWindow] = []

    override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("file-windows-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        stores.forEach { $0.closeDown() }
        stores = []
        windows.forEach { $0.close() }
        windows = []
        try? FileManager.default.removeItem(at: base)
    }

    @discardableResult private func write(_ path: String, _ text: String, atomically: Bool = false) throws -> URL {
        let url = base.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url, options: atomically ? .atomic : [])
        return url
    }

    /// The window's store as `openFileWindow` makes it, with settings of the test's own, and its viewer on a canvas.
    private func open(_ url: URL) throws -> AppStore {
        let store = AppStore(file: SingleFile(url))
        store.viewer.settings = Settings(defaults: try XCTUnwrap(UserDefaults(suiteName: ownDefaultsName())))
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 800, height: 500))
        let window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = container
        store.viewer.attach(container)
        store.bootstrap()
        stores.append(store)
        windows.append(window)
        return store
    }

    private func waitUntil(_ what: String, line: UInt = #line, _ condition: () -> Bool) async throws {
        for _ in 0..<1000 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("still waiting for \(what)", line: line)
    }

    private func text(_ store: AppStore) -> [String]? { store.viewer.document?.right.lines }

    // MARK: What is given at once

    func testWhatIsGivenAtOnceIsSorted() throws {
        let a = try write("a.txt", "a\n"), b = try write("b.md", "b\n"), c = try write("c.swift", "c\n")
        let folder = base.appendingPathComponent("folder"), other = base.appendingPathComponent("other")
        for made in [folder, other] { try FileManager.default.createDirectory(at: made, withIntermediateDirectories: true) }
        let gone = base.appendingPathComponent("gone.txt")

        XCTAssertEqual(GivenItems([a]).files, [a])
        XCTAssertEqual(GivenItems([a]).compared, [])
        // Two files are compared, whichever way round they came; with anything else there they are files as others are.
        XCTAssertEqual(GivenItems([b, a]).compared, [a, b])
        XCTAssertEqual(GivenItems([b, a]).files, [])
        XCTAssertEqual(GivenItems([a, b, c]).files, [a, b, c])
        XCTAssertEqual(GivenItems([a, b, c]).compared, [])
        let mixed = GivenItems([a, folder, b])
        XCTAssertEqual(mixed.files, [a, b])
        XCTAssertEqual(mixed.folders, [folder])
        XCTAssertEqual(mixed.compared, [])
        // Folders join the project list, two of them as well: comparing folders is asked for by name.
        XCTAssertEqual(GivenItems([folder, other]).folders, [folder, other])
        XCTAssertEqual(GivenItems([folder, other]).compared, [])
        XCTAssertEqual(GivenItems([gone, a]).files, [a])
        XCTAssertTrue(GivenItems([gone]).isEmpty)
        XCTAssertTrue(GivenItems([]).isEmpty)
    }

    // MARK: The file

    func testAFileKnowsItsRepository() throws {
        let plan = try write("shop/docs/plan.md", "# Plan\n"), notes = try write("notes.md", "# Notes\n")
        let shop = base.appendingPathComponent("shop")
        try FileManager.default.createDirectory(at: shop.appendingPathComponent(".git"), withIntermediateDirectories: true)
        // A work tree and a submodule have a file there.
        let nested = try write("shop/lib/core/a.txt", "a\n")
        try write("shop/lib/.git", "gitdir: ../.git/modules/lib\n")
        let config = try write("shop/.git/config", "[core]\n")

        let file = SingleFile(plan)
        XCTAssertEqual(file.repository?.path, shop.path)
        XCTAssertEqual(file.request.root.path, shop.path)
        XCTAssertEqual(file.request.path, "docs/plan.md")
        XCTAssertEqual(file.request.source, .file)
        XCTAssertEqual(file.title, "plan.md — docs")
        XCTAssertEqual(SingleFile(nested).repository?.path, shop.appendingPathComponent("lib").path)
        XCTAssertEqual(SingleFile(nested).request.path, "core/a.txt")

        XCTAssertNil(SingleFile(notes).repository)
        XCTAssertEqual(SingleFile(notes).request.path, "notes.md")
        XCTAssertEqual(SingleFile(notes).request.root.path, base.path)
        XCTAssertNil(SingleFile(config).repository, "git's own files are none of a project's")
        XCTAssertEqual(SingleFile(URL(fileURLWithPath: "/nowhere.txt")).request.path, "nowhere.txt")
    }

    func testAFileIsTheSameByEveryWayToIt() throws {
        let notes = try write("notes/Design.md", "# Notes\n"), other = try write("notes/other.md", "\n")
        let link = base.appendingPathComponent("link.md"), folder = base.appendingPathComponent("folder")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: notes)
        try FileManager.default.createSymbolicLink(at: folder, withDestinationURL: notes.deletingLastPathComponent())
        let identity = SingleFile(notes).identity
        XCTAssertEqual(SingleFile(link).identity, identity)
        XCTAssertEqual(SingleFile(folder.appendingPathComponent("Design.md")).identity, identity)
        XCTAssertEqual(SingleFile(notes.deletingLastPathComponent().appendingPathComponent("../notes/Design.md")).identity, identity)
        XCTAssertNotEqual(SingleFile(other).identity, identity)
        // Where names in another case are the same file, they are here.
        let shouted = notes.deletingLastPathComponent().appendingPathComponent("DESIGN.MD")
        if FileManager.default.fileExists(atPath: shouted.path) { XCTAssertEqual(SingleFile(shouted).identity, identity) }
    }

    // MARK: The window

    func testTheWindowHasTheFileAndNothingElse() async throws {
        let store = try open(write("notes.txt", "one\ntwo\n"))
        XCTAssertFalse(store.isMainWindow)
        XCTAssertTrue(store.hasNoProjects && !store.isComparisonWindow && store.projects.isEmpty)
        try await waitUntil("the file") { self.text(store) == ["one", "two"] }
        XCTAssertTrue(store.viewer.isStandalone)
        XCTAssertNotNil(store.viewer.editor, "it is one to edit")
        XCTAssertFalse(store.viewer.canAnnotate)

        // The commands that do something there, and those only; none that goes to a project it has not.
        let known = Set(store.defaultCommands.map(\.id)), offered = Set(store.offeredCommands.map(\.id))
        XCTAssertEqual(AppStore.singleFileCommands.subtracting(known), [])
        XCTAssertEqual(offered, AppStore.singleFileCommands)
        XCTAssertFalse(store.offers("git.commit") || store.offers("view.terminal") || store.offers(AppStore.showInProjectCommand))
        store.showQuickOpen(.all)
        XCTAssertNil(store.popup)
        store.showQuickOpen(.actions)
        XCTAssertEqual(store.quickOpen.items.count, offered.count)
        store.quickOpen.cycleScope(1)
        XCTAssertEqual(store.quickOpen.scope, .actions)

        let menu = try XCTUnwrap(store.viewerContextMenu()).items.map(\.title)
        for title in [L("Select in File Tree", "在文件树中定位"), L("Insert Path into Terminal", "把路径插入终端"), L("Copy Relative Path", "复制相对路径"),
                      AppStore.showInProjectTitle] { XCTAssertFalse(menu.contains(title), title) }
        XCTAssertTrue(menu.contains(L("Copy Path", "复制路径")) && menu.contains(L("Reveal in Finder", "在 Finder 中显示")))
    }

    func testAFileOfARepositoryLeadsToIt() async throws {
        let file = try write("shop/src/cart.kt", "fun cart() {}\n")
        try FileManager.default.createDirectory(at: base.appendingPathComponent("shop/.git"), withIntermediateDirectories: true)
        let store = try open(file)
        try await waitUntil("the file") { self.text(store) == ["fun cart() {}"] }
        XCTAssertTrue(store.canShowInProject && store.offers(AppStore.showInProjectCommand))
        XCTAssertEqual(Set(store.offeredCommands.map(\.id)), AppStore.singleFileCommands.union([AppStore.showInProjectCommand]))
        let menu = try XCTUnwrap(store.viewerContextMenu()).items.map(\.title)
        XCTAssertTrue(menu.contains(AppStore.showInProjectTitle) && menu.contains(L("Copy Relative Path", "复制相对路径")))
        // It is no command of a window with projects: its file is in one already.
        XCTAssertFalse(AppStore().offers(AppStore.showInProjectCommand))
        XCTAssertFalse(AppStore(comparesTexts: true).offers(AppStore.showInProjectCommand))
    }

    /// Links of a rendered page lead anywhere on the disk: up out of the folder, from the repository's top, to a heading.
    func testLinksOpenWhateverTheyLeadTo() async throws {
        let file = try write("shop/docs/plan.md", "# Plan\n")
        try FileManager.default.createDirectory(at: base.appendingPathComponent("shop/.git"), withIntermediateDirectories: true)
        let store = try open(file)
        var opened: [String] = []
        store.viewer.onOpenLinkedFile = { opened.append($0.path) }
        let page = MarkdownView(theme: MarkdownTheme(dark: false), metrics: MarkdownMetrics(codeSize: 12, codeFamily: nil))
        store.viewer.attachMarkdown(page)
        try await waitUntil("the file") { self.text(store) == ["# Plan"] }
        let root = base.path
        for (link, path) in [("other.md", "/shop/docs/other.md"), ("../README.md#Start", "/shop/README.md"), ("../../notes/a%20b.md", "/notes/a b.md"),
                             ("/images/flow.png", "/shop/images/flow.png")] {
            page.textView.onOpenLink?(link)
            XCTAssertEqual(opened.last, root + path, link)
        }
        XCTAssertEqual(opened.count, 4)
        page.textView.onOpenLink?("#plan")
        page.textView.onOpenLink?("ftp://example.com/a.md")
        XCTAssertEqual(opened.count, 4)
    }

    // MARK: Other programs

    func testTheFileIsReadAgainAsItIsWritten() async throws {
        let file = try write("notes.txt", "one\n")
        let store = try open(file)
        try await waitUntil("the file") { self.text(store) == ["one"] }
        // In place, and as most editors do it: another file put where this one was.
        try write("notes.txt", "two\n")
        try await waitUntil("what was written in place") { self.text(store) == ["two"] }
        try write("notes.txt", "three\n", atomically: true)
        try await waitUntil("what was put there") { self.text(store) == ["three"] }
        try write("notes.txt", "four\n")
        try await waitUntil("the file that took its place, written in place") { self.text(store) == ["four"] }
        // Gone, and back.
        try FileManager.default.removeItem(at: file)
        try await waitUntil("the file to be gone") {
            if case .message = store.viewer.document?.content { return true }
            return false
        }
        try write("notes.txt", "five\n")
        try await waitUntil("the file to be back") { self.text(store) == ["five"] }
        // A file beside it is none of the window's.
        let shown = store.viewer.document
        try write("other.txt", "six\n")
        try await Task.sleep(nanoseconds: 400_000_000)
        XCTAssertTrue(store.viewer.document === shown)
        // Closed, the window hears of nothing more.
        store.closeDown()
        XCTAssertNil(store.singleFileWatcher)
    }

    func testAFileOpenedThroughALinkIsReadAgainToo() async throws {
        let notes = try write("notes/design.txt", "one\n"), link = base.appendingPathComponent("link.txt")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: notes)
        let store = try open(link)
        try await waitUntil("the file") { self.text(store) == ["one"] }
        try write("notes/design.txt", "two\n")
        try await waitUntil("what was written") { self.text(store) == ["two"] }
    }

    func testTypingIsSavedAndStaysAsItIs() async throws {
        let file = try write("notes.txt", "one\n")
        let store = try open(file)
        try await waitUntil("the file") { store.viewer.editor != nil }
        let canvas = try XCTUnwrap(store.viewer.container?.canvas)
        canvas.placeCaret(line: 0, column: 3)
        canvas.insertText(" more", replacementRange: NSRange(location: NSNotFound, length: 0))
        let editor = store.viewer.editor
        XCTAssertTrue(store.viewer.saveEdits())
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "one more\n")
        // The window hears of its own writing, and has nothing to read.
        try await Task.sleep(nanoseconds: 500_000_000)
        XCTAssertTrue(store.viewer.editor === editor)
        XCTAssertEqual(text(store), ["one more"])
        XCTAssertTrue(editor?.canUndo == true)
    }

    // MARK: Files over a page

    /// What a drag brings, for the views it is held over.
    private final class Drag: NSObject, NSDraggingInfo {
        let draggingPasteboard: NSPasteboard
        @MainActor init(_ files: [URL], _ pasteboard: NSPasteboard) {
            draggingPasteboard = pasteboard
            pasteboard.clearContents()
            pasteboard.writeObjects(files as [NSURL])
        }
        var draggingDestinationWindow: NSWindow? { nil }
        var draggingSourceOperationMask: NSDragOperation { .every }
        var draggingLocation: NSPoint { NSPoint(x: 10, y: 10) }
        var draggedImageLocation: NSPoint { .zero }
        var draggedImage: NSImage? { nil }
        var draggingSource: Any? { nil }
        var draggingSequenceNumber: Int { 1 }
        var draggingFormation = NSDraggingFormation.default
        var animatesToDestination = false
        var numberOfValidItemsForDrop = 1
        var springLoadingHighlight: NSSpringLoadingHighlight { .none }
        func slideDraggedImage(to screenPoint: NSPoint) {}
        func resetSpringLoading() {}
        func enumerateDraggingItems(options: NSDraggingItemEnumerationOptions = [], for view: NSView?, classes: [AnyClass],
                                    searchOptions: [NSPasteboard.ReadingOptionKey: Any] = [:],
                                    using block: @escaping (NSDraggingItem, Int, UnsafeMutablePointer<ObjCBool>) -> Void) {}
    }

    /// A text view types the path of a file dropped on it. On a page it is the window's to open, as anywhere else in the window;
    /// a picture goes into the page.
    func testFilesDroppedOnAPageAreTheWindows() throws {
        let other = try write("other.md", "# Other\n"), page = try write("page/page.md", "text\n")
        let picture = base.appendingPathComponent("page/flow.png")
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 4, pixelsHigh: 4, bitsPerSample: 8, samplesPerPixel: 4,
                                                    hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: picture)
        let view = MarkdownView(theme: MarkdownTheme(dark: false), metrics: MarkdownMetrics(codeSize: 12, codeFamily: nil))
        let text = view.textView
        text.onEdit = { _ in true }
        text.setSource("text\n", base: page.deletingLastPathComponent(), root: page.deletingLastPathComponent())
        text.isEditable = true
        var over: [Bool] = [], dropped: [[URL]] = []
        text.onFiles = { isOver, files in
            over.append(isOver)
            if let files { dropped.append(files) }
        }
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("DiffCodeTest-\(UUID().uuidString)"))
        defer { pasteboard.releaseGlobally() }

        // Held over the page and taken away again.
        let file = Drag([other], pasteboard)
        XCTAssertEqual(text.draggingEntered(file), .copy)
        XCTAssertEqual(text.draggingUpdated(file), .copy)
        text.draggingExited(file)
        XCTAssertEqual(over, [true, false])
        XCTAssertEqual(dropped, [])
        // And let go there.
        XCTAssertEqual(text.draggingEntered(file), .copy)
        XCTAssertTrue(text.prepareForDragOperation(file) && text.performDragOperation(file))
        text.concludeDragOperation(file)
        XCTAssertEqual(over, [true, false, true, false])
        XCTAssertEqual(dropped.map { $0.map(\.path) }, [[other.path]])
        XCTAssertEqual(text.source, "text\n")
        // A picture goes into the page, and the window hears nothing of it.
        let drawn = Drag([picture], pasteboard)
        _ = text.draggingEntered(drawn)
        XCTAssertTrue(text.performDragOperation(drawn))
        XCTAssertTrue(text.source.contains("flow.png)"), text.source)
        // On a page that is only read, it is a file as any other.
        text.isEditable = false
        XCTAssertEqual(text.draggingEntered(drawn), .copy)
        XCTAssertTrue(text.performDragOperation(drawn))
        XCTAssertEqual(dropped.count, 2)
        XCTAssertEqual(over.count, 6)
    }

    // MARK: Its place

    func testTheWindowIsOnTheScreenAsAWhole() {
        let screen = NSRect(x: 0, y: 50, width: 1440, height: 850)
        // Where there is room, it stays where it was put.
        let there = NSRect(x: 200, y: 60, width: 960, height: 800)
        XCTAssertEqual(FileWindowPlace.fitted(there, in: screen), there)
        // Past the right edge and below the bottom: moved in. Taller than the screen: cut to it.
        XCTAssertEqual(FileWindowPlace.fitted(NSRect(x: 700, y: -100, width: 960, height: 800), in: screen), NSRect(x: 480, y: 50, width: 960, height: 800))
        XCTAssertEqual(FileWindowPlace.fitted(NSRect(x: -30, y: -200, width: 960, height: 1200), in: screen), NSRect(x: 0, y: 50, width: 960, height: 850))
        // A screen to the left of the main one.
        let left = NSRect(x: -1920, y: 0, width: 1920, height: 1080)
        XCTAssertEqual(FileWindowPlace.fitted(NSRect(x: -500, y: 900, width: 960, height: 820), in: left), NSRect(x: -960, y: 260, width: 960, height: 820))
    }
}
