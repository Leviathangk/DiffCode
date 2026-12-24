import XCTest
@testable import DifKit

/// Groups of the user's own in the projects' list (#180): made, named, dragged into and out of, kept, and gone with the last
/// of their projects.
@MainActor
final class ProjectGroupsTests: XCTestCase {
    private var folder: URL!
    private var order: ProjectOrder!
    private var saved: [String: Any] = [:]
    private static let keys = ["projects", "projectGroups", "groupNames", "projectGroupChoices", "setAsideProjects", "removedProjects",
                               "collapsedProjects", "selectedProject", "projectChanges"]

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("groups-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        order = Settings.shared.projectOrder
        Settings.shared.projectOrder = .manual
        for key in Self.keys { saved[key] = UserDefaults.standard.object(forKey: key) }
    }

    override func tearDown() async throws {
        Settings.shared.projectOrder = order
        Settings.shared.save()
        for key in Self.keys { UserDefaults.standard.set(saved[key], forKey: key) }
        try? FileManager.default.removeItem(at: folder)
    }

    /// The main window with these projects, the first one on screen.
    private func store(_ names: [String]) throws -> AppStore {
        let store = AppStore()
        store.projects = try names.map { name in
            let url = folder.appendingPathComponent(name)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            return Project(url: url)
        }
        (store.projectGroups, store.groupNames, store.projectChoices, store.setAsideProjects) = ([], [:], [:], [])
        store.selectedProjectID = store.projects.first?.id
        return store
    }

    private func path(_ name: String) -> String { folder.appendingPathComponent(name).projectKey }

    private func ids(_ store: AppStore, _ names: String...) -> [UUID] {
        names.map { name in store.projects.first { $0.name == name }!.id }
    }

    /// The list as it shows, above the divider and below it: groups in brackets, what is in them or under them indented.
    private func list(_ store: AppStore) -> String {
        func text(_ lines: [ProjectTree.Line]) -> String {
            lines.map { line in
                switch line {
                case .group(let index, _): return "[\(store.groupName(store.projectGroups[index]))]"
                case .project(let row): return String(repeating: ".", count: row.depth) + store.projects[row.index].name
                }
            }.joined(separator: " ")
        }
        let parts = store.projectSections(store.projectLines)
        return parts.aside.isEmpty ? text(parts.kept) : text(parts.kept) + " | " + text(parts.aside)
    }

    private func menu(_ store: AppStore, _ names: String...) throws -> AppStore.GroupMenu {
        try XCTUnwrap(store.groupOffers.menu(for: names.map { name in store.projects.first { $0.name == name }!.id }))
    }

