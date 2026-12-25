import XCTest
@testable import DifKit

/// Paths, folders and ignored files in Find File…, and going to a folder found there.
final class FileFinderTests: XCTestCase {
    private var base: URL!
    private var root: URL!
    private var store: AppStore!
    private var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))!

    /// "shop" with a repository of its own in "vendor/kit", and "other" beside it.
    @MainActor override func setUp() async throws {
        savedLauncher = SSH.launcher
        base = FileManager.default.temporaryDirectory.appendingPathComponent("file-finder-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        base = URL(fileURLWithPath: base.path.withCString { String(cString: realpath($0, nil)) })
        root = base.appendingPathComponent("shop")
        try await repository("shop", ["readme.md", "src/pay/api/deep/Client.kt", "src/pay/Pay.kt", "src/cart/Cart.kt"], ignoring: "build/\n.env\n*.tmp\n")
        try write("shop/build/out/app.txt", "built\n")
        try write("shop/src/cart/Cat.tmp", "1\n")
        try write("shop/.env", "KEY=1\n")
        try await repository("shop/vendor/kit", ["lib/kit.c"])
        try await repository("other", ["notes/todo.md"])
        store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false))
        store.settings.showIgnoredFiles = false
    }

    @MainActor override func tearDown() async throws {
        // Saved only if it was: the tests of other processes keep their settings in the same place.
        if store.settings.showIgnoredFiles { store.toggleIgnoredFiles() }
        store.projects.forEach { $0.stopWatching() }
        store.closeDown()
        store = nil
        SSH.launcher = savedLauncher
        try? FileManager.default.removeItem(at: base)
    }

    private func write(_ path: String, _ text: String) throws {
        let url = base.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func repository(_ name: String, _ files: [String], ignoring: String? = nil) async throws {
        for file in files { try write(name + "/" + file, "1\n") }
        if let ignoring { try write(name + "/.gitignore", ignoring) }
        for line in [["init", "-q", "-b", "main"], ["add", "-A"],
                     ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "Start"]] {
            _ = try await Git.run(line, in: base.appendingPathComponent(name))
        }
    }

    @MainActor private func waitUntil(_ what: String, line: UInt = #line, _ condition: () -> Bool) async throws {
        for _ in 0..<1500 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("still waiting for \(what)", line: line)
    }

    @MainActor private func listed(_ urls: [URL]) async throws -> [Project] {
        store.projects.forEach { $0.stopWatching() }
        store.projects = urls.map { Project(url: $0) }
        store.select(store.projects[0])
        store.projects.forEach { $0.refresh() }
        try await waitUntil("the projects") { store.projects.allSatisfy { $0.hasLoaded && !$0.isBeingRead } }
        return store.projects
    }

    /// The rows, each with its project's place in the list; folders end with a slash, ignored ones are in brackets.
    @MainActor private var rows: [String] {
        store.quickOpen.items.map { item in
            @MainActor func at(_ id: UUID) -> String { "\(store.projects.firstIndex { $0.id == id } ?? -1):" }
            switch item {
            case .file(let project, let path, _, _): return at(project) + path
            case .place(let project, let place):
                let path = place.path + (place.isFolder ? "/" : "")
                return at(project) + (place.isIgnored ? "[\(path)]" : path)
            case .action(let command, _): return "action " + command.id
            default: return "?"
            }
        }
    }

    @MainActor private func type(_ text: String, first: String, line: UInt = #line) async throws {
        store.showQuickOpen(.files)
        store.quickOpen.query = text
        store.quickOpen.update()
        try await waitUntil("\(first) for \(text), not \(rows.prefix(4))", line: line) { rows.first == first }
    }

    @MainActor func testAPathFindsItsFileInWhicheverProjectHoldsIt() async throws {
        let projects = try await listed([root, root.appendingPathComponent("vendor/kit"), base.appendingPathComponent("other")])
        try await type("\(root.path)/src/pay/Pay.kt:3", first: "0:src/pay/Pay.kt")
        try await type("\(base.path)/other/notes/todo.md", first: "2:notes/todo.md")
        try await type("../other/notes", first: "2:notes/")
        // The repository in the repository, by a whole path and from the project's folder.
        try await type("\(root.path)/vendor/kit/lib/kit.c", first: "1:lib/kit.c")
        try await type("vendor/kit/lib/kit.c", first: "1:lib/kit.c")
        try await type(base.path + "/other", first: "2:/")

        // In quotes, and with the line behind it.
        try await type("\"\(root.path)/src/pay/Pay.kt:3\"", first: "0:src/pay/Pay.kt")
        store.quickOpen.activate()
        XCTAssertEqual(store.viewer.pendingLine, 3)

        // By way of a link.
        let link = base.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: base)
        try await type("\(link.path)/shop/src/cart/", first: "0:src/cart/")

        store.showQuickOpen(.all)
        store.quickOpen.query = "/nowhere/at/all.txt"
        store.quickOpen.update()
        try await waitUntil("the note") { store.quickOpen.isOutside }
        XCTAssertEqual(rows, [])
        // As before, a slash in front may as well be a piece of a path.
        try await type("/pay", first: "0:src/pay/Pay.kt")
        XCTAssertFalse(store.quickOpen.isOutside)
        XCTAssertEqual(projects.count, 3)
    }

    @MainActor func testWhatGitIgnoresIsFoundAndOpened() async throws {
        let project = try await listed([root])[0]
        try await type(".env", first: "0:[.env]")
        try await type("build", first: "0:[build/]")
        // Only on disk: git tells of the ignored folder alone.
        try await type("build/out/app.txt", first: "0:[build/out/app.txt]")
        store.quickOpen.activate()
        XCTAssertEqual(project.browsedPath, "build/out/app.txt")
        // git's own files are none of the repository's.
        store.showQuickOpen(.files)
        store.quickOpen.query = ".git/config"
        store.quickOpen.update()
        try await waitUntil("the search") { !store.quickOpen.isIndexing }
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(rows, [])

        try await type("build/out", first: "0:[build/out/]")
        store.quickOpen.activate()
        XCTAssertTrue(store.settings.showIgnoredFiles)
        XCTAssertEqual(store.toast, "The file tree shows ignored files now")
        try await waitUntil("the folder") { project.treeSelectedID == TreeRow.directoryID("build/out") }
        XCTAssertTrue(project.treeExpanded.isSuperset(of: ["build", "build/out"]))
        store.toastAction?.handler()
        XCTAssertFalse(store.settings.showIgnoredFiles)
    }

    @MainActor func testAFolderIsPickedInTheTree() async throws {
        let project = try await listed([root, base.appendingPathComponent("other")])[0]
        store.sidebarVisible = false
        try await type("cart/", first: "0:src/cart/")
        store.quickOpen.activate()
        // Asked for again while it is being listed, as the view does: there is nothing to list then.
        project.loadTree()
        XCTAssertNil(store.popup)
        XCTAssertTrue(store.sidebarVisible)
        try await waitUntil("the folder") { project.treeSelectedID == TreeRow.directoryID("src/cart") }
        XCTAssertTrue(project.treeExpanded.isSuperset(of: ["src", "src/cart"]))

        // Its row is the one of the folder in it, the only thing it holds.
        try await type("src/pay/api", first: "0:src/pay/api/")
        store.quickOpen.activate()
        XCTAssertEqual(project.treeSelectedID, TreeRow.directoryID("src/pay/api/deep"))

        // An empty one is on disk alone, and git's list, which the tree is made of, has none.
        try FileManager.default.createDirectory(at: root.appendingPathComponent("src/empty"), withIntermediateDirectories: true)
        try await type("src/empty", first: "0:src/empty/")
        store.quickOpen.activate()
        XCTAssertEqual(store.toast, "The file tree does not list src/empty")

        // In the other project: that one comes up.
        try await type("../other/notes", first: "1:notes/")
        store.quickOpen.activate()
        XCTAssertEqual(store.selectedProjectID, store.projects[1].id)
        try await waitUntil("its folder") { store.projects[1].treeSelectedID == TreeRow.directoryID("notes") }

        // Outside the one folder shown: a click away.
        store.select(project)
        store.showOnly("src/pay", in: project)
        try await type("cart/", first: "0:src/cart/")
        store.quickOpen.activate()
        XCTAssertEqual(store.toast, "This folder is outside src/pay")
        store.toastAction?.handler()
        XCTAssertNil(project.onlyFolder)
        try await waitUntil("the folder again") { project.treeSelectedID == TreeRow.directoryID("src/cart") }
    }

    @MainActor func testTheRowPickedMeanwhileStaysPicked() async throws {
        _ = try await listed([root])
        // What git ignores is read again each time the window opens: caught here before it is there.
        for _ in 0..<100 {
            store.dismissPopup()
            store.quickOpen.items = []
            store.quickOpen.query = "ca"
            store.showQuickOpen(.files)
            while rows.isEmpty { await Task.yield() }
            if !rows.contains("0:[src/cart/Cat.tmp]") { break }
        }
        XCTAssertFalse(rows.contains("0:[src/cart/Cat.tmp]"))
        store.quickOpen.move(1)
        XCTAssertEqual(rows[store.quickOpen.selected], "0:src/cart/")
        // What git ignores comes in later.
        try await waitUntil("the ignored file") { rows.contains("0:[src/cart/Cat.tmp]") }
        XCTAssertEqual(rows[store.quickOpen.selected], "0:src/cart/")
    }

    @MainActor func testTheSameWorksOnAnotherComputer() async throws {
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        let target = try XCTUnwrap(URL(string: "ssh://me@finder-\(UUID().uuidString.prefix(8).lowercased())/")?.sshTarget)
        let project = try await listed([.ssh(target, path: root.path)])[0]
        try await type("\(root.path)/src/pay/Pay.kt", first: "0:src/pay/Pay.kt")
        try await type("src/cart", first: "0:src/cart/")
        store.quickOpen.activate()
        try await waitUntil("the folder") { project.treeSelectedID == TreeRow.directoryID("src/cart") }
        try await type("build/out/app.txt", first: "0:[build/out/app.txt]")
        let folder = await HostFiles.isDirectory(project.url.appendingPathComponent("src")), file = await HostFiles.isDirectory(project.url.appendingPathComponent("readme.md"))
        let nothing = await HostFiles.isDirectory(project.url.appendingPathComponent("nothing"))
        XCTAssertEqual([folder, file, nothing], [true, false, nil])
    }
}
