import XCTest
@testable import DifKit

/// Git Flow with plain git (#116): the settings git-flow keeps, and starting and finishing features, releases and
/// hotfixes. Against real repositories.
final class GitFlowTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default

    override func setUpWithError() throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-gitflow-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        for args in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                     ["config", "commit.gpgsign", "false"], ["config", "tag.gpgsign", "false"]] { try git(args) }
        try write("app.txt", "one\ntwo\nthree\n")
        try git(["add", "-A"])
        try git(["commit", "-q", "-m", "first"])
    }

    override func tearDownWithError() throws {
        try? fm.removeItem(at: root)
    }

    private func write(_ path: String, _ text: String) throws {
        try Data(text.utf8).write(to: root.appendingPathComponent(path))
    }

    @discardableResult
    private func git(_ arguments: [String]) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        let out = Pipe()
        process.standardOutput = out
        process.standardError = FileHandle.nullDevice
        try process.run()
        let data = out.fileHandleForReading.readDataToEndOfFile()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments)")
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func commit(_ path: String, _ text: String, _ message: String) throws {
        try write(path, text)
        try git(["add", "-A"])
        try git(["commit", "-q", "-m", message])
    }

    private func branches() throws -> [String] {
        try git(["for-each-ref", "--format=%(refname:short)", "refs/heads"]).split(separator: "\n").map(String.init)
    }

    private func parents(_ revision: String) throws -> Int {
        try git(["rev-list", "--parents", "-n", "1", revision]).split(separator: " ").count - 1
    }

    private func initialized() async throws -> GitFlow {
        let flow = GitFlow(production: "main", development: "develop")
        try await Git.initGitFlow(flow, in: root)
        return flow
    }

    func testSettingUpWritesWhatGitFlowWritesAndMakesTheDevelopmentBranch() async throws {
        let before = await Git.gitFlowState(in: root)
        XCTAssertNil(before.flow)
        let suggested = await Git.gitFlowSuggestion(before, in: root)
        XCTAssertEqual(suggested.production, "main")
        XCTAssertEqual(suggested.development, "develop")

        var flow = suggested
        flow.tagPrefix = "v"
        try await Git.initGitFlow(flow, in: root)
        XCTAssertEqual(try git(["config", "gitflow.branch.master"]), "main")
        XCTAssertEqual(try git(["config", "gitflow.branch.develop"]), "develop")
        XCTAssertEqual(try git(["config", "gitflow.prefix.feature"]), "feature/")
        XCTAssertEqual(try git(["config", "gitflow.prefix.bugfix"]), "bugfix/")
        XCTAssertEqual(try git(["config", "gitflow.prefix.release"]), "release/")
        XCTAssertEqual(try git(["config", "gitflow.prefix.hotfix"]), "hotfix/")
        XCTAssertEqual(try git(["config", "gitflow.prefix.support"]), "support/")
        XCTAssertEqual(try git(["config", "gitflow.prefix.versiontag"]), "v")
        XCTAssertEqual(try branches(), ["develop", "main"])
        XCTAssertEqual(try git(["rev-parse", "develop"]), try git(["rev-parse", "main"]), "made from main")
        XCTAssertEqual(try git(["symbolic-ref", "--short", "HEAD"]), "develop", "checked out, as git-flow does")
        let after = await Git.gitFlowState(in: root)
        XCTAssertEqual(after.flow, flow)
    }

    func testSettingsTheGitFlowToolWroteAreRead() async throws {
        // As `git flow init` leaves them, with prefixes of a team's own and an empty tag prefix.
        for (key, value) in [("gitflow.branch.master", "main"), ("gitflow.branch.develop", "dev"), ("gitflow.prefix.feature", "feat/"),
                             ("gitflow.prefix.bugfix", "bugfix/"), ("gitflow.prefix.release", "rel/"), ("gitflow.prefix.hotfix", "fix/"),
                             ("gitflow.prefix.support", "support/"), ("gitflow.prefix.versiontag", "")] {
            try git(["config", key, value])
        }
        let state = await Git.gitFlowState(in: root)
        let flow = try XCTUnwrap(state.flow)
        XCTAssertEqual(flow.development, "dev")
        XCTAssertEqual(flow.featurePrefix, "feat/")
        XCTAssertEqual(flow.releasePrefix, "rel/")
        XCTAssertEqual(flow.hotfixPrefix, "fix/")
        XCTAssertEqual(flow.tagPrefix, "")
        let suggested = await Git.gitFlowSuggestion(state, in: root)
        XCTAssertEqual(suggested, flow, "the dialog starts from them")
        XCTAssertEqual(flow.classify("feat/login").map { "\($0.kind.rawValue) \($0.name)" }, "feature login")
        XCTAssertEqual(flow.classify("rel/1.2").map { "\($0.kind.rawValue) \($0.name)" }, "release 1.2")
        XCTAssertNil(flow.classify("main"))
        XCTAssertNil(flow.classify("feat/"))
    }

    func testAFeatureIsMergedIntoDevelopmentAndItsBranchDeleted() async throws {
        let flow = try await initialized()
        let branch = try await Git.startFlow(.feature, name: "login", flow: flow, in: root)
        XCTAssertEqual(branch, "feature/login")
        XCTAssertEqual(try git(["symbolic-ref", "--short", "HEAD"]), "feature/login")
        XCTAssertEqual(try git(["config", "gitflow.branch.feature/login.base"]), "develop", "noted as git-flow notes it")
        try commit("login.txt", "form\n", "Add the login form")

        let finish = try await Git.finishFlow(.feature, name: "login", flow: flow, keep: false, tagMessage: nil, in: root)
        XCTAssertEqual(finish.mergedInto, ["develop"])
        XCTAssertTrue(finish.deleted)
        XCTAssertNil(finish.tag)
        XCTAssertEqual(try git(["symbolic-ref", "--short", "HEAD"]), "develop")
        XCTAssertEqual(try parents("develop"), 2, "a merge commit, even where a fast-forward would do")
        XCTAssertEqual(try git(["log", "-1", "--format=%s", "develop"]), "Merge branch 'feature/login' into develop")
        XCTAssertEqual(try branches(), ["develop", "main"])
        XCTAssertEqual(try git(["rev-parse", "main"]), try git(["rev-parse", "develop^1"]), "main is left alone")
        let state = await Git.gitFlowState(in: root)
        XCTAssertNil(state.entries["gitflow.branch.feature/login.base"])
    }

    func testAKeptFeatureBranchStays() async throws {
        let flow = try await initialized()
        try await Git.startFlow(.feature, name: "cart", flow: flow, in: root)
        try commit("cart.txt", "items\n", "Add the cart")
        let finish = try await Git.finishFlow(.feature, name: "cart", flow: flow, keep: true, tagMessage: nil, in: root)
        XCTAssertFalse(finish.deleted)
        XCTAssertEqual(try branches(), ["develop", "feature/cart", "main"])
        XCTAssertEqual(try git(["symbolic-ref", "--short", "HEAD"]), "develop")
    }

    func testAReleaseIsMergedTaggedAndMergedBack() async throws {
        var flow = GitFlow(production: "main", development: "develop")
        flow.tagPrefix = "v"
        try await Git.initGitFlow(flow, in: root)
        try commit("feature.txt", "new\n", "Work on develop")
        try await Git.startFlow(.release, name: "1.0.0", flow: flow, in: root)
        try commit("version.txt", "1.0.0\n", "Bump the version")

        let finish = try await Git.finishFlow(.release, name: "1.0.0", flow: flow, keep: false, tagMessage: "First release", in: root)
        XCTAssertEqual(finish.mergedInto, ["main", "develop"])
        XCTAssertEqual(finish.tag, "v1.0.0")
        XCTAssertTrue(finish.deleted)
        XCTAssertEqual(try git(["symbolic-ref", "--short", "HEAD"]), "develop")
        XCTAssertEqual(try git(["cat-file", "-t", "v1.0.0"]), "tag", "annotated")
        XCTAssertEqual(try git(["tag", "-l", "--format=%(contents:subject)", "v1.0.0"]), "First release")
        XCTAssertEqual(try git(["rev-parse", "v1.0.0^{commit}"]), try git(["rev-parse", "main"]), "the tag is on main's merge")
        XCTAssertEqual(try parents("main"), 2)
        XCTAssertEqual(try git(["log", "-1", "--format=%s", "develop"]), "Merge tag 'v1.0.0' into develop")
        XCTAssertEqual(try git(["show", "develop:version.txt"]), "1.0.0")
        XCTAssertEqual(try branches(), ["develop", "main"])
    }

    func testAHotfixStartsFromProductionAndComesBackToDevelopment() async throws {
        let flow = try await initialized()
        try commit("next.txt", "later\n", "Work for the next release")
        try await Git.startFlow(.hotfix, name: "1.0.1", flow: flow, in: root)
        XCTAssertEqual(try git(["rev-parse", "HEAD"]), try git(["rev-parse", "main"]), "from main, not develop")
        try commit("app.txt", "one\nTWO\nthree\n", "Fix two")

        let finish = try await Git.finishFlow(.hotfix, name: "1.0.1", flow: flow, keep: false, tagMessage: nil, in: root)
        XCTAssertEqual(finish.mergedInto, ["main", "develop"])
        XCTAssertEqual(finish.tag, "1.0.1")
        XCTAssertEqual(try git(["tag", "-l", "--format=%(contents:subject)", "1.0.1"]), "Hotfix 1.0.1", "the default message")
        XCTAssertEqual(try git(["show", "develop:app.txt"]), "one\nTWO\nthree")
        XCTAssertEqual(try git(["show", "develop:next.txt"]), "later", "develop keeps its own work")
        XCTAssertFalse(try git(["ls-tree", "--name-only", "main"]).split(separator: "\n").contains("next.txt"), "main does not get it")
    }

    func testAConflictStopsTheFinishAndFinishingAgainGoesOn() async throws {
        let flow = try await initialized()
        try await Git.startFlow(.feature, name: "two", flow: flow, in: root)
        try commit("app.txt", "one\nfeature two\nthree\n", "Change two on the feature")
        try git(["switch", "-q", "develop"])
        try commit("app.txt", "one\ndevelop two\nthree\n", "Change two on develop")
        try git(["switch", "-q", "feature/two"])

        do {
            _ = try await Git.finishFlow(.feature, name: "two", flow: flow, keep: false, tagMessage: nil, in: root)
            XCTFail("a conflict should stop it")
        } catch let conflict as Git.FlowConflict {
            XCTAssertEqual(conflict.branch, "feature/two")
            XCTAssertEqual(conflict.target, "develop")
        }
        XCTAssertEqual(try git(["symbolic-ref", "--short", "HEAD"]), "develop", "the merge waits on develop")
        XCTAssertFalse(try git(["rev-parse", "-q", "--verify", "MERGE_HEAD"]).isEmpty)
        let stopped = await Git.gitFlowState(in: root)
        XCTAssertEqual(stopped.pending, GitFlowPending(branch: "feature/two", keep: false, tagMessage: nil))

        // Finishing while the merge waits says so, and leaves it as it is.
        do {
            _ = try await Git.finishFlow(.feature, name: "two", flow: flow, keep: false, tagMessage: nil, in: root)
            XCTFail("the merge is not committed yet")
        } catch {}

        try write("app.txt", "one\nboth twos\nthree\n")
        try git(["add", "app.txt"])
        try git(["-c", "core.editor=true", "commit", "-q", "--no-edit"])
        let finish = try await Git.finishFlow(.feature, name: "two", flow: flow, keep: false, tagMessage: nil, in: root)
        XCTAssertEqual(finish.mergedInto, [], "merged already, by the commit")
        XCTAssertTrue(finish.deleted)
        XCTAssertEqual(try branches(), ["develop", "main"])
        let done = await Git.gitFlowState(in: root)
        XCTAssertNil(done.pending)
    }

    func testLocalChangesToTrackedFilesStopAFinish() async throws {
        let flow = try await initialized()
        try await Git.startFlow(.feature, name: "notes", flow: flow, in: root)
        try commit("notes.txt", "a\n", "Add notes")
        try write("app.txt", "changed\n")
        try write("scratch.txt", "untracked\n")
        do {
            _ = try await Git.finishFlow(.feature, name: "notes", flow: flow, keep: false, tagMessage: nil, in: root)
            XCTFail("local changes should stop it")
        } catch let changes as Git.FlowLocalChanges {
            XCTAssertEqual(changes.files, ["app.txt"], "new files that are not tracked do not count")
        }
        XCTAssertEqual(try git(["symbolic-ref", "--short", "HEAD"]), "feature/notes", "nothing was done")
        try git(["checkout", "--", "app.txt"])
        let finish = try await Git.finishFlow(.feature, name: "notes", flow: flow, keep: false, tagMessage: nil, in: root)
        XCTAssertEqual(finish.mergedInto, ["develop"])
    }

    func testConfigOutputIsReadWithEmptyValues() {
        let data = Data("gitflow.branch.master\nmain\0gitflow.prefix.versiontag\n\0diffcode.gitflow.keep\ntrue\0flag\0".utf8)
        XCTAssertEqual(Git.parseConfigZ(data), ["gitflow.branch.master": "main", "gitflow.prefix.versiontag": "",
                                               "diffcode.gitflow.keep": "true", "flag": ""])
        XCTAssertNil(GitFlow.prefixProblem("feature/"))
        XCTAssertNotNil(GitFlow.prefixProblem(""))
        XCTAssertNotNil(GitFlow.prefixProblem("a b/"))
        XCTAssertNil(GitFlow.tagPrefixProblem(""))
        XCTAssertNil(GitFlow.tagPrefixProblem("v"))
    }
}
