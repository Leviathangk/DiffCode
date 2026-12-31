import XCTest
@testable import DifKit

/// `diffcode terminal` tabs in folders of no project (DC-TERM-TABFIX-1230): which project holds the folder, which
/// tabs belong to the project on screen, and that a tab opened by a request is the one picked, in front and in focus.
final class TerminalOpenTabsTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-open-tabs-\(UUID().uuidString)")
            .resolvingSymlinksInPath()
        for folder in ["shop", "blog", "elsewhere/selfrepo"] {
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

    private var elsewhere: URL { root.appendingPathComponent("elsewhere/selfrepo") }

    // MARK: Attribution

    /// A folder inside a registered project goes to it; one inside a group folder (a workspace holding projects) goes
    /// to the project on screen when that one is in the group, else the group's last; anything else to none.
    func testAFolderIsAttributedToTheDeepestProjectOrItsGroupFolderOrNothing() {
        let work = URL(fileURLWithPath: "/Users/me/orchestra")
        let projects: [(id: String, folder: URL)] = [
            ("coord", work.appendingPathComponent("coord")),
            ("integration", work.appendingPathComponent("integration")),
        ]
        let groups = [(folder: work, members: ["coord", "integration"])]
        XCTAssertEqual(TerminalRequest.resolvedOwner(of: work.appendingPathComponent("coord/src"), among: projects,
                                                     groups: groups, current: "integration"), "coord")
        XCTAssertEqual(TerminalRequest.resolvedOwner(of: work.appendingPathComponent(".selfrepo"), among: projects,
                                                     groups: groups, current: "coord"), "coord")
        XCTAssertEqual(TerminalRequest.resolvedOwner(of: work.appendingPathComponent(".selfrepo"), among: projects,
                                                     groups: groups, current: "other"), "integration")
        // A folder that merely shares a name's beginning is not inside it, and nothing that holds it is nil.
        XCTAssertNil(TerminalRequest.resolvedOwner(of: URL(fileURLWithPath: "/Users/me/orchestra-old/x"), among: projects,
                                                   groups: groups, current: "coord"))
        XCTAssertNil(TerminalRequest.resolvedOwner(of: URL(fileURLWithPath: "/tmp"), among: projects,
                                                   groups: groups, current: "coord"))
    }

    // MARK: Tabs of no project

    @MainActor func testATabOpenedInAFolderOfNoProjectIsListedAndShownInTheCurrentProject() throws {
        let (store, shop, _) = makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let session = try XCTUnwrap(terminals.openInFolder(elsewhere))
        let tab = try XCTUnwrap(terminals.tab(of: session))
        XCTAssertNil(tab.projectID, "a folder of no project opens a tab of no project")
        XCTAssertEqual(terminals.homeTabProjectID, shop.id, "pinned to the project on screen")
        XCTAssertTrue(terminals.isVisible)
        XCTAssertEqual(terminals.selectedID, tab.id)
        XCTAssertTrue(session.wantsFocus, "its terminal takes the keyboard once shown")
        XCTAssertEqual(terminals.listedTabs.map(\.id), [tab.id])
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, tab.id)
        XCTAssertEqual(terminals.shown(in: shop)?.id, session.id)
        XCTAssertEqual(terminals.active(for: shop)?.id, session.id)
    }

    @MainActor func testClosingTheProjectsOwnTabKeepsItsHomeTabsShownAndListed() throws {
        let (store, shop, _) = makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let first = try XCTUnwrap(terminals.openInFolder(elsewhere, takeFocus: false))
        let second = try XCTUnwrap(terminals.openInFolder(elsewhere, takeFocus: false))
        let firstTab = try XCTUnwrap(terminals.tab(of: first)), secondTab = try XCTUnwrap(terminals.tab(of: second))
        let own = try XCTUnwrap(terminals.open(in: shop))
        let ownTab = try XCTUnwrap(terminals.tab(of: own))
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, ownTab.id)
        XCTAssertTrue(terminals.listShown)

        // Closing the project's own tab: the home tabs stay shown, active and listed.
        terminals.close(ownTab)
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, secondTab.id)
        XCTAssertEqual(terminals.shown(in: shop)?.id, second.id)
        XCTAssertEqual(terminals.active(for: shop)?.id, second.id)
        XCTAssertTrue(terminals.listShown)
        XCTAssertEqual(Set(terminals.listedTabs.map(\.id)), [firstTab.id, secondTab.id])

        // Picking one by its number works as any tab does.
        terminals.select(number: 1)
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, firstTab.id)
        XCTAssertEqual(terminals.active(for: shop)?.id, first.id)
    }

    @MainActor func testClosingAnotherProjectsTabLeavesTheHomeTabShown() throws {
        let (store, shop, blog) = makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        let home = try XCTUnwrap(terminals.openInFolder(elsewhere))
        let homeTab = try XCTUnwrap(terminals.tab(of: home))
        let other = try XCTUnwrap(terminals.open(in: blog, takeFocus: false))
        let otherTab = try XCTUnwrap(terminals.tab(of: other))
        store.select(shop)
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, homeTab.id, "another project's tab is not this one's")

        terminals.close(otherTab)
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, homeTab.id)
        XCTAssertEqual(terminals.shown(in: shop)?.id, home.id)
        XCTAssertEqual(terminals.listedTabs.map(\.id), [homeTab.id])
    }

    // MARK: Picking and focus

    @MainActor func testOpeningSeveralTabsInARowPicksAndFocusesTheLastOne() throws {
        let (store, shop, _) = makeStore()
        let terminals = store.terminals
        defer { terminals.terminateAll() }
        terminals.isVisible = false
        XCTAssertNil(terminals.selectedID)
        _ = try XCTUnwrap(terminals.openInFolder(elsewhere))
        _ = try XCTUnwrap(terminals.openInFolder(elsewhere))
        let last = try XCTUnwrap(terminals.openInFolder(elsewhere))
        let lastTab = try XCTUnwrap(terminals.tab(of: last))
        XCTAssertTrue(terminals.isVisible)
        XCTAssertEqual(terminals.selectedID, lastTab.id)
        XCTAssertEqual(terminals.shownTab(in: shop)?.id, lastTab.id)
        XCTAssertEqual(terminals.shown(in: shop)?.id, last.id)
        XCTAssertTrue(last.wantsFocus)
        XCTAssertEqual(terminals.listedTabs.map(\.id).last, lastTab.id)
        XCTAssertEqual(terminals.listedTabs.count, 3)

        // A project's own tab opened after them is the one picked too.
        let project = try XCTUnwrap(terminals.open(in: shop))
        XCTAssertEqual(terminals.selectedID, terminals.tab(of: project)?.id)
        XCTAssertEqual(terminals.shown(in: shop)?.id, project.id)
        XCTAssertTrue(project.wantsFocus)
    }
}
