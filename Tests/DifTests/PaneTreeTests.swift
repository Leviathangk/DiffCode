import XCTest
@testable import DifKit

/// How a terminal tab is divided into panes (#121).
final class PaneTreeTests: XCTestCase {
    private typealias Tree = PaneTree<String>
    private let area = CGRect(x: 0, y: 0, width: 1001, height: 601)

    /// "a" on the left; on the right "b" over "c" and "d" side by side.
    private var nested: Tree {
        Tree.pane("a").splitting("a", .row, with: "b").splitting("b", .column, with: "c").splitting("c", .row, with: "d")
    }

    private func frames(_ tree: Tree) -> [String: CGRect] {
        Dictionary(uniqueKeysWithValues: PaneLayout(tree, in: area).panes.map { ($0.id, $0.frame) })
    }

    func testSplittingDividesOnePaneAndNestsFreely() {
        XCTAssertEqual(nested.panes, ["a", "b", "c", "d"])
        XCTAssertEqual(nested, .split(.row, ratio: 0.5, .pane("a"),
                                      .split(.column, ratio: 0.5, .pane("b"), .split(.row, ratio: 0.5, .pane("c"), .pane("d")))))
        let frames = frames(nested)
        XCTAssertEqual(frames["a"], CGRect(x: 0, y: 0, width: 500, height: 601))
        XCTAssertEqual(frames["b"], CGRect(x: 501, y: 0, width: 500, height: 300))
        XCTAssertEqual(frames["c"], CGRect(x: 501, y: 301, width: 250, height: 300))
        XCTAssertEqual(frames["d"], CGRect(x: 752, y: 301, width: 249, height: 300))
        XCTAssertEqual(Tree.pane("a").splitting("x", .row, with: "b"), .pane("a"), "no such pane")
    }

    func testClosingAPaneGivesItsRoomToTheHalfBesideIt() {
        // Its neighbour is next: the one above "c" and "d" once both are gone.
        let one = nested.removing("d")
        XCTAssertEqual(one?.next, "c")
        let two = one?.tree.removing("c")
        XCTAssertEqual(two?.next, "b")
        XCTAssertEqual(two?.tree, .split(.row, ratio: 0.5, .pane("a"), .pane("b")))
        XCTAssertEqual(nested.removing("a")?.next, "b")
        XCTAssertEqual(nested.removing("a")?.tree.panes, ["b", "c", "d"])
        XCTAssertNil(Tree.pane("a").removing("a"), "the last pane goes with its tab")
        XCTAssertNil(nested.removing("x"))
    }

    func testTheFocusMovesToTheNearestPaneThatWay() {
        let layout = PaneLayout(nested, in: area)
        XCTAssertEqual(layout.neighbor(of: "b", .left), "a")
        XCTAssertEqual(layout.neighbor(of: "c", .left), "a")
        XCTAssertEqual(layout.neighbor(of: "d", .left), "c", "the nearest, not the one past it")
        XCTAssertEqual(layout.neighbor(of: "d", .up), "b")
        XCTAssertEqual(layout.neighbor(of: "b", .down), "c")
        XCTAssertNil(layout.neighbor(of: "a", .up))
        XCTAssertNil(layout.neighbor(of: "d", .right))
        // From "a", the pane that shares the most of its edge.
        XCTAssertEqual(layout.neighbor(of: "a", .right), "b")
        let lower = PaneLayout(nested.settingRatio(0.2, at: [true]), in: area)
        XCTAssertEqual(lower.neighbor(of: "a", .right), "c")

        XCTAssertEqual(nested.pane(after: "d", by: 1), "a")
        XCTAssertEqual(nested.pane(after: "a", by: -1), "d")
        XCTAssertNil(Tree.pane("a").pane(after: "a", by: 1))
    }

    func testADividerMovesItsOwnSplitAndLeavesEachPaneItsLeast() throws {
        let layout = PaneLayout(nested, in: area)
        XCTAssertEqual(layout.dividers.map(\.path), [[], [true], [true, true]])
        let outer = layout.dividers[0]
        let wider = try XCTUnwrap(outer.ratio(from: outer.length, by: 100))
        let moved = nested.settingRatio(wider, at: outer.path[...])
        XCTAssertEqual(frames(moved)["a"]?.width, 600)
        XCTAssertEqual(frames(moved)["b"]?.width, 400)
        // "c" and "d" side by side need twice the least width, "a" once.
        let least = PaneLayout<String>.minimum
        XCTAssertEqual(try XCTUnwrap(outer.ratio(from: outer.length, by: 900)) * 1000, 1000 - (least.width * 2 + 1), accuracy: 0.001)
        XCTAssertEqual(try XCTUnwrap(outer.ratio(from: outer.length, by: -900)) * 1000, least.width, accuracy: 0.001)
        // The inner one, alone.
        let inner = layout.dividers[1]
        let lower = nested.settingRatio(try XCTUnwrap(inner.ratio(from: inner.length, by: 60)), at: inner.path[...])
        XCTAssertEqual(frames(lower)["b"]?.height, 360)
        XCTAssertEqual(frames(lower)["a"], frames(nested)["a"])
        // Too little room for both: it stays.
        let small = PaneLayout(nested, in: CGRect(x: 0, y: 0, width: 200, height: 100))
        XCTAssertNil(small.dividers[0].ratio(from: 100, by: 10))

        XCTAssertTrue(PaneLayout<String>.canSplit(CGSize(width: 241, height: 70), .row))
        XCTAssertFalse(PaneLayout<String>.canSplit(CGSize(width: 241, height: 70), .column))
    }

    func testTheLayoutIsSavedAndReadBack() {
        let tree = nested.settingRatio(1.0 / 3, at: []).map { "/work/\($0)" }
        XCTAssertEqual(tree.encoded, ["r0.3333", "=/work/a", "c0.5", "=/work/b", "r0.5", "=/work/c", "=/work/d"])
        XCTAssertEqual(Tree(encoded: tree.encoded)?.encoded, tree.encoded)
        XCTAssertEqual(Tree(encoded: ["="]), .pane(""))
        for broken in [[], ["r0.5", "=a"], ["=a", "=b"], ["r0", "=a", "=b"], ["r1", "=a", "=b"], ["x0.5", "=a", "=b"], ["rnan", "=a", "=b"], [""]] {
            XCTAssertNil(Tree(encoded: broken), "\(broken)")
        }
    }

    /// 0.45.0 saved a tab without panes: it is one, in its folder. One with panes still says a folder that 0.45.0 reads.
    func testSavedTabsCarryTheirPanesAndOldOnesStillLoad() {
        let old = SavedTerminalTab(plist: ["project": "/work/shop", "directory": "/work/shop/app", "active": true])
        XCTAssertEqual(old, SavedTerminalTab(project: "/work/shop", directory: "/work/shop/app", active: true))
        XCTAssertNil(old?.panes)
        XCTAssertEqual(old?.plist.keys.sorted(), ["active", "directory", "project"])

        let tab = SavedTerminalTab(project: "/work/shop", directory: "/b", active: true,
                                   panes: .split(.column, ratio: 0.25, .pane("/a"), .pane("/b")), activePane: 1)
        XCTAssertEqual(SavedTerminalTab(plist: tab.plist), tab)
        XCTAssertEqual(tab.plist["directory"] as? String, "/b")
        // Panes that make no sense: the folder alone.
        var broken = tab.plist
        broken["panes"] = ["c0.25", "=/a"]
        XCTAssertEqual(SavedTerminalTab(plist: broken), SavedTerminalTab(project: "/work/shop", directory: "/b", active: true))
    }
}