    func testAGroupIsMadeNamedAndLeftAgain() throws {
        let store = try store(["shop", "docs", "billing", "mobile", "shop/plugins/maps"])
        // With no group yet, straight to a new one's name.
        var menu = try menu(store, "billing", "shop")
        XCTAssertEqual(menu.choices, [])
        XCTAssertFalse(menu.canLeave)
        store.askNewGroup(menu.projects)
        var request = try XCTUnwrap(store.dialog)
        XCTAssertNotNil(request.input?.problem(" "))
        XCTAssertNil(request.input?.problem("Web"))
        request.onSubmit(" Web\n")
        // Where the first of them was, in the list's order, what is under one with it.
        XCTAssertEqual(list(store), "[Web] .shop ..maps .billing docs mobile")

        // Into it from the menu: at its end. What is under another project has no group of its own.
        XCTAssertNil(store.groupOffers.menu(for: ids(store, "maps")))
        menu = try self.menu(store, "docs")
        XCTAssertEqual(menu.choices.map(\.name), ["Web"])
        XCTAssertNil(menu.current)
        store.moveToGroup(menu.projects, menu.choices[0].id)
        XCTAssertEqual(list(store), "[Web] .shop ..maps .billing .docs mobile")
        menu = try self.menu(store, "docs")
        XCTAssertEqual(menu.current, menu.choices[0].id)
        XCTAssertTrue(menu.canLeave)
        XCTAssertNil(try self.menu(store, "docs", "mobile").current, "one of them is not in it")

        // Its name is not to be taken twice, but by itself.
        let web = store.projectGroups[0]
        store.askNewGroup(ids(store, "mobile"))
        request = try XCTUnwrap(store.dialog)
        XCTAssertNotNil(request.input?.problem("Web"))
        XCTAssertNil(request.input?.problem("Site"))
        store.askGroupName(web)
        request = try XCTUnwrap(store.dialog)
        XCTAssertEqual(request.input?.text, "Web")
        XCTAssertNil(request.input?.problem("Web"))
        XCTAssertNotNil(request.input?.problem(""))
        request.onSubmit("Site")
        XCTAssertEqual(store.groupName(web), "Site")
        XCTAssertEqual(store.groupTip(web), "Site", "no folder to show")
        XCTAssertEqual(Set(store.projectMatches("site").map { store.projects[$0].name }), ["shop", "docs", "billing"],
                       "a search for the group finds what is in it")

        // Out again: after the group. The group goes with the last one.
        store.takeOutOfGroups(ids(store, "shop", "billing"))
        XCTAssertEqual(list(store), "[Site] .docs shop .maps billing mobile")
        store.takeOutOfGroups(ids(store, "docs"))
        XCTAssertEqual(list(store), "docs shop .maps billing mobile")
        XCTAssertTrue(store.projectGroups.isEmpty && store.groupNames.isEmpty && store.projectChoices.isEmpty)
    }

    func testGroupsAreKeptForTheNextLaunch() throws {
        let store = try store(["shop", "docs", "tools/cli"])
        store.projectGroups = [path("tools")]
        let key = try XCTUnwrap(store.newGroup("Web", with: ids(store, "docs")))
        store.setGroupName("Tooling", of: path("tools"))
        store.takeOutOfGroups(ids(store, "cli"))
        store.toggleCollapsed(group: key)

        _ = NSApplication.shared
        let next = AppStore()
        next.bootstrap()
        defer { next.closeDown() }
        XCTAssertEqual(next.projectGroups, [path("tools"), key])
        XCTAssertEqual(next.groupNames, [key: "Web", path("tools"): "Tooling"])
        XCTAssertEqual(next.projectChoices, [path("docs"): key, path("tools/cli"): ""])
        XCTAssertEqual(list(next), "shop [Web] cli")

        // A window of one folder's repositories has none of them, and offers none.
        let single = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        single.projects = [Project(url: folder.appendingPathComponent("docs"))]
        XCTAssertNil(single.groupOffers.menu(for: single.projects.map(\.id)))
        single.persistProjects()
        XCTAssertEqual(UserDefaults.standard.dictionary(forKey: "groupNames")?.count, 2)
    }

    func testProjectsLeaveTheirFoldersGroupAndGoBack() throws {
        let store = try store(["docs", "tools/cli", "tools/linter", "tools/make"])
        store.projectGroups = [path("tools")]
        XCTAssertEqual(list(store), "docs [tools] .cli .linter .make")
        store.takeOutOfGroups(ids(store, "cli"))
        XCTAssertEqual(list(store), "docs [tools] .linter .make cli")
        let ci = try XCTUnwrap(store.newGroup("CI", with: ids(store, "docs", "linter")))
        XCTAssertEqual(list(store), "[CI] .docs .linter [tools] .make cli")
        // Its folder's group is one it can go back to; not one for the others.
        XCTAssertEqual(try menu(store, "cli").choices.map(\.name), ["CI", "tools"])
        XCTAssertEqual(try menu(store, "docs").choices.map(\.name), ["CI"])
        store.moveToGroup(ids(store, "cli"), path("tools"))
        XCTAssertEqual(list(store), "[CI] .docs .linter [tools] .make .cli")
        XCTAssertEqual(store.projectChoices.count, 2, "nothing to keep for one where its folder is")
        XCTAssertEqual(store.groupProjects(ci).map(\.name), ["docs", "linter"])
        XCTAssertEqual(store.groupProjects(path("tools")).map(\.name), ["make", "cli"])
        // Ungrouped, each is where its folder is again.
        store.ungroup(ci)
        XCTAssertEqual(list(store), "docs [tools] .linter .make .cli")
        // A folder's group can go by another name, and back to its own.
        store.askGroupName(path("tools"))
        let request = try XCTUnwrap(store.dialog)
        XCTAssertNil(request.input?.problem(""), "empty: the folder's own")
        request.onSubmit("Tooling")
        XCTAssertEqual(list(store), "docs [Tooling] .linter .make .cli")
        store.setGroupName("", of: path("tools"))
        XCTAssertTrue(store.groupNames.isEmpty)
        // Out of the group, then the group itself undone: what was kept for it goes too, so that adding the folder again
        // lists all of it.
        store.takeOutOfGroups(ids(store, "linter"))
        store.ungroup(path("tools"))
        XCTAssertTrue(store.projectChoices.isEmpty)
    }

