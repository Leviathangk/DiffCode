import XCTest
@testable import DifKit

/// Where a project or a group dragged in the projects' list goes (#64, #180).
final class ProjectDropTests: XCTestCase {
    private typealias Spot = ProjectDrop.Spot

    private let height: CGFloat = 40, step: CGFloat = 42
    private let ids = (0..<20).map { _ in UUID() }

    /// Rows 40 high with 2 between them: those above the divider, then those below it.
    private func rows(_ kept: [Spot], _ aside: [Spot] = []) -> ProjectDrop.Rows {
        var rows = ProjectDrop.Rows(height: height, spacing: 2)
        var top: CGFloat = 0
        for spot in kept {
            rows.slots.append(.init(top: top, aside: false, spot: spot))
            top += step
        }
        rows.divider = top
        top += 26
        for spot in aside {
            rows.slots.append(.init(top: top, aside: true, spot: spot))
            top += step
        }
        rows.end = top
        return rows
    }

    func testADropGoesBeforeTheRowWhoseMiddleIsPast() {
        var rows = rows([.project(ids[1], group: nil), .project(ids[2], group: nil)],
                        [.project(ids[3], group: nil), .under, .project(ids[4], group: nil)])
        let none = { (_: Int) in false }
        XCTAssertEqual(rows.drop(at: -3, takes: none), ProjectDrop(before: ids[1], line: -1))
        XCTAssertEqual(rows.drop(at: 5, takes: none).before, ids[1])
        XCTAssertEqual(rows.drop(at: height * 0.6, takes: none).before, ids[2])
        XCTAssertEqual(rows.drop(at: step * 2 - 1, takes: none), ProjectDrop(line: step * 2 - 1), "the end of the part above")
        let below = step * 2 + 26
        XCTAssertEqual(rows.drop(at: below + 2, takes: none), ProjectDrop(before: ids[3], aside: true, line: below - 1))
        // A row under another is no place to drop: past it comes the next one at the top level.
        XCTAssertEqual(rows.drop(at: below + step + 5, takes: none).before, ids[4])
        XCTAssertNil(rows.drop(at: below + step * 2 + height * 0.6, takes: none).before)

        // Onto the divider with the less used folded away: first among them. With none there: the first of them.
        rows.folded = true
        rows.firstAside = ids[3]
        rows.slots.removeLast(3)
        let onto = rows.drop(at: step * 2 + 4, takes: none)
        XCTAssertEqual(onto, ProjectDrop(before: ids[3], aside: true))
        XCTAssertTrue(onto.isOnDivider)
        (rows.folded, rows.firstAside) = (false, nil)
        XCTAssertEqual(rows.drop(at: step * 2 + 4, takes: none), ProjectDrop(aside: true))
    }

    /// 0: a project; 1: a group that takes it, with 2 (and what is under it) and 4; 5: a group it is no part of, with 6; 7.
    func testAProjectGoesIntoAGroupAndOutOfIt() {
        let list = rows([.project(ids[10], group: nil), .group(0, first: ids[12]), .project(ids[12], group: 0), .under, .project(ids[13], group: 0),
                         .group(1, first: ids[15]), .project(ids[15], group: 1), .project(ids[16], group: nil)])
        let own = { (group: Int) in group == 0 }
        func at(_ rowsDown: CGFloat, _ takes: (Int) -> Bool) -> [String] {
            let drop = list.drop(at: rowsDown * step, takes: takes)
            return [drop.before.flatMap { id in ids.firstIndex(of: id) }.map(String.init) ?? "-", drop.group.map(String.init) ?? "-"]
        }
        // Onto the group's row: at its end, which the row lit shows. At its very top: before the group.
        let onto = list.drop(at: step * 1.5, takes: own)
        XCTAssertEqual(onto, ProjectDrop(group: 0))
        XCTAssertFalse(onto.isOnDivider)
        XCTAssertEqual(at(1.1, own), ["12", "-"])
        // Among its projects: before one, or after it and what is under it.
        XCTAssertEqual(at(2.2, own), ["12", "0"])
        XCTAssertEqual(at(2.7, own), ["13", "0"])
        XCTAssertEqual(at(3.3, own), ["13", "0"])
        // After the last: at the end, its line above the next row.
        XCTAssertEqual(list.drop(at: step * 4.8, takes: own), ProjectDrop(group: 0, line: step * 5 - 1))
        // A group that does not take it is passed whole.
        XCTAssertEqual(at(5.3, own), ["15", "-"])
        XCTAssertEqual(at(5.7, own), ["16", "-"])
        XCTAssertEqual(at(6.2, own), ["16", "-"])
        XCTAssertEqual(at(7.2, own), ["16", "-"])
        XCTAssertEqual(at(7.7, own), ["-", "-"])
        // So is every group when a group is dragged.
        XCTAssertEqual(at(1.7) { _ in false }, ["15", "-"])
        XCTAssertEqual(at(4.2) { _ in false }, ["15", "-"])
    }

    /// With a group last in the list, the end of the list is still to be reached: past its last row.
    func testBelowAGroupThatIsLastIsOutOfIt() {
        let open = rows([.group(0, first: ids[1]), .project(ids[1], group: 0)])
        let any = { (_: Int) in true }
        XCTAssertEqual(open.drop(at: step * 1.6, takes: any).group, 0)
        XCTAssertNil(open.drop(at: step * 1.6, takes: any).before)
        XCTAssertEqual(open.drop(at: step * 1.9, takes: any), ProjectDrop(line: step * 2 - 1))
        let folded = rows([.group(0, first: ids[1])])
        XCTAssertEqual(folded.drop(at: step * 0.5, takes: any).group, 0)
        XCTAssertNil(folded.drop(at: step * 0.9, takes: any).group)
        // Nothing above the divider at all.
        XCTAssertEqual(rows([], [.project(ids[1], group: nil)]).drop(at: -1, takes: any), ProjectDrop(line: -1))
    }
}
