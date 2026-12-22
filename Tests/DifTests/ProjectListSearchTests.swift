import AppKit
import XCTest
@testable import DifKit

/// The projects' list while searching, folded all at once, and typed into (#132).
final class ProjectListSearchTests: XCTestCase {
    private let paths = ["/w/ws", "/w/other", "/w/ws/api", "/w/ws/web", "/w/ws/api/services/core", "/w/ws-2"]

    private func shown(_ rows: [ProjectTree.Row]) -> [String] {
        rows.map { String(repeating: "  ", count: $0.depth) + paths[$0.index] + ($0.hasChildren ? " ▸" : "") }
    }

    /// The arrows stay while searching, for what is still under a row: a project found with nothing found inside
    /// it has none. Folding during the search hides what is under the row, and nothing else.
    func testASearchKeepsItsArrowsAndFoldsOnItsOwn() {
        let found: Set<Int> = [4, 5]  // "/w/ws/api/services/core" and "/w/ws-2"
        XCTAssertEqual(shown(ProjectTree.rows(paths: paths, matching: { found.contains($0) })),
                       ["/w/ws ▸", "  /w/ws/api ▸", "    /w/ws/api/services/core", "/w/ws-2"])
        XCTAssertEqual(shown(ProjectTree.rows(paths: paths, matching: { found.contains($0) }, collapsed: ["/w/ws/api"])),
                       ["/w/ws ▸", "  /w/ws/api ▸", "/w/ws-2"])
        // "api" found alone: "/w/ws/web" and what is inside "api" are not, so "api" has nothing to fold.
        XCTAssertEqual(shown(ProjectTree.rows(paths: paths, matching: { $0 == 2 })), ["/w/ws ▸", "  /w/ws/api"])
        XCTAssertEqual(shown(ProjectTree.rows(paths: paths, matching: { $0 == 2 }, collapsed: ["/w/ws"])), ["/w/ws ▸"])
    }

    func testTheWordsFoundAreMarkedInTheName() {
        func marked(_ name: String, _ query: String) -> [String] {
            ProjectTree.matchRanges(in: name, query: query).map { String(name[$0]) }
        }
        XCTAssertEqual(marked("belray-market", "MAR bel"), ["bel", "mar"])
        XCTAssertEqual(marked("belray-market", "mark ark"), ["mark"], "overlapping words are one mark")
        XCTAssertEqual(marked("Café", "cafe"), ["Café"])
        XCTAssertEqual(marked("core", "web"), [])
        XCTAssertEqual(marked("core", ""), [])
    }

    func testOnlyACharacterToTypeOpensTheSearch() {
        XCTAssertTrue(AppStore.opensProjectSearch("a", flags: []))
        XCTAssertTrue(AppStore.opensProjectSearch("A", flags: .shift))
        XCTAssertTrue(AppStore.opensProjectSearch("7", flags: []))
        XCTAssertTrue(AppStore.opensProjectSearch("-", flags: []))
        XCTAssertTrue(AppStore.opensProjectSearch("中", flags: []))
        XCTAssertFalse(AppStore.opensProjectSearch("a", flags: .command), "⌘ shortcuts stay shortcuts")
        XCTAssertFalse(AppStore.opensProjectSearch("a", flags: .control))
        XCTAssertFalse(AppStore.opensProjectSearch("a", flags: .option))
        XCTAssertFalse(AppStore.opensProjectSearch(" ", flags: []), "Space")
        XCTAssertFalse(AppStore.opensProjectSearch("\r", flags: []), "Return")
        XCTAssertFalse(AppStore.opensProjectSearch("\t", flags: []), "Tab")
        XCTAssertFalse(AppStore.opensProjectSearch("\u{7f}", flags: []), "Delete")
        XCTAssertFalse(AppStore.opensProjectSearch("\u{1b}", flags: []), "Escape")
        XCTAssertFalse(AppStore.opensProjectSearch("\u{F700}", flags: .function), "an arrow")
        XCTAssertFalse(AppStore.opensProjectSearch("\u{F704}", flags: []), "F1")
        XCTAssertFalse(AppStore.opensProjectSearch("", flags: []))
    }

    @MainActor private func makeStore() -> (AppStore, [Project]) {
        let paths = ["/w/ws", "/w/ws/api", "/w/ws/api/core", "/g/a", "/g/b", "/w/other"]
        let projects = paths.map { Project(url: URL(fileURLWithPath: $0)) }
        let store = AppStore(single: SingleRepository(folder: URL(fileURLWithPath: "/"), roots: [], inRepository: false))
        store.projects = projects
        store.projectGroups = ["/g"]
        return (store, projects)
    }

    @MainActor private func lines(_ store: AppStore) -> [String] {
        let lines = store.isSearchingProjects ? store.projectLines(matching: store.projectMatches(store.projectSearchQuery)) : store.projectLines
        return lines.map { line in
            switch line {
            case .group(let index, _): return "[" + store.projectGroups[index] + "]"
            case .project(let row): return String(repeating: "  ", count: row.depth) + store.projects[row.index].key
            }
        }
    }

