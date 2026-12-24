import XCTest
@testable import DifKit

final class ProjectTreeTests: XCTestCase {
    private let paths = ["/w/ws", "/w/other", "/w/ws/api", "/w/ws/web", "/w/ws/api/services/core", "/w/ws-2"]

    private func shown(_ collapsed: Set<String> = []) -> [String] {
        ProjectTree.rows(paths: paths, collapsed: collapsed).map { String(repeating: "  ", count: $0.depth) + paths[$0.index] }
    }

    func testARepositoryInsideAnotherSitsUnderIt() {
        XCTAssertEqual(shown(), ["/w/ws", "  /w/ws/api", "    /w/ws/api/services/core", "  /w/ws/web", "/w/other", "/w/ws-2"])
        // A name that merely starts the same is no parent, and the nearest folder is.
        XCTAssertEqual(ProjectTree.parents(paths), [nil, nil, 0, 0, 2, nil])
    }

    func testParentsKeepRemoteHostsSeparateAndUseTheFirstMatchingFolder() {
        let paths = ["ssh://user@host/work", "ssh://user@host/work/app", "ssh://user@other/work/app",
                     "/repo/child", "/repo", "/repo", "/repo-2", "/repo/child/tool"]
        XCTAssertEqual(ProjectTree.parents(paths), [nil, 0, nil, 4, nil, nil, nil, 3])
    }

    func testACollapsedProjectHidesWhatIsInside() {
        XCTAssertEqual(shown(["/w/ws/api"]), ["/w/ws", "  /w/ws/api", "  /w/ws/web", "/w/other", "/w/ws-2"])
        XCTAssertEqual(shown(["/w/ws"]), ["/w/ws", "/w/other", "/w/ws-2"])
        let rows = ProjectTree.rows(paths: paths, collapsed: ["/w/ws"])
        XCTAssertTrue(rows[0].hasChildren)
        XCTAssertFalse(rows[1].hasChildren)
        XCTAssertEqual(ProjectTree.descendants(of: 0, parents: ProjectTree.parents(paths)), [2, 3, 4])
        XCTAssertEqual(ProjectTree.ancestors(of: 4, parents: ProjectTree.parents(paths)), [2, 0])
    }

    /// A search shows the projects found where they are, under the projects above them, folded or not.
    func testASearchShowsWhatItFindsInItsPlace() {
        let found: Set<Int> = [4, 5]  // "/w/ws/api/services/core" and "/w/ws-2"
        let rows = ProjectTree.rows(paths: paths) { found.contains($0) }
        XCTAssertEqual(rows.map { String(repeating: "  ", count: $0.depth) + paths[$0.index] },
                       ["/w/ws", "  /w/ws/api", "    /w/ws/api/services/core", "/w/ws-2"])
        XCTAssertEqual(ProjectTree.rows(paths: paths) { _ in false }, [])
    }

    func testASearchFindsEveryWordWhateverItsCase() {
        XCTAssertTrue(ProjectTree.matches(["belray-market"], query: "Market"))
        XCTAssertTrue(ProjectTree.matches(["belray-market"], query: "bel mar"))
        XCTAssertFalse(ProjectTree.matches(["belray-market"], query: "bel core"))
        // The words may be in different names: the folder's, and the path under its parent.
        XCTAssertTrue(ProjectTree.matches(["core", "services/core"], query: "services core"))
        XCTAssertTrue(ProjectTree.matches(["café"], query: "CAFE"))
        XCTAssertTrue(ProjectTree.matches(["any"], query: "  "))
    }

    /// A linked work tree sits under its repository wherever its folder is: beside it, or inside another project.
    func testAWorkTreeSitsUnderItsRepository() {
        let paths = ["/w/ws", "/w/ws/api", "/elsewhere/fix-login", "/w/ws/api/.claude/worktrees/task"]
        let owners: [Int?] = [nil, nil, 1, 0]
        XCTAssertEqual(ProjectTree.parents(paths, owners: owners), [nil, 0, 1, 0])
        // A repository's work trees come before the repositories inside it.
        XCTAssertEqual(ProjectTree.rows(paths: paths, owners: owners).map(\.index), [0, 3, 1, 2])
        XCTAssertEqual(ProjectTree.rows(paths: paths, owners: owners, collapsed: ["/w/ws/api"]).map(\.index), [0, 3, 1])
        XCTAssertEqual(ProjectTree.descendants(of: 0, parents: ProjectTree.parents(paths, owners: owners)), [1, 2, 3])
    }

