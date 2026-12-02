import XCTest
@testable import DifKit

/// Bringing a branch that is not checked out up to its upstream, as the Git graph's "Update from" does.
final class BranchUpdateTests: GitFixture {
    /// A feature branch pushed to origin and followed from there, with main checked out again.
    private func featureOnOrigin() async throws -> URL {
        let remote = try addRemote()
        try git("checkout", "-q", "-b", "feature")
        _ = try await commit("f.txt", "feature\n", "Feature")
        try git("push", "-q", "-u", "origin", "feature")
        try git("checkout", "-q", "main")
        return remote
    }

    /// A colleague's clone (made the first time), on feature, pushes `count` more commits.
    private func colleaguePushes(_ count: Int, to remote: URL) throws {
        let other = scratch.appendingPathComponent("colleague")
        if !fm.fileExists(atPath: other.path) {
            _ = try colleague(remote)
            try git("checkout", "-q", "feature", in: other)
        }
        for _ in 0..<count {
            try write("c.txt", UUID().uuidString + "\n", in: other)
            try git("add", "c.txt", in: other)
            try git("commit", "-q", "-m", "Colleague", in: other)
        }
        try git("push", "-q", "origin", "feature", in: other)
    }

    func testABranchNotCheckedOutComesUpToItsUpstreamAndNothingElseMoves() async throws {
        let remote = try await featureOnOrigin()
        try colleaguePushes(2, to: remote)
        // Work in progress on the branch checked out, staged and not.
        try write("a.txt", "staged\n")
        try git("add", "a.txt")
        try write("a.txt", "unstaged\n")
        let head = try await output("rev-parse", "HEAD")

        let result = try await Git.updateBranch("feature", in: root)
        XCTAssertEqual(result, .updated(2))
        let feature = try await output("rev-parse", "feature")
        let upstream = try await output("rev-parse", "origin/feature")
        XCTAssertEqual(feature, upstream)
        let branch = try await output("symbolic-ref", "HEAD")
        XCTAssertEqual(branch, "refs/heads/main")
        let headAfter = try await output("rev-parse", "HEAD")
        XCTAssertEqual(headAfter, head)
        XCTAssertEqual(try read("a.txt"), "unstaged\n")
        let staged = try await output("diff", "--cached", "--name-only")
        XCTAssertEqual(staged, "a.txt")
        XCTAssertFalse(fm.fileExists(atPath: root.appendingPathComponent("c.txt").path), "the colleague's file stays out of the work tree")

        let again = try await Git.updateBranch("feature", in: root)
        XCTAssertEqual(again, .upToDate(ahead: 0))
    }

    func testABranchAheadOfItsUpstreamIsToldFromOneThatPartedFromIt() async throws {
        let remote = try await featureOnOrigin()
        try git("checkout", "-q", "feature")
        _ = try await commit("f.txt", "mine\n", "Mine")
        try git("checkout", "-q", "main")
        let mine = try await output("rev-parse", "feature")
        let ahead = try await Git.updateBranch("feature", in: root)
        XCTAssertEqual(ahead, .upToDate(ahead: 1))

        try colleaguePushes(3, to: remote)
        let parted = try await Git.updateBranch("feature", in: root)
        XCTAssertEqual(parted, .diverged(ahead: 1, behind: 3))
        let feature = try await output("rev-parse", "feature")
        XCTAssertEqual(feature, mine, "the branch stays where it was")
        let incoming = try await output("rev-list", "--count", "feature..origin/feature")
        XCTAssertEqual(incoming, "3", "what came in is there to pull once the branch is checked out")
    }