    /// Collapse All folds every row that can, inside others too, and Expand All opens them; during a search they act
    /// on what it found only, and the list's own folding is there again once the search ends.
    @MainActor func testExpandAndCollapseAllAndTheSearchFoldsOnItsOwn() {
        let (store, projects) = makeStore()
        XCTAssertTrue(store.hasFoldingProjects)
        XCTAssertEqual(store.foldableProjectKeys, ["/w/ws", "/w/ws/api", "/g"])
        XCTAssertFalse(store.canExpandAllProjects)
        XCTAssertTrue(store.canCollapseAllProjects)

        store.selectedProjectID = projects[2].id
        store.collapseAllProjects()
        XCTAssertEqual(store.collapsedProjects, ["/w/ws", "/w/ws/api", "/g"])
        XCTAssertEqual(store.selectedProjectID, projects[0].id, "the selection goes to the row it was folded into")
        XCTAssertEqual(lines(store), ["/w/ws", "[/g]", "/w/other"])
        XCTAssertFalse(store.canCollapseAllProjects)

        // A search shows what it finds, folded or not, with its arrows; folding during it is for it alone.
        store.projectSearch = "core"
        XCTAssertTrue(store.isSearchingProjects)
        XCTAssertEqual(lines(store), ["/w/ws", "  /w/ws/api", "    /w/ws/api/core"])
        XCTAssertFalse(store.isProjectCollapsed("/w/ws/api"))
        XCTAssertEqual(store.foldableProjectKeys, ["/w/ws", "/w/ws/api"], "the group has nothing found")
        store.toggleCollapsed(projects[1])
        XCTAssertEqual(lines(store), ["/w/ws", "  /w/ws/api"])
        XCTAssertEqual(store.searchCollapsed, ["/w/ws/api"])
        XCTAssertEqual(store.collapsedProjects, ["/w/ws", "/w/ws/api", "/g"], "the list's own folding is left alone")
        store.expandAllProjects()
        XCTAssertEqual(lines(store), ["/w/ws", "  /w/ws/api", "    /w/ws/api/core"])
        store.collapseAllProjects()
        XCTAssertEqual(lines(store), ["/w/ws"])
        // Each new search starts open.
        store.projectSearch = "cor"
        XCTAssertEqual(store.searchCollapsed, [])
        XCTAssertEqual(lines(store), ["/w/ws", "  /w/ws/api", "    /w/ws/api/core"])
        // A group folds during a search too.
        store.projectSearch = "b"
        XCTAssertEqual(lines(store), ["[/g]", "  /g/b"])
        store.toggleCollapsed(group: "/g")
        XCTAssertEqual(lines(store), ["[/g]"])
        XCTAssertEqual(store.collapsedProjects, ["/w/ws", "/w/ws/api", "/g"])

        store.projectSearch = nil
        XCTAssertEqual(store.searchCollapsed, [])
        XCTAssertEqual(lines(store), ["/w/ws", "[/g]", "/w/other"])
        store.expandAllProjects()
        XCTAssertEqual(store.collapsedProjects, [])
        XCTAssertEqual(lines(store), ["/w/ws", "  /w/ws/api", "    /w/ws/api/core", "[/g]", "  /g/a", "  /g/b", "/w/other"])
    }

    /// Typing in the list opens the search with the key for the field to type; Up and Down move through the rows.
    @MainActor func testTypingInTheListOpensItsSearch() throws {
        let (store, projects) = makeStore()
        func key(_ characters: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) throws -> NSEvent {
            try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: 0,
                                           context: nil, characters: characters, charactersIgnoringModifiers: characters,
                                           isARepeat: false, keyCode: code))
        }
        store.selectedProjectID = projects[0].id
        XCTAssertTrue(store.handleProjectsKey(try key("\u{F701}", 125, .function)))
        XCTAssertEqual(store.selectedProjectID, projects[1].id, "Down: the next row")
        XCTAssertTrue(store.handleProjectsKey(try key("\u{F700}", 126, .function)))
        XCTAssertEqual(store.selectedProjectID, projects[0].id, "Up: back")
        XCTAssertNil(store.projectSearch)

        XCTAssertFalse(store.handleProjectsKey(try key("c", 8, .command)), "⌘C is left to the menus")
        XCTAssertFalse(store.handleProjectsKey(try key(" ", 49)))
        XCTAssertNil(store.projectSearch)
        let token = store.projectSearchFocusToken
        XCTAssertTrue(store.handleProjectsKey(try key("c", 8)))
        XCTAssertEqual(store.projectSearch, "", "open, for the field to type the key itself")
        XCTAssertEqual(store.projectSearchKey?.characters, "c")
        XCTAssertTrue(store.projectSearchFromList)
        XCTAssertEqual(store.projectSearchFocusToken, token + 1)
    }

    /// The command for a key of the user's own (#155): it opens the search, or goes back to one already open with what was
    /// typed.
    @MainActor func testACommandOpensTheSearchAndKeepsWhatWasTyped() throws {
        let (store, _) = makeStore()
        let command = try XCTUnwrap(store.commands.first { $0.id == "nav.searchProjects" })
        XCTAssertEqual(command.key, "", "no key until the user gives it one")
        XCTAssertEqual(command.isEnabled?(), true)
        store.sidebarVisible = false
        let token = store.projectSearchFocusToken
        command.action()
        XCTAssertTrue(store.sidebarVisible, "the search is in the sidebar")
        XCTAssertEqual(store.projectSearch, "")
        XCTAssertEqual(store.projectSearchFocusToken, token + 1)
        store.projectSearch = "core"
        store.projectSearchFromList = true
        command.action()
        XCTAssertEqual(store.projectSearch, "core")
        XCTAssertEqual(store.projectSearchFocusToken, token + 2)
        XCTAssertFalse(store.projectSearchFromList, "Escape goes on to the changes, not to the list")
        XCTAssertFalse(store.allProjectsShown)
        store.projects = []
        XCTAssertEqual(command.isEnabled?(), false)
    }
}