    func testWorkTreesAreReadFromGit() {
        let text = "worktree /w/ws\nHEAD 4d15\nbranch refs/heads/main\n\nworktree /w/ws-fix\nHEAD 4d15\nbranch refs/heads/fix\n\n"
            + "worktree /w/gone\nHEAD 4d15\ndetached\nprunable gitdir file points to non-existent location\n\nworktree /w/bare\nbare\n"
        XCTAssertEqual(Git.parseWorktrees(text), [
            Git.Worktree(path: "/w/ws", branch: "refs/heads/main"),
            Git.Worktree(path: "/w/ws-fix", branch: "refs/heads/fix"),
            Git.Worktree(path: "/w/gone", isPrunable: true),
            Git.Worktree(path: "/w/bare", isBare: true),
        ])
    }

    func testWithoutItsParentARepositoryMovesUpALevel() {
        let rows = ProjectTree.rows(paths: ["/w/ws", "/w/ws/api/services/core"])
        XCTAssertEqual(rows.map(\.depth), [0, 1])
    }

    @MainActor func testReorderingKeepsSavedOrderWithinEachParentOrGroup() {
        let paths = ["/g/api", "/solo", "/g/api/plugin", "/g/web", "/g-2/x", "/elsewhere/topic", "/g/web/pkgs/tool"]
        let projects = paths.map { Project(url: URL(fileURLWithPath: $0)) }
        projects[5].worktreeOf = projects[0].id
        let store = AppStore(single: SingleRepository(folder: URL(fileURLWithPath: "/"), roots: [], inRepository: false))
        store.projects = projects
        store.projectGroups = ["/g", "/g/web/pkgs"]
        XCTAssertEqual(Set(store.projectSiblingGroups), Set([[0, 3], [1, 4], [2, 5], [6]]))

        store.move(projects[0], by: -1)
        XCTAssertEqual(store.projects.map(\.key), paths)
        store.move(projects[0], by: 1)
        XCTAssertEqual(store.projects.map(\.key), [1, 2, 3, 0, 4, 5, 6].map { paths[$0] })
        store.move(projects[0], by: -1)
        XCTAssertEqual(store.projects.map(\.key), [1, 2, 0, 3, 4, 5, 6].map { paths[$0] })
    }

    /// Set aside as less used (#64), a project goes below the divider with all that is under it, and a group with all
    /// its repositories; a drag puts it where it is dropped, and the menu's Up and Down stay on its side of the line.
    @MainActor func testLessUsedGoBelowTheDividerWhole() {
        let paths = ["/g/app", "/solo", "/g/svc", "/solo/inner", "/mono", "/last"]
        let projects = paths.map { Project(url: URL(fileURLWithPath: $0)) }
        let store = AppStore(single: SingleRepository(folder: URL(fileURLWithPath: "/"), roots: [], inRepository: false))
        store.projects = projects
        store.projectGroups = ["/g"]
        func shown(_ lines: [ProjectTree.Line]) -> [String] {
            lines.map { line in
                switch line {
                case .group(let index, _): return "[\(store.projectGroups[index])]"
                case .project(let row): return String(repeating: "  ", count: row.depth) + store.projects[row.index].key
                }
            }
        }
        XCTAssertTrue(store.projectSections(store.projectLines).aside.isEmpty)
        store.setAside("/solo", true)
        store.setAside("/g", true)
        var parts = store.projectSections(store.projectLines)
        XCTAssertEqual(shown(parts.kept), ["/mono", "/last"])
        XCTAssertEqual(shown(parts.aside), ["[/g]", "  /g/app", "  /g/svc", "/solo", "  /solo/inner"])
        XCTAssertEqual(store.projectSiblingGroups.filter { $0.count > 1 }.map { $0.map { paths[$0] } }.sorted { $0[0] < $1[0] },
                       [["/g/app", "/g/svc"], ["/mono", "/last"]], "one row on each side of the line moves alone")

        store.setAsideFolded = true
        XCTAssertEqual(shown(store.visibleProjectLines), ["/mono", "/last"])
        // Chosen from elsewhere, a project folded away under the divider is shown again.
        store.select(projects[3])
        XCTAssertFalse(store.setAsideFolded)

        // Dragged back above the line, before "/mono": the group's repositories go together.
        store.setAside("/g", false)
        store.moveProjects([projects[0].id, projects[2].id], before: projects[4].id)
        parts = store.projectSections(store.projectLines)
        XCTAssertEqual(shown(parts.kept), ["[/g]", "  /g/app", "  /g/svc", "/mono", "/last"])
        XCTAssertEqual(shown(parts.aside), ["/solo", "  /solo/inner"])
        store.bringAllBack()
        XCTAssertTrue(store.projectSections(store.projectLines).aside.isEmpty)
    }

