import AppKit
import XCTest
@testable import DifKit

/// Terminal tabs divided into panes (#121): splitting, closing, moving between them, and coming back at the next launch.
final class TerminalPanesTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-panes-\(UUID().uuidString)")
        for folder in ["shop/app", "shop/api", "blog"] {
            try FileManager.default.createDirectory(at: root.appendingPathComponent(folder), withIntermediateDirectories: true)
        }
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    @MainActor private func makeStore() -> (AppStore, shop: Project, blog: Project) {
        let store = AppStore()
        let shop = Project(url: root.appendingPathComponent("shop")), blog = Project(url: root.appendingPathComponent("blog"))
        store.projects = [shop, blog]
        store.select(shop)
        return (store, shop, blog)
    }

    @MainActor private func folders(_ terminals: TerminalManager, _ tab: TerminalTab?) -> [String] {
        tab.map { terminals.panes(of: $0).map(\.directory.lastPathComponent) } ?? []
    }

    @MainActor func testASplitStaysInItsTabAndStartsInThePanesFolder() throws {
        let (store, shop, _) = makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let first = try XCTUnwrap(terminals.open(in: shop, directory: shop.url.appendingPathComponent("app")))
        let second = try XCTUnwrap(terminals.split(.row))
        let third = try XCTUnwrap(terminals.split(.column))
        XCTAssertEqual(terminals.tabs.count, 1, "one row in the list")
        XCTAssertFalse(terminals.listShown(sidebarVisible: true), "panes are not tabs (#76)")
        let tab = try XCTUnwrap(terminals.shownTab(in: shop))
        XCTAssertEqual(tab.panes, .split(.row, ratio: 0.5, .pane(first.id), .split(.column, ratio: 0.5, .pane(second.id), .pane(third.id))))
        XCTAssertEqual(folders(terminals, tab), ["app", "app", "app"])
        XCTAssertEqual(third.projectID, shop.id)
        XCTAssertEqual(terminals.shown(in: shop)?.id, third.id, "the new pane is the one used")
        XCTAssertEqual(terminals.active(for: shop)?.id, third.id)

        terminals.moveFocus(.left)
        XCTAssertEqual(terminals.shown(in: shop)?.id, first.id)
        terminals.moveFocus(.left)
        XCTAssertEqual(terminals.shown(in: shop)?.id, first.id, "nothing further left")
        terminals.moveFocus(.right)
        XCTAssertEqual(terminals.shown(in: shop)?.id, second.id)
        terminals.stepPane(-1)
        XCTAssertEqual(terminals.shown(in: shop)?.id, first.id)
        terminals.stepPane(-1)
        XCTAssertEqual(terminals.shown(in: shop)?.id, third.id, "around the end")

        // A second tab brings the list; the first one is as it was left.
        terminals.open(in: shop)
        XCTAssertTrue(terminals.listShown(sidebarVisible: true))
        XCTAssertEqual(terminals.tabs.count, 2)
        terminals.select(number: 1)
        XCTAssertEqual(terminals.shown(in: shop)?.id, third.id)
    }

    @MainActor func testClosingTakesPanesThenTheTab() throws {
        let (store, shop, blog) = makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let first = try XCTUnwrap(terminals.open(in: shop))
        let second = try XCTUnwrap(terminals.split(.row))
        let third = try XCTUnwrap(terminals.split(.column))
        let tab = try XCTUnwrap(terminals.tab(of: first))
        // One that isn't used goes, by its own shell's exit say: the used one stays used.
        terminals.sessionEnded(second)
        XCTAssertEqual(terminals.tab(tab.id)?.panes, .split(.row, ratio: 0.5, .pane(first.id), .pane(third.id)))
        XCTAssertEqual(terminals.shown(in: shop)?.id, third.id)
        // The used one goes: the pane beside it is next.
        terminals.close(third)
        XCTAssertEqual(terminals.tab(tab.id)?.panes, .pane(first.id))
        XCTAssertEqual(terminals.shown(in: shop)?.id, first.id)
        XCTAssertTrue(terminals.isVisible)
        terminals.close(first)
        XCTAssertTrue(terminals.tabs.isEmpty)
        XCTAssertTrue(terminals.sessions.isEmpty)
        XCTAssertFalse(terminals.isVisible, "the panel goes with the last tab")

        // A tab closed as a whole takes its panes along; the other project's are left.
        terminals.open(in: blog, takeFocus: false)
        terminals.open(in: shop)
        terminals.split(.row)
        terminals.close(try XCTUnwrap(terminals.shownTab(in: shop)))
        XCTAssertEqual(terminals.sessions.map(\.projectID), [blog.id])
        XCTAssertEqual(terminals.tabs.map(\.projectID), [blog.id])
    }

    @MainActor func testTheRowsLightSpeaksForEveryPane() throws {
        let (store, shop, _) = makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let first = try XCTUnwrap(terminals.open(in: shop))
        terminals.split(.row)
        first.needsAttention = true
        let tab = try XCTUnwrap(terminals.shownTab(in: shop))
        XCTAssertTrue(terminals.panes(of: tab).contains(where: \.needsAttention))
        XCTAssertTrue(terminals.needsAttention(shop))
    }

    @MainActor func testPanesComeBackNextTime() throws {
        let (store, shop, blog) = makeStore()
        let terminals = store.terminals
        terminals.open(in: shop, directory: shop.url.appendingPathComponent("app"))
        terminals.split(.row)
        terminals.moveFocus(.left)
        let tab = try XCTUnwrap(terminals.shownTab(in: shop))
        terminals.setPaneRatio(0.25, at: [], in: tab.id)
        terminals.open(in: blog, takeFocus: false)
        let saved = terminals.tabsToSave()
        terminals.terminateAll()
        XCTAssertEqual(saved.count, 2)
        XCTAssertEqual(saved[0].panes?.encoded, ["r0.25", "=\(shop.url.path)/app", "=\(shop.url.path)/app"])
        XCTAssertEqual(saved[0].activePane, 0)
        XCTAssertNil(saved[1].panes, "a tab of one pane is saved as it always was")

        // The layout comes back, a pane whose folder is gone in the project's own; through what the settings hold.
        let (next, shop2, _) = makeStore()
        defer { next.terminals.terminateAll() }
        var changed = saved[0]
        changed.panes = .split(.row, ratio: 0.25, .pane("\(shop.url.path)/api"), .split(.column, ratio: 0.5, .pane("/no/such/folder"), .pane(shop.url.path)))
        changed.activePane = 1
        next.terminals.pendingTabs = [changed, saved[1]].compactMap { SavedTerminalTab(plist: $0.plist) }
        XCTAssertTrue(next.terminals.restoreTabs(for: shop2))
        let back = try XCTUnwrap(next.terminals.shownTab(in: shop2))
        XCTAssertEqual(folders(next.terminals, back), ["api", "shop", "shop"])
        XCTAssertEqual(next.terminals.shown(in: shop2)?.id, back.panes.panes[1])
        XCTAssertNil(next.terminals.focusedID)
        XCTAssertEqual(next.terminals.tabsToSave()[0].panes?.encoded, ["r0.25", "=\(shop.url.path)/api", "c0.5", "=\(shop.url.path)", "=\(shop.url.path)"])
        XCTAssertEqual(next.terminals.pendingTabs.count, 1, "the other project's wait")
    }

    /// ⌘D divides a terminal and shows the diff elsewhere: one key, two commands, and changing one leaves the other.
    @MainActor func testPaneKeysShareTheKeyboardWithTheOthers() {
        let store = AppStore()
        let before = store.settings.shortcuts
        defer {
            store.settings.shortcuts = before
            store.settings.save()
        }
        store.settings.shortcuts = [:]
        XCTAssertEqual(store.shortcutLabel("term.splitRight"), "⌘D")
        XCTAssertEqual(store.shortcutLabel("nav.showDiff"), "⌘D")
        XCTAssertEqual(store.shortcutLabel("term.paneLeft"), "⌃⌘←")
        store.setShortcut("nav.showDiff", key: "j", modifiers: [.command, .control])
        store.setShortcut("nav.showDiff", key: "d", modifiers: .command)
        XCTAssertEqual(store.shortcutLabel("term.splitRight"), "⌘D")
        store.setShortcut("term.splitDown", key: "d", modifiers: .command)
        XCTAssertEqual(store.shortcutLabel("term.splitRight"), "", "two panes' commands can't share one")
        XCTAssertEqual(store.shortcutLabel("nav.showDiff"), "⌘D")

        // No two commands that count at the same time have one key.
        store.settings.shortcuts = [:]
        for inTerminal in [false, true] {
            let keys = store.commands.filter { !$0.key.isEmpty && $0.inTerminal == inTerminal }.map(\.shortcut)
            XCTAssertEqual(keys.count, Set(keys).count, "\(Dictionary(grouping: keys) { $0 }.filter { $1.count > 1 }.keys)")
        }
    }
}