    func testABranchCheckedOutElsewhereOrFollowingNothingIsRefused() async throws {
        let remote = try await featureOnOrigin()
        let linked = scratch.appendingPathComponent("linked")
        try git("worktree", "add", "-q", linked.path, "feature")
        let checkedOut = await Git.checkedOutBranches(in: root)
        XCTAssertEqual(checkedOut, ["refs/heads/main", "refs/heads/feature"])
        try colleaguePushes(1, to: remote)
        do {
            _ = try await Git.updateBranch("feature", in: root)
            XCTFail("git moves a branch checked out only from its own work tree")
        } catch let failure as Git.Failure {
            XCTAssertEqual(failure.status, 128)
            XCTAssertTrue(failure.message.contains("checked out"), failure.message)
        }

        try git("branch", "solo")
        do {
            _ = try await Git.updateBranch("solo", in: root)
            XCTFail("a branch that follows nothing has nothing to update from")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("solo"), error.localizedDescription)
        }
    }

    func testABranchFollowingOneOfThisRepositoryComesUpToIt() async throws {
        try git("branch", "-q", "--track", "follower", "main")
        _ = try await commit("a.txt", "one\ntwo\nthree\nfour\n", "Four")
        let source = await Git.fetchSource(of: "follower", in: root)
        XCTAssertEqual(source?.remote, ".")
        XCTAssertEqual(source?.merge, "refs/heads/main")
        let result = try await Git.updateBranch("follower", in: root)
        XCTAssertEqual(result, .updated(1))
        let follower = try await output("rev-parse", "follower")
        let main = try await output("rev-parse", "main")
        XCTAssertEqual(follower, main)
    }

    func testOnlyAPlainUpstreamIsFetchedFrom() async throws {
        func set(_ remote: String, _ merge: String) throws {
            try git("config", "branch.x.remote", remote)
            try git("config", "branch.x.merge", merge)
        }
        try set("origin", "refs/heads/release/1.2")
        let plain = await Git.fetchSource(of: "x", in: root)
        XCTAssertEqual(plain?.remote, "origin")
        XCTAssertEqual(plain?.merge, "refs/heads/release/1.2")
        for merge in ["refs/heads/a:refs/heads/b", "+refs/heads/a", "refs/heads/*"] {
            try set("origin", merge)
            let source = await Git.fetchSource(of: "x", in: root)
            XCTAssertNil(source, merge)
        }
        // A value git config would take for an option, written as an editor would.
        try set("origin", "refs/heads/a")
        try git("config", "--unset", "branch.x.remote")
        let config = root.appendingPathComponent(".git/config")
        let text = try String(contentsOf: config, encoding: .utf8) + "[branch \"x\"]\n\tremote = --upload-pack=x\n"
        try Data(text.utf8).write(to: config)
        let dashed = await Git.fetchSource(of: "x", in: root)
        XCTAssertNil(dashed)
        let nothing = await Git.fetchSource(of: "nothing", in: root)
        XCTAssertNil(nothing)
    }
}

final class GitGraphLayoutTests: XCTestCase {
    private func branch(_ name: String, upstream: String?) -> GitRef {
        GitRef(name: "refs/heads/" + name, shortName: name, kind: .local, target: String(repeating: "a", count: 40),
               upstream: upstream, behind: 2, date: Date())
    }

    @MainActor
    func testOnlyABranchNoWorkTreeHasCheckedOutUpdatesFromItsUpstream() {
        let feature = branch("feature", upstream: "origin/feature")
        XCTAssertEqual(GitGraphModel.updatableUpstream(feature, checkedOut: []), "origin/feature")
        // The one checked out here pulls; one checked out in another work tree is git's to refuse.
        var head = feature
        head.isHead = true
        XCTAssertNil(GitGraphModel.updatableUpstream(head, checkedOut: []))
        XCTAssertNil(GitGraphModel.updatableUpstream(feature, checkedOut: ["refs/heads/feature"]))
        // Nothing to update from.
        XCTAssertNil(GitGraphModel.updatableUpstream(branch("solo", upstream: nil), checkedOut: []))
        var gone = feature
        gone.upstreamGone = true
        XCTAssertNil(GitGraphModel.updatableUpstream(gone, checkedOut: []))
        // Remote branches and tags are not updated this way.
        let remote = GitRef(name: "refs/remotes/origin/feature", shortName: "origin/feature", kind: .remote,
                            target: feature.target, date: Date())
        XCTAssertNil(GitGraphModel.updatableUpstream(remote, checkedOut: []))
    }