    /// A plain folder the user added groups the repositories in it, wherever they are in the list, one level in;
    /// a repository inside another stays under that one.
    func testAGroupHoldsTheRepositoriesInItsFolder() {
        let paths = ["/g/app", "/solo", "/g/svc/user", "/g/app/plugin", "/g-2/x", "/mono", "/mono/pkgs/a"]
        let groups = ["/g", "/mono/pkgs", "/empty"]
        func shown(_ collapsed: Set<String> = []) -> [String] {
            let rows = ProjectTree.rows(paths: paths, collapsed: collapsed)
            return ProjectTree.lines(rows: rows, paths: paths, groups: ProjectTree.Groups(groups), collapsed: collapsed).map { line in
                switch line {
                case .group(let index, let members): return "[\(groups[index])] \(members)"
                case .project(let row): return String(repeating: "  ", count: row.depth) + paths[row.index]
                }
            }
        }
        XCTAssertEqual(shown(), ["[/g] [0, 2]", "  /g/app", "    /g/app/plugin", "  /g/svc/user", "/solo", "/g-2/x", "/mono", "  /mono/pkgs/a"])
        XCTAssertEqual(shown(["/g"]), ["[/g] [0, 2]", "/solo", "/g-2/x", "/mono", "  /mono/pkgs/a"])
        XCTAssertEqual(shown(["/g/app"]), ["[/g] [0, 2]", "  /g/app", "  /g/svc/user", "/solo", "/g-2/x", "/mono", "  /mono/pkgs/a"])
        XCTAssertEqual(ProjectTree.Groups(["/g", "/g/svc"]).of("/g/svc/user"), 1, "the nearest folder")
        XCTAssertNil(ProjectTree.Groups(groups).of("/g-2/x"))
    }

    /// Where the user put a project (#180) goes before its folder; put in a group that is gone, it is where its folder is.
    func testAProjectIsInTheGroupTheUserPutItIn() {
        let own = "own:1"
        XCTAssertTrue(ProjectTree.isOwnGroup(own))
        XCTAssertFalse(ProjectTree.isOwnGroup("/own:1"))
        let groups = ProjectTree.Groups(["/g", own], chosen: ["/solo": own, "/g/app": own, "/g/out": "", "/g/lost": "own:2", "/lost": "own:2"])
        XCTAssertEqual(groups.key(of: "/solo"), own)
        XCTAssertEqual(groups.key(of: "/g/app"), own)
        XCTAssertNil(groups.of("/g/out"))
        XCTAssertEqual(groups.folder(of: "/g/out"), 0, "the group it can go back to")
        XCTAssertEqual(groups.key(of: "/g/lost"), "/g")
        XCTAssertNil(groups.of("/lost"))

        let paths = ["/g/app", "/solo", "/g/svc", "/g/app/plugin"]
        let lines = ProjectTree.lines(rows: ProjectTree.rows(paths: paths), paths: paths, groups: groups).map { line in
            switch line {
            case .group(let index, let members): return "[\(groups.keys[index])] \(members)"
            case .project(let row): return String(repeating: "  ", count: row.depth) + paths[row.index]
            }
        }
        XCTAssertEqual(lines, ["[own:1] [0, 1]", "  /g/app", "    /g/app/plugin", "  /solo", "[/g] [2]", "  /g/svc"])
    }
}
