import XCTest
@testable import DifKit

/// The Git graph's branch list (#131): how it was folded is kept for each repository across launches, a double-click
/// on a branch checks it out or compares with it as Settings › 双击分支 says, and a branch checked out in another work
/// tree brings that work tree up instead of git's "already used by worktree".
final class BranchFoldsTests: GitFixture {
    private func ref(_ path: String, kind: GitRef.Kind = .local, head: Bool = false) -> GitRef {
        let namespace = kind == .local ? "heads" : kind == .remote ? "remotes" : "tags"
        return GitRef(name: "refs/\(namespace)/\(path)", shortName: path, kind: kind,
                      target: "abc", isHead: head, date: Date())
    }

    @MainActor private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<250 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTFail("timed out", file: file, line: line)
    }

    /// A window of its own, so the user's list of projects is not written, with the settings this test changes put
    /// back afterwards.
    @MainActor private func store() -> AppStore {
        let store = AppStore(single: SingleRepository(folder: scratch, roots: [], inRepository: false))
        let folds = store.settings.branchFolds, click = store.settings.branchDoubleClick
        addTeardownBlock { @MainActor in
            store.settings.branchFolds = folds
            store.settings.branchDoubleClick = click
            store.settings.save()
        }
        return store
    }

    @MainActor func testTheDoubleClickAndTheFoldsAreKeptAndCheckingOutIsTheDefault() throws {
        let suite = "dif-branchfolds-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = Settings(defaults: defaults)
        XCTAssertEqual(settings.branchDoubleClick, .checkout)
        XCTAssertEqual(settings.branchFolds, [:], "nothing kept: every repository gets the first look")
        settings.branchDoubleClick = .compare
        settings.branchFolds = ["/w/项目 = shop": ["p:local:release", "s:tags"], "ssh://me@example.com/srv/app": []]
        settings.save()
        let again = Settings(defaults: defaults)
        XCTAssertEqual(again.branchDoubleClick, .compare)
        XCTAssertEqual(again.branchFolds, settings.branchFolds, "an all-open list is kept, too")
        defaults.set("twice", forKey: "branchDoubleClick")
        XCTAssertEqual(Settings(defaults: defaults).branchDoubleClick, .checkout, "a choice Settings does not offer")
    }

    @MainActor func testKeptFoldsReplaceTheFirstLookAndALaterCheckoutStillOpensItsFolder() {
        let refs = [ref("feature/team/task", head: true), ref("hotfix/urgent"), ref("release/v1"), ref("origin/main", kind: .remote)]
        let fresh = GitGraphModel()
        fresh.refs = refs
        XCTAssertEqual(fresh.expandedPaths, ["remote:origin", "local:feature", "local:feature/team"], "the first look")
        XCTAssertEqual(fresh.collapsedSections, ["tags"])

        let model = GitGraphModel()
        model.restoreFolds(["s:remote", "p:local:release"])
        model.refs = refs
        XCTAssertEqual(model.expandedPaths, ["local:release"], "the current branch's folder and origin stay as they were left")
        XCTAssertEqual(model.collapsedSections, ["remote"])
        XCTAssertTrue(model.branchRows.contains { $0.id == "ref:refs/heads/release/v1" })
        XCTAssertFalse(model.branchRows.contains { $0.id == "ref:refs/heads/feature/team/task" })
        XCTAssertFalse(model.branchRows.contains { $0.id == "ref:refs/remotes/origin/main" })
        XCTAssertEqual(model.folds, ["p:local:release", "s:remote"])
        model.refs = refs
        XCTAssertEqual(model.expandedPaths, ["local:release"], "read again: still as left")
        // A checkout made later opens its folder, as it always did.
        model.refs = [ref("feature/team/task"), ref("hotfix/urgent", head: true), ref("release/v1"), ref("origin/main", kind: .remote)]
        XCTAssertEqual(model.expandedPaths, ["local:release", "local:hotfix"])

        // Kept, with nothing checked out at first (a detached HEAD): the branch checked out next still opens its folder.
        let detached = GitGraphModel()
        detached.restoreFolds(["p:local:release"])
        detached.refs = [ref("feature/team/task"), ref("release/v1")]
        XCTAssertEqual(detached.expandedPaths, ["local:release"])
        detached.refs = [ref("feature/team/task", head: true), ref("release/v1")]
        XCTAssertEqual(detached.expandedPaths, ["local:release", "local:feature", "local:feature/team"])
    }

    func testTheWorkTreeHoldingABranchIsAnotherOneWithItsFolderThere() {
        let list = [Git.Worktree(path: "/w/shop", branch: "refs/heads/master"),
                    Git.Worktree(path: "/w/shop-fix", branch: "refs/heads/fix"),
                    Git.Worktree(path: "/w/gone", branch: "refs/heads/old", isPrunable: true),
                    Git.Worktree(path: "/w/detached", branch: nil)]
        let fix = URL(fileURLWithPath: "/w/shop-fix")
        XCTAssertEqual(Git.worktree(holding: "refs/heads/master", in: list, except: fix)?.path, "/w/shop")
        XCTAssertNil(Git.worktree(holding: "refs/heads/master", in: list, except: URL(fileURLWithPath: "/w/shop/")), "checked out here")
        XCTAssertNil(Git.worktree(holding: "refs/heads/old", in: list, except: fix), "a folder that is gone: git's own refusal says so")
        XCTAssertNil(Git.worktree(holding: "refs/heads/nowhere", in: list, except: fix))
        // Over SSH, git's path is on that computer: the work tree is there, too.
        let target = SSHTarget(user: "me", host: "example.com", port: nil)
        let there = Git.worktree(holding: "refs/heads/master", in: list, except: .ssh(target, path: "/w/shop-fix"))
        XCTAssertEqual(there?.projectKey, "ssh://me@example.com/w/shop")
        XCTAssertNil(Git.worktree(holding: "refs/heads/master", in: list, except: .ssh(target, path: "/w/shop")))
    }

    @MainActor func testFoldingTheBranchListIsKeptForItsRepositoryAcrossLaunches() async throws {
        try git("checkout", "-q", "-b", "feature/team/task")
        try git("branch", "release/v1")
        try git("tag", "v1.0")
        let store = store()
        let project = Project(url: root)
        store.projects = [project]
        store.settings.branchFolds[project.key] = nil
        store.gitGraph.prepare(for: project)
        try await waitUntil { !store.gitGraph.refs.isEmpty }
        XCTAssertTrue(store.gitGraph.expandedPaths.contains("local:feature"), "nothing kept: the current branch's folder opens")
        XCTAssertNil(store.settings.branchFolds[project.key], "nothing is kept before a fold")

        store.gitGraph.pick(try XCTUnwrap(store.gitGraph.branchRows.first { $0.id == "group:local:feature" }))
        store.gitGraph.pick(try XCTUnwrap(store.gitGraph.branchRows.first { $0.id == "section:tags" }))
        let kept = ["p:local:feature/team", "p:remote:origin"]
        XCTAssertEqual(store.settings.branchFolds[project.key], kept)
        XCTAssertEqual(Settings().branchFolds[project.key], kept, "written for the next launch")

        // The next launch: a graph that has seen nothing yet.
        let next = GitGraphModel()
        next.store = store
        next.prepare(for: project)
        try await waitUntil { !next.refs.isEmpty }
        XCTAssertFalse(next.expandedPaths.contains("local:feature"), "closed as it was left, the current branch in it or not")
        XCTAssertTrue(next.collapsedSections.isEmpty)
        XCTAssertFalse(next.branchRows.contains { $0.id == "ref:refs/heads/feature/team/task" })
        XCTAssertTrue(next.branchRows.contains { $0.id == "group:local:release" })
    }

    @MainActor func testABranchCheckedOutInAnotherWorkTreeBringsThatOneUpInsteadOfFailing() async throws {
        try addRemote()
        let linked = scratch.appendingPathComponent("work-fix")
        try git("worktree", "add", "-q", "-b", "fix-errors", linked.path)
        // What git says without DiffCode.
        do {
            _ = try await Git.runString(["switch", "main"], in: linked)
            XCTFail("git switched")
        } catch {
            let message = (error as? Git.Failure)?.message ?? ""
            XCTAssertTrue(message.contains("already used by worktree") || message.contains("already checked out"), message)
        }
        let store = store()
        let fix = Project(url: linked)
        store.projects = [fix]
        store.select(fix)
        let refs = try await Git.refs(in: linked)
        let main = try XCTUnwrap(refs.first { $0.name == "refs/heads/main" })

        // The main work tree, not in the list: added and selected.
        store.checkout(main, in: fix)
        try await waitUntil { store.projects.count == 2 && store.currentProject.map { Git.sameFolder($0.url, self.root) } == true }
        XCTAssertEqual(store.toast, L("main is checked out in the work tree work: added and opened", "main 已在 worktree「work」里检出，已添加并切换过去"))
        let branch = try await output("symbolic-ref", "HEAD", in: linked)
        XCTAssertEqual(branch, "refs/heads/fix-errors", "nothing was switched")
        let work = try XCTUnwrap(store.currentProject)

        // origin/main, followed by main there: the project listed, no second one.
        store.select(fix)
        store.checkout(try XCTUnwrap(refs.first { $0.name == "refs/remotes/origin/main" }), in: fix)
        try await waitUntil { store.currentProject?.id == work.id }
        XCTAssertEqual(store.projects.count, 2)
        XCTAssertEqual(store.toast, L("main is checked out in the work tree work: here it is", "main 已在 worktree「work」里检出，已切换过去"))

        // Set to compare, a double-click lists what the branch here changed since it forked from main, here.
        store.settings.branchDoubleClick = .compare
        store.select(fix)
        store.gitGraph.prepare(for: fix)
        try await waitUntil { !store.gitGraph.refs.isEmpty }
        store.gitGraph.open(try XCTUnwrap(store.gitGraph.refs.first { $0.name == "refs/heads/main" }))
        try await waitUntil { fix.comparison != nil }
        XCTAssertEqual(fix.comparison?.title, "main")
        XCTAssertEqual(fix.comparison?.forkPoint, true)
        XCTAssertEqual(store.currentProject?.id, fix.id)
        // The current branch has nothing to compare: it says it is checked out.
        fix.comparison = nil
        store.gitGraph.open(try XCTUnwrap(store.gitGraph.refs.first { $0.name == "refs/heads/fix-errors" }))
        XCTAssertNil(fix.comparison)
        XCTAssertEqual(store.toast, L("fix-errors is already checked out", "已经在 fix-errors 上"))
    }
}
