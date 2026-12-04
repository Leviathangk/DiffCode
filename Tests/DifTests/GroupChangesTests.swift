import XCTest
@testable import DifKit

/// The list of a group's changes (#32): every repository's changes under its own header.
final class GroupChangesTests: XCTestCase {
    private let api = UUID(), web = UUID(), docs = UUID()

    private func members() -> [GroupChangeTree.Member] {
        [
            .init(id: api, title: "services/api", branch: "main", changes: [
                FileChange(path: "src/Server.kt", oldPath: nil, kind: .modified),
                FileChange(path: "src/Routes.kt", oldPath: nil, kind: .modified),
                FileChange(path: "notes.txt", oldPath: nil, kind: .untracked),
            ], collapsed: []),
            .init(id: docs, title: "docs", branch: "main", changes: [], collapsed: []),
            .init(id: web, title: "web", branch: "feature/cart", changes: [
                FileChange(path: "app.ts", oldPath: nil, kind: .modified),
            ], collapsed: []),
        ]
    }

    private func describe(_ rows: [ChangeRow]) -> [String] {
        rows.map { row in
            let label: String
            switch row.kind {
            case .repository(let title, let branch, let count): label = "\(title) @\(branch ?? "-") \(count)"
            case .group(let title, let count): label = "\(title) \(count)"
            case .directory(let name, let count): label = "\(name)/ \(count)"
            case .file(let change): label = change.path
            }
            return String(repeating: "  ", count: row.depth) + label
        }
    }

    func testEachRepositoryWithChangesHasAHeaderAndItsChangesUnderIt() {
        let rows = GroupChangeTree.rows(members: members(), flat: false, folded: [], filter: "")
        XCTAssertEqual(describe(rows), [
            "services/api @main 3",
            "  src/ 2",
            "    src/Routes.kt",
            "    src/Server.kt",
            "  Unversioned Files 1",
            "    notes.txt",
            "web @feature/cart 1",
            "  app.ts",
        ])
        // Rows of a repository's own list keep their ids, behind the repository's.
        XCTAssertEqual(rows[2].id, GroupChangeTree.id(api, "f:src/Routes.kt"))
        XCTAssertEqual(GroupChangeTree.split(rows[2].id)?.project, api)
        XCTAssertEqual(GroupChangeTree.split(rows[2].id)?.row, "f:src/Routes.kt")
        XCTAssertEqual(GroupChangeTree.split(rows[0].id)?.project, api)
        XCTAssertNil(GroupChangeTree.split(rows[0].id)?.row ?? nil)
    }

    func testFoldingAndFilteringWorkPerRepository() {
        var folded = members()
        // A folder folded in the repository's own list is folded here too; its "Changes" header is not shown, so it
        // cannot hide anything.
        folded[0].collapsed = ["d:changes:src", "g:changes"]
        let rows = GroupChangeTree.rows(members: folded, flat: false, folded: [GroupChangeTree.headerID(web)], filter: "")
        XCTAssertEqual(describe(rows), [
            "services/api @main 3",
            "  src/ 2",
            "  Unversioned Files 1",
            "    notes.txt",
            "web @feature/cart 1",
        ])
        XCTAssertFalse(rows[4].isExpanded)
        // A filter leaves out the repositories it keeps nothing of.
        XCTAssertEqual(describe(GroupChangeTree.rows(members: members(), flat: true, folded: [], filter: "server")), [
            "services/api @main 1",
            "  src/Server.kt",
        ])
    }

    func testRowsStandForTheFilesOfTheirRepository() {
        let all = members()
        let parts = GroupChangeTree.files(for: [GroupChangeTree.headerID(web), GroupChangeTree.id(api, "d:changes:src")], in: all, filter: "")
        XCTAssertEqual(parts.map(\.project), [api, web])
        XCTAssertEqual(parts[0].files.map(\.path), ["src/Server.kt", "src/Routes.kt"])
        XCTAssertEqual(parts[1].files.map(\.path), ["app.ts"])
        // The unversioned header of one repository is that repository's new files only.
        let unversioned = GroupChangeTree.files(for: [GroupChangeTree.id(api, "g:unversioned")], in: all, filter: "")
        XCTAssertEqual(unversioned.map(\.project), [api])
        XCTAssertEqual(unversioned[0].files.map(\.path), ["notes.txt"])
        // Next File goes through the repositories in turn.
        let ordered = GroupChangeTree.orderedFiles(members: all, flat: false, filter: "")
        XCTAssertEqual(ordered.map { "\($0.project == api ? "api" : "web"):\($0.change.path)" },
                       ["api:src/Routes.kt", "api:src/Server.kt", "api:notes.txt", "web:app.ts"])
    }
}
