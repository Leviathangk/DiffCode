import SwiftUI
import XCTest
@testable import DifKit

/// Two branches picked together in the Git graph's list, compared with each other whichever is checked out.
final class BranchPairTests: XCTestCase {
    private var root: URL!
    private var store: AppStore!
    private var shop: Project!

    /// feature/cart is checked out; search and prices each forked from main with a file of their own.
    @MainActor override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("diffcode-pair-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        for line in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                     ["config", "commit.gpgsign", "false"]] { try await git(line) }
        try await commit("readme.md", "Shop\n")
        for (name, file, text) in [("prices", "prices.txt", "9.50\n12.00\n"), ("search", "search.txt", "find by name\n")] {
            try await git(["checkout", "-q", "-b", name, "main"])
            try await commit(file, text)
        }
        try await git(["checkout", "-q", "-b", "feature/cart", "main"])
        store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        store.settings.gitGraphBranches = true
        shop = Project(url: root)
        store.viewer.attach(CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 900, height: 400)))
        store.addInstalled(shop)
        store.select(shop)
        // Shown already where another run of the tests left it so.
        if !store.graphVisible { store.toggleGraph() }
        try await waitUntil("the branches") { self.names == ["feature/cart", "main", "prices", "search"] }
    }

    @MainActor override func tearDown() async throws {
        shop.stopWatching()
        store.graphVisible = false
        store.settings.save()
        store.closeDown()
        (store, shop) = (nil, nil)
        try? FileManager.default.removeItem(at: root)
    }

    @discardableResult private func git(_ arguments: [String]) async throws -> String {
        String(decoding: try await Git.run(arguments, in: root), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func commit(_ file: String, _ text: String) async throws {
        try text.write(to: root.appendingPathComponent(file), atomically: true, encoding: .utf8)
        try await git(["add", "-A"])
        try await git(["commit", "-q", "-m", file])
    }

    @MainActor private func waitUntil(_ what: String, _ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("timed out: \(what)", file: file, line: line)
    }

    @MainActor private var names: [String] { store.gitGraph.refs.filter { $0.name.hasPrefix("refs/heads/") }.map(\.shortName).sorted() }

    @MainActor private func row(_ name: String) throws -> GitGraphModel.BranchRow {
        try XCTUnwrap(store.gitGraph.branchRows.first { $0.id == "ref:refs/heads/\(name)" }, name)
    }

    /// Several rows picked with ⇧ stay picked, as they do with ⌘: both write the rows first and the main one after them.
    @MainActor func testASecondBranchPickedInTheListKeepsTheFirst() async throws {
        let model = store.gitGraph
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1100, height: 500), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: DockedGitGraph(project: shop).environment(store))
        defer {
            window.contentView = nil
            window.close()
        }
        func list(in view: NSView?) -> KeyCatcher.CatcherView? {
            guard let view else { return nil }
            if let found = view as? KeyCatcher.CatcherView, found.identifier?.rawValue == KeyboardListName.branches { return found }
            return view.subviews.lazy.compactMap { list(in: $0) }.first
        }
        func press(_ code: UInt16, _ modifiers: NSEvent.ModifierFlags = []) throws {
            let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0, windowNumber: window.windowNumber,
                                         context: nil, characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: code)
            try XCTUnwrap(list(in: window.contentView)).keyDown(with: try XCTUnwrap(event))
        }
        try await waitUntil("the list") { list(in: window.contentView) != nil }
        let prices = try row("prices"), search = try row("search")
        model.pick(prices)
        try press(125, .shift)
        XCTAssertEqual(model.selectedBranchIDs, [prices.id, search.id])
        XCTAssertEqual(model.scope, .refs(["refs/heads/prices", "refs/heads/search"]))
        XCTAssertEqual(model.selectedBranchID, search.id)
        try press(126)
        XCTAssertEqual(model.selectedBranchIDs, [prices.id])
        XCTAssertEqual(model.scope, .refs(["refs/heads/prices"]))
    }

    @MainActor func testTwoBranchesPickedTogetherAreCompared() async throws {
        let model = store.gitGraph, rows = model.branchRows
        let prices = try row("prices"), search = try row("search"), main = try row("main")
        func titles(_ row: GitGraphModel.BranchRow) throws -> [String] { try XCTUnwrap(model.branchMenu(for: row)).items.map(\.title) }
        model.pick(search)
        let alone = try titles(search)
        // As the list has a ⌘-click: the rows, then the main one.
        model.pick(rows: [search.id, prices.id], in: rows)
        model.pick(main: prices.id, in: rows)
        let menu = try XCTUnwrap(model.branchMenu(for: prices))
        XCTAssertEqual(Array(menu.items.map(\.title).prefix(3)),
                       [L("Compare search with prices", "比较 search 与 prices"),
                        L("Show Changes on prices Since Forking from search", "查看 prices 自与 search 分叉以来的变更"), ""])
        // The same on the other of the two, and nothing more on a branch beside them.
        XCTAssertEqual(Array(try titles(search).dropFirst(3)), alone)
        XCTAssertEqual(try titles(search).first, menu.items[0].title)
        XCTAssertNotEqual(try titles(main).first, menu.items[0].title)

        var files: [String] { shop.compareChanges.map { "\($0.kind) \($0.path)" } }
        var compared: Bool { shop.compareCounts != nil && !shop.isLoadingCompare && !shop.compareChanges.isEmpty }
        func choose(_ item: NSMenuItem) { _ = item.target?.perform(item.action, with: item) }
        /// The titles over the two sides of `path`, without the commits.
        func sides(_ path: String) async throws -> [String] {
            let change = try XCTUnwrap(shop.compareChanges.first { $0.path == path }), comparison = try XCTUnwrap(shop.comparison)
            let request = shop.request(compared: change, with: comparison, ignoreWhitespace: false)
            store.viewer.open(request)
            try await waitUntil("the diff of \(path)") { store.viewer.request == request && !store.viewer.isLoading && store.viewer.document != nil }
            let titles = store.titlesOnScreen(try XCTUnwrap(store.viewer.document))
            return [titles.left, titles.right].map { $0.components(separatedBy: " · ").first ?? "" }
        }

        choose(menu.items[0])
        try await waitUntil("the comparison") { compared }
        XCTAssertEqual(files, ["added prices.txt", "deleted search.txt"])
        let first = try XCTUnwrap(shop.comparison)
        XCTAssertTrue(first.isBetweenRefs)
        XCTAssertEqual([first.title, first.other?.title], ["search", "prices"])
        XCTAssertEqual(shop.compareCounts, CompareCounts(newer: 1, older: 1))
        var shown = try await sides("prices.txt")
        XCTAssertEqual(shown, ["search", "prices"])

        // The other way round, and back.
        store.swapComparison(in: shop)
        try await waitUntil("the comparison the other way round") { compared }
        XCTAssertEqual(files, ["deleted prices.txt", "added search.txt"])
        shown = try await sides("prices.txt")
        XCTAssertEqual(shown, ["prices", "search"])
        store.swapComparison(in: shop)
        try await waitUntil("the comparison as it was") { compared }
        XCTAssertEqual(shop.comparison, first)

        // Since they forked: only what the second did, also swapped.
        choose(menu.items[1])
        try await waitUntil("since they forked") { compared && files.count == 1 }
        XCTAssertEqual(files, ["added prices.txt"])
        shown = try await sides("prices.txt")
        XCTAssertEqual(shown, [L("Fork from search", "与 search 的分叉点"), "prices"])
        store.swapComparison(in: shop)
        try await waitUntil("since they forked, the other way round") { compared && files.count == 1 }
        XCTAssertEqual(files, ["added search.txt"])
        let tip = try await git(["rev-parse", "search"])
        XCTAssertEqual(shop.comparison?.head, tip)

        // A branch moves with its commits, and one that is deleted says so.
        try await git(["checkout", "-q", "search"])
        try await commit("more.txt", "by price, too\n")
        shop.refresh()
        try await waitUntil("the new commit") { files.count == 2 }
        try await git(["checkout", "-q", "main"])
        try await git(["branch", "-q", "-D", "search"])
        shop.refresh()
        try await waitUntil("the branch gone") { shop.compareError != nil }
        XCTAssertEqual(shop.compareError?.hasPrefix("search"), true)
        XCTAssertEqual(files.count, 2)
    }

    /// The working tree is always on the right, and what a stash holds is not two branches.
    func testOnlyTwoCommitsCanBeSwapped() {
        XCTAssertNil(Comparison(target: "refs/heads/main", title: "main", forkPoint: false, base: "a").swapped)
        let two = Comparison(target: "a", title: "a", forkPoint: false, base: "a", other: .init(target: "b", title: "b", hash: "b"))
        XCTAssertEqual(two.swapped, Comparison(target: "b", title: "b", forkPoint: false, base: "b", other: .init(target: "a", title: "a", hash: "a")))
        XCTAssertFalse(two.isBetweenRefs)
        XCTAssertFalse(two.hasSameEnds(as: two.swapped!))
    }
}