    @MainActor
    func testTheGraphColumnShowsAsManyLanesAsAThirdOfTheCommitsHolds() {
        let lane = GraphLanes.laneWidth
        // Room for 16 lanes in a third of the width.
        let width = 3 * (6 + 16 * lane) + 1
        XCTAssertEqual(GraphLanes.shownLanes(needed: 5, width: width), 5)
        XCTAssertEqual(GraphLanes.shownLanes(needed: 30, width: width), 16)
        // Never fewer than 12, however narrow; never more than there are.
        XCTAssertEqual(GraphLanes.shownLanes(needed: 30, width: 200), 12)
        XCTAssertEqual(GraphLanes.shownLanes(needed: 30, width: 3 * (6 + 40 * lane)), 30)
        XCTAssertEqual(GraphLanes.shownLanes(needed: 0, width: width), 1)
    }

    @MainActor
    func testLanesBeyondTheColumnAreCutOffAtItsEdge() {
        // Twenty branches side by side, two commits each on a shared base: all twenty lanes run past the last tip.
        func commit(_ hash: String, _ parents: [String]) -> Commit {
            Commit(hash: hash, parents: parents, author: "a", email: "", date: Date(), refs: [], subject: hash)
        }
        let rows = CommitGraph.layout((0..<20).map { commit("t\($0)", ["m\($0)"]) } + (0..<20).map { commit("m\($0)", ["base"]) }
                                      + [commit("base", [])])
        let wide = rows[19]
        XCTAssertEqual(wide.width, 20)
        let view = GraphLanes.LanesView(frame: NSRect(x: 0, y: 0, width: 800, height: 26))
        view.row = wide
        view.inset = 8
        view.lanes = 12
        view.updateLayer()
        let column = view.layer?.sublayers?.first
        XCTAssertEqual(view.layer?.sublayers?.count, 1)
        XCTAssertEqual(column?.masksToBounds, true)
        XCTAssertEqual(column?.frame, CGRect(x: 0, y: 0, width: 8 + GraphLanes.width(lanes: 12), height: 26))
        XCTAssertFalse(column?.sublayers?.isEmpty ?? true)
    }

    @MainActor
    func testTheDropdownHangsUnderItsBranchOrTakesTheWindow() {
        let window = CGSize(width: 1600, height: 1000)
        let anchor = CGPoint(x: 30, y: 120)
        XCTAssertEqual(GitGraphLayer.frame(in: window, anchor: anchor, maximized: false, titlebar: 38),
                       CGRect(x: 30, y: 120, width: UI.s(940), height: UI.s(580)))
        // Near the right edge it moves in; in a short window it gets shorter.
        XCTAssertEqual(GitGraphLayer.frame(in: CGSize(width: 900, height: 520), anchor: CGPoint(x: 300, y: 120), maximized: false, titlebar: 38),
                       CGRect(x: 8, y: 120, width: 884, height: 388))
        // Maximized: the whole window below the title bar, with a margin.
        XCTAssertEqual(GitGraphLayer.frame(in: window, anchor: anchor, maximized: true, titlebar: 38),
                       CGRect(x: 8, y: 42, width: 1584, height: 950))
    }

    @MainActor
    func testTheBranchListKeepsItsWidthWithinWhatTheGraphLeaves() {
        let usual = UI.s(940)
        XCTAssertEqual(GitGraphDropdown.branchesWidth(chosen: nil, panel: usual), GitGraphDropdown.usualBranches)
        XCTAssertEqual(GitGraphDropdown.branchesWidth(chosen: 320, panel: usual), 320)
        XCTAssertEqual(GitGraphDropdown.branchesWidth(chosen: 20, panel: usual), GitGraphDropdown.leastBranches)
        // As wide as dragged in a maximized dropdown; back in the usual one, as much as leaves the graph its room.
        XCTAssertEqual(GitGraphDropdown.branchesWidth(chosen: 900, panel: 1584), 900)
        XCTAssertEqual(GitGraphDropdown.branchesWidth(chosen: 900, panel: usual), Double(usual - 1 - UI.s(520)))
        // A dropdown too narrow for both still shows the least of the list.
        XCTAssertEqual(GitGraphDropdown.branchesWidth(chosen: 300, panel: UI.s(600)), GitGraphDropdown.leastBranches)
    }
}
