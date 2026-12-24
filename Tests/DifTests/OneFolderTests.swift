import AppKit
import XCTest
@testable import DifKit

/// A project narrowed to a folder of its repository: what the lists, the Log, the tree and a commit then go over, and the
/// ways into it and out.
final class OneFolderTests: XCTestCase {
    private static let files = ["readme.md", "src/cart/cart.kt", "src/pay/api/client.kt", "src/pay/pay.kt", "src/payroll/run.kt"]
    private static let pay = ["src/pay/api/client.kt", "src/pay/new.kt", "src/pay/pay.kt"]

    private var base: URL!
    private var root: URL!
    private var store: AppStore!

    /// "shop" with a commit for everything, one for the cart, one for the payment and one for both. The main window; what it
    /// saves of the list and of the settings is put back as it was after the test.
    @MainActor override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("one-folder-\(UUID().uuidString)").resolvingSymlinksInPath()
        root = base.appendingPathComponent("shop")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let defaults = UserDefaults.standard, settings = Settings.shared
        let keys = ["projects", "selectedProject", "projectGroups", "collapsedProjects", "setAsideProjects", "setAsideFolded", "viewerTabs"]
        let saved = keys.map { defaults.object(forKey: $0) }
        let before = (settings.projectFolders, settings.flatList, settings.followFile, settings.useStagingArea, settings.treeInList)
        addTeardownBlock { @MainActor in
            (settings.projectFolders, settings.flatList, settings.followFile, settings.useStagingArea, settings.treeInList) = before
            settings.save()
            for (key, value) in zip(keys, saved) { defaults.set(value, forKey: key) }
        }
        (settings.projectFolders, settings.flatList, settings.followFile, settings.useStagingArea, settings.treeInList) = ([:], false, false, false, false)
        for line in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                     ["config", "commit.gpgsign", "false"], ["config", "core.autocrlf", "false"]] { try await git(line) }
        for path in Self.files { try write(path, "1\n") }
        for (subject, paths) in [("Start", Self.files), ("Cart", [Self.files[1]]), ("Pay", [Self.files[3]]), ("Both", Array(Self.files[1..<4]))] {
            for path in paths { try write(path, subject + "\n") }
            try await git(["add", "-A"])
            try await git(["commit", "-q", "-m", subject])
        }
        store = AppStore()
        (store.projects, store.projectGroups) = ([], [])
        store.viewer.attach(CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 900, height: 400)))
    }

    @MainActor override func tearDown() async throws {
        store.projects.forEach { $0.stopWatching() }
        store = nil
        try? FileManager.default.removeItem(at: base)
    }

    @discardableResult private func git(_ arguments: [String], in folder: URL? = nil) async throws -> String {
        String(decoding: try await Git.run(arguments, in: folder ?? root), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func write(_ path: String, _ text: String) throws {
        let url = root.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    @MainActor private func waitUntil(_ what: String, line: UInt = #line, _ condition: () -> Bool) async throws {
        for _ in 0..<1500 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("still waiting for \(what)", line: line)
    }

    private func paths(_ changes: [FileChange]) -> [String] { changes.map(\.path).sorted() }

    /// The shop in the list, whole.
    @MainActor private func listed() async throws -> Project {
        let project = Project(url: root)
        store.addInstalled(project)
        store.select(project)
        try await waitUntil("the shop") { project.hasLoaded && !project.isBeingRead }
        return project
    }

    /// The same with a change to every file and a new one in the payment and beside it.
    @MainActor private func changedShop() async throws -> Project {
        for path in Self.files { try write(path, "changed\n") }
        try write("src/pay/new.kt", "new\n")
        try write("new.md", "new\n")
        return try await listed()
    }

    /// The status read again.
    @MainActor private func refresh(_ project: Project, line: UInt = #line, until condition: () -> Bool = { true }) async throws {
        project.refresh()
        try await waitUntil("the status", line: line) { !project.isBeingRead && condition() }
    }

    /// The rows of the changes, folders and files, each with the name it shows.
    @MainActor private func rows(_ project: Project) -> [String] {
        ChangeTree.rows(from: project.listedFrom, changes: project.listed, flat: false, collapsed: [], filter: project.filter, splitUnversioned: true).map { row in
            switch row.kind {
            case .directory(let name, let count): return String(repeating: "  ", count: row.depth) + "\(name)/ \(count)"
            case .file(let file): return String(repeating: "  ", count: row.depth) + file.name
            default: return row.id
            }
        }
    }

    // MARK: Ways in and out

    @MainActor func testAFolderInsideARepositoryIsAllThatShowsUntilTheRepositoryItselfIsAdded() async throws {
        // A repository of its own elsewhere in it.
        let tools = root.appendingPathComponent("tools")
        try FileManager.default.createDirectory(at: tools, withIntermediateDirectories: true)
        try await git(["init", "-q"], in: tools)
        try write("src/pay/pay.kt", "changed\n")
        try write("readme.md", "changed\n")
        store.addProjects([root.appendingPathComponent("src/pay")])
        try await waitUntil("the folder") { self.store.projects.first.map { $0.hasLoaded && !$0.isBeingRead && $0.onlyFolder != nil } == true }
        let shop = try XCTUnwrap(store.projects.first)
        XCTAssertEqual(store.projects.map(\.key), [root.projectKey], "the repository, without the one elsewhere in it")
        XCTAssertEqual(shop.onlyFolder, "src/pay")
        XCTAssertEqual(store.toastAction?.title, L("Show Whole Repository", "显示整个仓库"))
        XCTAssertEqual(paths(shop.listed), ["src/pay/pay.kt"])
        XCTAssertEqual(shop.leftOut, 2)
        try await waitUntil("the shop on screen") { self.store.currentProject === shop }
        // Nor does Refresh list that one.
        let found = await Git.repositories(for: root, depth: 2)
        XCTAssertEqual(found.map(\.projectKey), [root.projectKey, tools.projectKey])
        XCTAssertEqual(store.shown(found, in: shop), [])

        // Kept for the next launch.
        XCTAssertEqual(Settings().projectFolders, [shop.key: "src/pay"])
        let next = AppStore(), again = Project(url: root)
        next.addInstalled(again)
        again.stopWatching()
        XCTAssertEqual(again.onlyFolder, "src/pay")

        // Another folder of it takes that one's place; its own folder, or two folders of it, are the whole of it.
        store.addProjects([root.appendingPathComponent("src/cart")])
        try await waitUntil("the cart") { shop.onlyFolder == "src/cart" }
        XCTAssertEqual(shop.listed, [])
        store.addProjects(["src/cart", "src/pay"].map { root.appendingPathComponent($0) })
        try await waitUntil("both") { shop.onlyFolder == nil }
        store.showOnly("/src/pay/", in: shop)
        XCTAssertEqual(shop.onlyFolder, "src/pay")
        store.addProjects([root])
        try await waitUntil("the repository") { shop.onlyFolder == nil && self.store.projects.count == 2 }
        XCTAssertEqual(store.projects.map(\.key), [root.projectKey, tools.projectKey], "the one elsewhere in it comes too")
        XCTAssertEqual(shop.leftOut, 0)
        XCTAssertEqual(Settings().projectFolders, [:])
    }

    @MainActor func testAFolderHoldingRepositoriesOfItsOwnStaysAGroup() async throws {
        for name in ["services/api", "services/web"] {
            let folder = root.appendingPathComponent(name)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try await git(["init", "-q"], in: folder)
        }
        store.addProjects([root.appendingPathComponent("services")])
        try await waitUntil("the group") { self.store.projects.count == 2 && self.store.projectGroups.count == 1 }
        XCTAssertTrue(store.projects.allSatisfy { $0.onlyFolder == nil })
        XCTAssertEqual(Settings.shared.projectFolders, [:])
    }

    @MainActor func testTheFolderGoesWithItsProjectAndComesBackWithTheUndo() async throws {
        let shop = try await changedShop()
        store.showOnly("src/数据 = 1", in: shop)
        XCTAssertEqual(Array(Settings().projectFolders.values), ["src/数据 = 1"], "whatever is in its name")
        store.showOnly("src/pay", in: shop)
        // The chip's menu: the folders around it, then the whole.
        XCTAssertEqual(store.widerFoldersMenu(shop).items.map(\.title), [L("Only src", "只看 src"), "", L("Show Whole Repository", "显示整个仓库")])
        XCTAssertNil(store.onlyFolderItem("src/pay", in: shop))
        XCTAssertNotNil(store.onlyFolderItem("src/pay/api", in: shop))

        // A window of its own shows the repository, and what is picked there stays there.
        let window = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false)), there = Project(url: root)
        window.addInstalled(there)
        there.stopWatching()
        XCTAssertNil(there.onlyFolder)
        window.showOnly("src/cart", in: there)
        XCTAssertEqual(there.onlyFolder, "src/cart")
        XCTAssertEqual(Array(Settings().projectFolders.values), ["src/pay"])

        store.closeTab(shop.key)
        XCTAssertEqual(store.projects.count, 0)
        XCTAssertEqual(Settings().projectFolders, [:])
        store.toastAction?.handler()
        XCTAssertEqual(store.projects.map(\.onlyFolder), ["src/pay"])
        XCTAssertEqual(Settings().projectFolders.count, 1)
    }

    // MARK: Changes

    @MainActor func testTheChangesAndTheirCountsAreTheFoldersAndAClickBringsTheRestBack() async throws {
        let shop = try await changedShop()
        XCTAssertEqual(shop.listed.count, 7)
        XCTAssertEqual(shop.leftOut, 0)
        shop.selectedChangeID = ChangeRow.fileID("readme.md")
        store.syncViewer()
        store.showOnly("src/pay", in: shop)
        XCTAssertEqual(paths(shop.listed), Self.pay, "not the one in src/payroll")
        XCTAssertEqual([shop.leftOut, shop.changes.count, shop.listedFiles.count], [4, 7, 3])
        // Rows start at the folder, as if it were the repository.
        XCTAssertEqual(rows(shop), ["g:changes", "  api/ 1", "    client.kt", "  pay.kt", "g:unversioned", "  new.kt"])
        // The file on screen was left out: the first that is listed takes its place.
        XCTAssertEqual(store.viewer.request?.path, "src/pay/api/client.kt")
        XCTAssertEqual(shop.selectedChangeID, "f:src/pay/api/client.kt")
        // The filter looks at what is drawn: every path here has "src".
        shop.filter = "src"
        XCTAssertEqual(rows(shop), [])
        XCTAssertEqual(store.visibleChanges(in: shop), [])
        shop.filter = "API/"
        XCTAssertEqual(paths(store.visibleChanges(in: shop)), ["src/pay/api/client.kt"])
        shop.filter = ""

        // What changes later is sorted out too: a file moved out of the folder is still one of its changes.
        try FileManager.default.moveItem(at: root.appendingPathComponent("src/pay/pay.kt"), to: root.appendingPathComponent("src/cart/pay.kt"))
        try await git(["add", "-A"])
        try await refresh(shop) { shop.changes.contains { $0.path == "src/cart/pay.kt" } }
        XCTAssertTrue(shop.listed.contains { $0.path == "src/pay/pay.kt" || $0.oldPath == "src/pay/pay.kt" }, "\(shop.listed)")

        store.showWholeRepository(shop)
        XCTAssertNil(shop.onlyFolder)
        XCTAssertEqual(shop.leftOut, 0)
        XCTAssertEqual(shop.treeSelectedID, TreeRow.directoryID("src/pay"), "in sight in the tree")
        XCTAssertTrue(shop.treeExpanded.isSuperset(of: ["src"]))
        store.toastAction?.handler()
        XCTAssertEqual(shop.onlyFolder, "src/pay", "the way back")
    }

    /// Only what is ticked in the folder goes in; ticks elsewhere wait for their own commit.
    @MainActor func testACommitOfTickedFilesTakesTheFolderAlone() async throws {
        let shop = try await changedShop()
        store.showOnly("src/pay", in: shop)
        shop.setIncluded(true, shop.listed.filter { $0.path == "src/pay/new.kt" })
        await store.trackingWork?.value
        try await waitUntil("the new file") { !shop.isBeingRead && shop.listed.contains { $0.path == "src/pay/new.kt" && $0.kind == .added } }
        XCTAssertEqual(paths(shop.includedChanges), Self.pay)
        XCTAssertEqual(shop.commitTotals.files, 3)
        shop.commitMessage = "Pay by card"
        store.commitCurrent()
        try await waitUntil("the commit") { !shop.isCommitting && !shop.isBeingRead && shop.listed.isEmpty }
        let made = try await git(["show", "--name-only", "--format=%s", "HEAD"])
        XCTAssertEqual(made.split(separator: "\n").map(String.init), ["Pay by card"] + Self.pay)
        XCTAssertEqual([shop.leftOut, shop.changes.count], [4, 4])
    }

    @MainActor func testACommitOfTheIndexTakesTheFolderAlone() async throws {
        store.settings.useStagingArea = true
        let shop = try await changedShop()
        try await git(["add", "readme.md", "src/cart/cart.kt", "src/pay/pay.kt", "src/pay/new.kt"])
        try await refresh(shop) { shop.isStaging && shop.includedChanges.count == 4 }
        XCTAssertNil(shop.stagedAlone, "all of the index")
        store.showOnly("src/pay", in: shop)
        XCTAssertEqual(paths(try XCTUnwrap(shop.stagedAlone)), ["src/pay/new.kt", "src/pay/pay.kt"])
        shop.commitMessage = "Pay"
        store.commitCurrent()
        try await waitUntil("the commit") { !shop.isCommitting && !shop.isBeingRead && shop.includedChanges.isEmpty }
        let made = try await git(["show", "--name-only", "--format=", "HEAD"]), left = try await git(["diff", "--cached", "--name-only"])
        XCTAssertEqual(made.split(separator: "\n").map(String.init), ["src/pay/new.kt", "src/pay/pay.kt"])
        XCTAssertEqual(left.split(separator: "\n").map(String.init), ["readme.md", "src/cart/cart.kt"], "still staged")
        XCTAssertEqual(shop.changes.filter { $0.stage == .staged }.count, 2)
    }

    /// A merge is the whole repository's: all of it shows, and all of it goes into the commit that ends it.
    @MainActor func testAMergeInProgressShowsTheWholeRepository() async throws {
        try await git(["checkout", "-q", "-b", "other", "HEAD~1"])
        try write("src/cart/cart.kt", "other\n")
        try write("src/pay/more.kt", "other\n")
        try await git(["add", "-A"])
        try await git(["commit", "-q", "-m", "Other"])
        try await git(["checkout", "-q", "main"])
        let shop = try await listed()
        store.showOnly("src/pay", in: shop)
        XCTAssertTrue(shop.narrowsChanges && store.listIsNarrowed(shop))
        let merged = try? await git(["merge", "-q", "other"])
        XCTAssertNil(merged, "in conflict")
        try await refresh(shop) { shop.status.operation == .merge }
        XCTAssertEqual(shop.onlyFolder, "src/pay")
        XCTAssertFalse(shop.narrowsChanges)
        XCTAssertEqual(shop.listedFrom, "")
        XCTAssertEqual(shop.leftOut, 0)
        XCTAssertEqual(paths(shop.listed), ["src/cart/cart.kt", "src/pay/more.kt"])
        XCTAssertFalse(store.listIsNarrowed(shop))
        try await git(["merge", "--abort"])
        try await refresh(shop) { shop.status.operation == nil }
        XCTAssertTrue(shop.narrowsChanges && shop.listed.isEmpty)

        // In conflict without one in progress, as a stash brought back can leave files: it is listed wherever it is.
        let change = { (path: String, kind: FileChange.Kind) in FileChange(path: path, oldPath: nil, kind: kind) }
        XCTAssertTrue(OneFolder.belongs("src/pay", change("readme.md", .conflicted)))
        XCTAssertFalse(OneFolder.belongs("src/pay", change("readme.md", .modified)))
        XCTAssertFalse(OneFolder.belongs("src/pay", change("src/payroll/run.kt", .modified)))
    }

    // MARK: Log

    @MainActor func testTheLogIsTheFoldersHistoryWithWhatEachCommitChangedThere() async throws {
        let shop = try await listed()
        /// The commit picked and its files read, as the Log has them on screen.
        func pick(_ commit: Commit?, line: UInt = #line) async throws {
            if let commit { shop.pickCommit(commit.hash) }
            let expected = shop.selectedCommitID
            var done = false
            shop.loadSelectedCommit { done = true }
            try await waitUntil("the commit's files", line: line) { done && shop.selectedCommitID == expected }
        }
        func log(_ subjects: [String], line: UInt = #line) async throws {
            try await waitUntil("\(subjects)", line: line) { !shop.isLoadingLog && shop.commits.map(\.subject) == subjects }
        }
        store.setTab(.log)
        shop.loadLog(reset: true)
        try await log(["Both", "Pay", "Cart", "Start"])
        XCTAssertNotNil(shop.logGraph)
        // A commit that changed nothing in the folder is on screen, with its file.
        let cart = shop.commits[2]
        try await pick(cart)
        XCTAssertEqual(paths(shop.commitFiles), ["src/cart/cart.kt"])

        store.showOnly("src/pay", in: shop)
        try await log(["Both", "Pay", "Start"])
        XCTAssertNil(shop.logGraph, "commits left out leave no lines")
        XCTAssertEqual(shop.selectedCommit?.subject, "Both", "the first, as that one is not listed")
        try await waitUntil("its files") { shop.commitFiles.count == 2 }
        XCTAssertEqual(paths(shop.commitFiles), ["src/pay/api/client.kt", "src/pay/pay.kt"])
        XCTAssertEqual(shop.commitFilesFrom, "src/pay")
        XCTAssertEqual(shop.commitLeftOut, 1)
        // What else it changed is a click away, for this commit alone.
        store.showWholeCommit(in: shop)
        try await waitUntil("all of it") { shop.commitFiles.count == 3 }
        XCTAssertEqual(shop.commitFilesFrom, "")
        XCTAssertEqual([shop.commitLeftOut, shop.commits.count], [0, 3])
        XCTAssertEqual(store.viewer.request?.path, "src/pay/api/client.kt")

        // That one again, picked in the graph: it shows whole, whatever the Log lists.
        shop.graphPicks = [cart]
        try await pick(cart)
        XCTAssertEqual(paths(shop.commitFiles), ["src/cart/cart.kt"])
        XCTAssertEqual(shop.commitFilesFrom, "")
        // The next one is the folder's part again, though it has the file just shown.
        let both = shop.commits[0]
        try await pick(both)
        XCTAssertEqual(paths(shop.commitFiles), ["src/pay/api/client.kt", "src/pay/pay.kt"])
        // Asked for with a file from elsewhere, it shows whole.
        shop.askForCommitFile(both.hash, "src/cart/cart.kt")
        shop.selectedCommitFileID = ChangeRow.fileID("src/cart/cart.kt")
        try await pick(nil)
        XCTAssertEqual(shop.commitFiles.count, 3)
        XCTAssertEqual(shop.selectedCommitFileID, "f:src/cart/cart.kt")

        // The whole history again, the commit on screen still picked.
        let pay = shop.commits[1]
        try await pick(pay)
        store.showWholeRepository(shop)
        try await log(["Both", "Pay", "Cart", "Start"])
        XCTAssertEqual(shop.selectedCommitID, pay.hash)

        // Narrowed while the Log is not on top, it is read once it shows.
        store.setTab(.changes)
        store.showOnly("src/cart", in: shop)
        XCTAssertTrue(shop.commits.isEmpty && shop.commitFiles.isEmpty && shop.selectedCommitID == nil)
        // A file's history is that file's.
        store.showHistory(path: "readme.md", in: shop)
        try await log(["Start"])
        try await waitUntil("its files") { shop.commitFiles.count == 5 }
        store.endHistory()
        try await log(["Both", "Cart", "Start"])
    }

    // MARK: Comparing

    @MainActor func testAComparisonListsTheFoldersFilesAndCountsTheOthers() async throws {
        let shop = try await listed()
        store.compare(with: "HEAD~3", title: "Start", forkPoint: false, in: shop)
        try await waitUntil("the comparison") { !shop.isLoadingCompare && shop.compareChanges.count == 3 }
        XCTAssertEqual(shop.compareLeftOut, [])
        let before = shop.comparePart
        store.showOnly("src/pay", in: shop)
        XCTAssertEqual(paths(shop.compareChanges), ["src/pay/api/client.kt", "src/pay/pay.kt"])
        XCTAssertEqual(shop.compareLeftOut.map(\.path), ["src/cart/cart.kt"])
        XCTAssertEqual(shop.comparedFrom, "src/pay")
        XCTAssertNotEqual(shop.comparePart, before, "the rows are made again")
        XCTAssertNotNil(shop.comparedChange("src/cart/cart.kt"), "one from elsewhere still opens compared")
        XCTAssertTrue(store.listIsNarrowed(shop))
        // Read again, it is sorted out again, and the rows stay as they are.
        let part = shop.comparePart
        var read = false
        let onRefreshed = shop.onRefreshed
        shop.onRefreshed = { read = true; onRefreshed?($0) }
        shop.loadComparison()
        try await waitUntil("the comparison again") { read }
        XCTAssertEqual(shop.comparePart, part)
        XCTAssertEqual(shop.compareLeftOut.count, 1)
        store.showWholeRepository(shop)
        XCTAssertEqual([shop.compareChanges.count, shop.compareLeftOut.count], [3, 0])
        store.endComparison(in: shop)
        XCTAssertTrue(shop.compareChanges.isEmpty && shop.compareLeftOut.isEmpty)

        // A stash is brought back whole, so that is how it is listed.
        for path in ["readme.md", "src/pay/pay.kt"] { try write(path, "stashed\n") }
        try await git(["stash", "-q"])
        store.showOnly("src/pay", in: shop)
        let stashes = await Git.stashes(in: root)
        store.showStash(try XCTUnwrap(stashes.first), in: shop)
        try await waitUntil("the stash") { !shop.isLoadingCompare && !shop.compareChanges.isEmpty }
        XCTAssertEqual(paths(shop.compareChanges), ["readme.md", "src/pay/pay.kt"])
        XCTAssertEqual(shop.comparedFrom, "")
        XCTAssertFalse(store.listIsNarrowed(shop))
    }

    // MARK: Tree

    @MainActor func testTheTreeStartsAtTheFolderAndFindsOnlyWhatIsInIt() async throws {
        let shop = try await changedShop()
        store.showOnly("src/pay", in: shop)
        shop.loadTree()
        try await waitUntil("the tree") { shop.treeIndex != nil && !shop.isLoadingTree }
        func shown() -> [String] { shop.treeRows().map { String(repeating: " ", count: $0.depth) + $0.path } }
        shop.treeExpanded = []
        XCTAssertEqual(shown(), ["src/pay/api", "src/pay/new.kt", "src/pay/pay.kt"])
        shop.treeExpanded.insert("src/pay/api")
        XCTAssertEqual(shown(), ["src/pay/api", " src/pay/api/client.kt", "src/pay/new.kt", "src/pay/pay.kt"])
        // The filter: "src" is on the way to all of them, and finds none.
        for (text, found) in [("pay", ["src/pay/pay.kt"]), ("src", []), ("api", ["src/pay/api/client.kt"]), ("cart", [])] {
            shop.treeFilter = text
            shop.updateTreeFilter()
            try await waitUntil("what \(text) finds") { shop.treeRows().map(\.path) == found }
            // What it found is marked where it is in the whole path.
            for row in shop.treeRows() {
                let path = Array(row.path.utf8)
                XCTAssertEqual(String(decoding: row.positions.map { path[$0] }, as: UTF8.self), text)
            }
        }
        // Still "cart": looked for again once the folder is another.
        store.showOnly("src/cart", in: shop)
        try await waitUntil("the cart") { shop.treeRows().map(\.path) == ["src/cart/cart.kt"] }
        store.showOnly("src/pay", in: shop)
        try await waitUntil("no cart") { shop.treeRows().isEmpty }
        shop.treeFilter = ""
        shop.updateTreeFilter()

        // Select Opened File on one from elsewhere: a click away.
        store.locate("src/cart/cart.kt", in: shop)
        XCTAssertEqual(shop.onlyFolder, "src/pay")
        try XCTUnwrap(store.toastAction).handler()
        XCTAssertNil(shop.onlyFolder)
        XCTAssertEqual(shop.treeSelectedID, TreeRow.fileID("src/cart/cart.kt"))
        store.locate("no/such.kt", in: shop)
        XCTAssertNil(store.toastAction)

        // A branch without the folder: nothing to list, and nothing breaks.
        store.showOnly("src/none", in: shop)
        XCTAssertTrue(shop.treeRows().isEmpty && shop.listed.isEmpty)
    }

    // MARK: Groups

    /// In a group's list, the repository says which of its folders it lists.
    @MainActor func testAGroupListsTheFolderOfANarrowedRepository() async throws {
        let shop = try await changedShop(), folder = base.projectKey
        store.projectGroups = [folder]
        store.showOnly("src/pay", in: shop)
        let members = store.groupMembers(folder)
        XCTAssertEqual(members.map(\.title), ["shop › src/pay"])
        XCTAssertEqual(paths(members[0].changes), Self.pay)
        let key = store.groupListingKey(folder, [shop]), before = store.groupListing(members).rows.count
        store.showWholeRepository(shop)
        XCTAssertNotEqual(store.groupListingKey(folder, [shop]), key, "made again")
        XCTAssertEqual(store.groupMembers(folder).map(\.title), ["shop"])
        XCTAssertGreaterThan(store.groupListing(store.groupMembers(folder)).rows.count, before)
    }
}
