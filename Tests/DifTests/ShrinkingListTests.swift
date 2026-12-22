import SwiftUI
import XCTest
@testable import DifKit

/// Lists on screen while what they show goes away: SwiftUI can draw a row of the old list once more, when the files or
/// projects its places were for are gone already. Committing everything closed DiffCode that way (#159, #160). A row that
/// traps takes the test process with it.
@MainActor
final class ShrinkingListTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-shrinking-\(UUID().uuidString)")

    private func project(_ path: String) -> Project {
        let project = Project(url: folder.appendingPathComponent(path))
        project.hasLoaded = true
        return project
    }

    private func change(_ project: Project, to count: Int) {
        var fresh = project.status
        fresh.changes = (0..<count).map { FileChange(path: "src/part\($0 / 4)/file\($0).txt", oldPath: nil, kind: $0 % 3 == 2 ? .untracked : .modified) }
        project.status = fresh
    }

    /// Draws `view` in a window that is never shown, and once more after each step.
    private func draw(_ store: AppStore, _ view: some View, steps: [() -> Void]) {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 640), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: view.environment(store))
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.2))
        for step in steps {
            step()
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        window.contentView = nil
        window.close()
        store.closeDown()
    }

    private func store(_ projects: [Project]) -> AppStore {
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        store.projects = projects
        store.selectedProjectID = projects.first?.id
        return store
    }

    func testTheChangesOfAProjectAreCommitted() {
        let shop = project("shop")
        change(shop, to: 1)
        let steps = [0, 10, 0, 9, 4, 0, 12, 1, 0].map { count in { self.change(shop, to: count) } }
        draw(store([shop]), ChangesList(project: shop), steps: steps)
        XCTAssertTrue(shop.changes.isEmpty)
    }

    func testTheChangesOfAGroupAreCommitted() {
        let projects = ["group/shop", "group/site"].map(project)
        projects.forEach { change($0, to: 5) }
        let store = store(projects)
        let group = folder.appendingPathComponent("group").standardizedFileURL.path
        store.projectGroups = [group]
        XCTAssertEqual(store.groupProjects(group).count, 2)
        var steps: [() -> Void] = []
        for counts in [(0, 5), (0, 0), (3, 10), (3, 0), (0, 0), (1, 1), (0, 0)] {
            steps.append { self.change(projects[0], to: counts.0); self.change(projects[1], to: counts.1) }
        }
        draw(store, GroupPanel(folder: group), steps: steps)
    }

    func testProjectsLeaveTheSidebar() {
        let all = (0..<6).map { project("group\($0 % 2)/shop\($0)") }
        let store = store(all)
        let groups = (0..<2).map { folder.appendingPathComponent("group\($0)").standardizedFileURL.path }
        let steps = [6, 2, 5, 1, 4, 0, 3, 0].map { count in
            {
                store.projects = Array(all.prefix(count))
                store.projectGroups = count > 1 ? groups : []
                store.selectedProjectID = store.projects.last?.id
            }
        }
        draw(store, SidebarView(), steps: steps)
    }
}