    private func drag(_ store: AppStore, _ name: String) -> AppStore.DraggedProject {
        let project = store.projects.first { $0.name == name }!
        return .init(roots: [project.id], key: project.key, isGroup: false)
    }

    func testADragTakesAProjectInOutAndAlong() throws {
        let store = try store(["shop", "docs", "billing", "mobile", "archive"])
        store.setAsideProjects = [path("archive"), path("mobile")]
        store.newGroup("Web", with: ids(store, "shop"))
        XCTAssertEqual(list(store), "[Web] .shop docs billing | mobile archive")
        func drop(_ name: String, group: Int? = nil, before: String? = nil, aside: Bool = false) -> String {
            store.drop(drag(store, name), at: ProjectDrop(group: group, before: before.map { ids(store, $0)[0] }, aside: aside))
            return list(store)
        }
        // Onto the group, before one in it, along in it, and beside itself.
        XCTAssertEqual(drop("billing", group: 0), "[Web] .shop .billing docs | mobile archive")
        XCTAssertEqual(drop("mobile", group: 0, before: "shop"), "[Web] .mobile .shop .billing docs | archive")
        XCTAssertFalse(store.isSetAside(path("mobile")))
        XCTAssertEqual(drop("mobile", group: 0), "[Web] .shop .billing .mobile docs | archive")
        XCTAssertEqual(drop("billing", group: 0, before: "billing"), "[Web] .shop .billing .mobile docs | archive")
        // Out of it: before the group, at the end, below the divider.
        XCTAssertEqual(drop("mobile", before: "shop"), "mobile [Web] .shop .billing docs | archive")
        // Just above its own group, the first in it.
        XCTAssertEqual(drop("shop", before: "shop"), "mobile shop [Web] .billing docs | archive")
        XCTAssertEqual(drop("shop"), "mobile [Web] .billing docs shop | archive")
        XCTAssertEqual(drop("billing", before: "archive", aside: true), "mobile docs shop | billing archive")
        XCTAssertTrue(store.projectGroups.isEmpty)

        // The group dragged: with all in it, and never into another.
        let web = try XCTUnwrap(store.newGroup("Web", with: ids(store, "shop", "docs")))
        XCTAssertEqual(list(store), "mobile [Web] .docs .shop | billing archive")
        let whole = AppStore.DraggedProject(roots: ids(store, "docs", "shop"), key: web, isGroup: true)
        XCTAssertFalse(store.takes(whole, group: 0))
        XCTAssertTrue(store.takes(drag(store, "mobile"), group: 0))
        store.drop(whole, at: ProjectDrop(before: ids(store, "billing")[0], aside: true))
        XCTAssertEqual(list(store), "mobile | [Web] .docs .shop billing archive")
        // One taken out of a group that is less used is less used.
        store.takeOutOfGroups(ids(store, "shop"))
        XCTAssertEqual(list(store), "mobile | [Web] .docs shop billing archive")
        // A new one made of one that is less used is, too; one made with the first of them above the divider is not.
        store.newGroup("Old", with: ids(store, "archive", "mobile"))
        XCTAssertEqual(list(store), "[Old] .mobile .archive | [Web] .docs shop billing")
        store.newGroup("Rest", with: ids(store, "billing"))
        XCTAssertEqual(list(store), "[Old] .mobile .archive | [Web] .docs shop [Rest] .billing")
    }

    /// A folder's group takes only what is inside the folder.
    func testAFoldersGroupTakesOnlyItsOwn() throws {
        let store = try store(["docs", "tools/cli", "tools/make"])
        store.projectGroups = [path("tools")]
        XCTAssertFalse(store.takes(drag(store, "docs"), group: 0))
        XCTAssertTrue(store.takes(drag(store, "cli"), group: 0))
        store.drop(drag(store, "cli"), at: ProjectDrop(before: ids(store, "docs")[0]))
        XCTAssertEqual(list(store), "cli docs [tools] .make")
        XCTAssertTrue(store.takes(drag(store, "cli"), group: 0), "back to where its folder is")
        store.drop(drag(store, "cli"), at: ProjectDrop(group: 0))
        XCTAssertEqual(list(store), "docs [tools] .make .cli")
        XCTAssertTrue(store.projectChoices.isEmpty)
    }

    /// Ordered by the last change (#142) a drag still goes into a group and out of it; the user's own order keeps the
    /// project beside the group.
    func testADragGoesIntoAGroupInAnyOrder() throws {
        let store = try store(["shop", "docs", "billing"])
        store.newGroup("Web", with: ids(store, "shop"))
        store.settings.projectOrder = .recent
        store.projectChanges = [path("shop"): 1, path("docs"): 2, path("billing"): 3]
        XCTAssertEqual(list(store), "billing docs [Web] .shop")
        store.drop(drag(store, "billing"), at: ProjectDrop(group: 0))
        XCTAssertEqual(list(store), "[Web] .billing .shop docs")
        store.drop(drag(store, "shop"), at: ProjectDrop(before: ids(store, "billing")[0], line: 1))
        XCTAssertEqual(list(store), "[Web] .billing docs shop")
        store.settings.projectOrder = .manual
        XCTAssertEqual(list(store), "[Web] .billing shop docs")
    }

    /// A tab closed by its × comes back where the user had put it.
    func testAProjectRemovedAndBroughtBackIsWhereItWasPut() throws {
        let store = try store(["docs", "tools/cli", "tools/make"])
        store.projectGroups = [path("tools")]
        store.takeOutOfGroups(ids(store, "cli"))
        XCTAssertEqual(list(store), "docs [tools] .make cli")
        store.closeTab(path("tools/cli"))
        XCTAssertEqual(list(store), "docs [tools] .make")
        XCTAssertTrue(store.projectChoices.isEmpty)
        try XCTUnwrap(store.toastAction).handler()
        XCTAssertEqual(list(store), "docs [tools] .make cli")
    }

    /// The tab of a group of the user's own goes by its name; its projects' changes show together, each by its name.
    func testAGroupsTabAndTitles() throws {
        let store = try store(["shop", "docs"])
        let key = try XCTUnwrap(store.newGroup("Web", with: ids(store, "shop", "docs")))
        let tab = try XCTUnwrap(store.projectTabs.first)
        XCTAssertEqual(tab.key, key)
        XCTAssertEqual(store.tabTitle(tab), "Web")
        XCTAssertEqual(store.tabTip(tab, named: true).components(separatedBy: "\n").first, "Web")
        XCTAssertFalse(store.tabTip(tab).contains(key))
        XCTAssertEqual(store.tabKey(of: store.projects[1]), key)
        store.selectGroup(key)
        XCTAssertEqual(store.groupInView, key)
        XCTAssertEqual(store.groupMembers(key).map(\.title), ["shop", "docs"])
    }
}
