import XCTest
@testable import DifKit

/// Tags, pushing a branch that is not checked out, dropping a commit, archives and pull request pages (#33).
final class RefEditTests: GitFixture {
    func testATagIsMadeDeletedAndPutBackAnnotatedOrNot() async throws {
        let first = try await output("rev-parse", "HEAD")
        _ = try await commit("a.txt", "one\n", "Second")
        try await Git.createTag("v1.0", at: first, in: root)
        let value1 = try await output("rev-parse", "v1.0^{commit}")
        XCTAssertEqual(value1, first)
        try git("tag", "-a", "-m", "Release notes", "v2.0")
        let annotatedFound = await Git.tagObject("v2.0", in: root)
        let annotated = try XCTUnwrap(annotatedFound)
        let value2 = try await output("cat-file", "-t", annotated)
        XCTAssertEqual(value2, "tag")
        try await Git.deleteTag("v2.0", in: root)
        let value3 = await Git.tagObject("v2.0", in: root)
        XCTAssertNil(value3)
        try await Git.restoreTag("v2.0", object: annotated, in: root)
        let value4 = try await output("tag", "-l", "--format=%(contents:subject)", "v2.0")
        XCTAssertEqual(value4, "Release notes")
        XCTAssertEqual(Git.tagNameProblem("v1.0", existing: ["v1.0"]), L("A tag named “v1.0” already exists", "已有名为“v1.0”的标签"))
        XCTAssertNotNil(Git.tagNameProblem("bad name", existing: []))
        XCTAssertNotNil(Git.tagNameProblem("", existing: []))
        XCTAssertNil(Git.tagNameProblem("release/1.2", existing: []))
    }

    func testTagsGoToTheRemoteAndAwayFromIt() async throws {
        let remote = try addRemote()
        try await Git.createTag("v1.0", at: "HEAD", in: root)
        try await Git.pushTag("v1.0", remote: "origin", in: root)
        let value5 = try await output("tag", "-l", "v1.0", in: remote).isEmpty
        XCTAssertFalse(value5)
        try await Git.deleteRemoteTag("v1.0", remote: "origin", in: root)
        let value6 = try await output("tag", "-l", "v1.0", in: remote).isEmpty
        XCTAssertTrue(value6)
        let value7 = await Git.tagObject("v1.0", in: root)
        XCTAssertNotNil(value7, "the tag here stays")
    }

    func testABranchThatIsNotCheckedOutIsPushedAndFollowsWhereItWent() async throws {
        let remote = try addRemote()
        try git("branch", "feature")
        try git("switch", "-q", "feature")
        let tip = try await commit("c.txt", "see\n", "Feature work")
        try git("switch", "-q", "main")
        try await Git.pushBranch("feature", to: "origin", as: "feature", setUpstream: true, in: root)
        let value8 = try await output("rev-parse", "refs/heads/feature", in: remote)
        XCTAssertEqual(value8, tip)
        let value9 = try await output("rev-parse", "--abbrev-ref", "feature@{upstream}")
        XCTAssertEqual(value9, "origin/feature")
        let value10 = try await output("rev-parse", "--abbrev-ref", "HEAD")
        XCTAssertEqual(value10, "main", "nothing was checked out")
        XCTAssertEqual(Git.defaultRemote(["origin"]), "origin")
        XCTAssertEqual(Git.defaultRemote(["upstream", "origin"]), "origin")
        XCTAssertNil(Git.defaultRemote(["a", "b"]))
        XCTAssertNil(Git.defaultRemote([]))
    }

    func testDroppingACommitReplaysTheOnesAfterIt() async throws {
        _ = try await commit("a.txt", "one\ntwo\nthree\nfour\n", "Add four")
        let unwanted = try await commit("b.txt", "bee\nbuzz\n", "Add buzz")
        _ = try await commit("c.txt", "see\n", "Add c")
        let commits = await Git.commits("HEAD", in: root, limit: 10)
        let target = try XCTUnwrap(commits.first { $0.hash == unwanted })
        let value11 = await Git.dropProblem(target, in: root)
        XCTAssertNil(value11)
        let move = try await Git.dropCommit(unwanted, autostash: false, in: root)
        XCTAssertEqual(move.branch, "main")
        XCTAssertEqual(try read("b.txt"), "bee\n")
        XCTAssertEqual(try read("c.txt"), "see\n")
        let value12 = try await output("log", "--format=%s")
        XCTAssertEqual(value12, "Add c\nAdd four\nInitial import")
        // Undo puts the branch back, the dropped commit with it.
        try await Git.undoHeadMove(move, in: root)
        let value13 = try await output("rev-parse", "HEAD~1")
        XCTAssertEqual(value13, unwanted)
    }

    func testOnlyAPlainCommitOfTheBranchCanBeDropped() async throws {
        let commits = await Git.commits("HEAD", in: root, limit: 10)
        let first = try XCTUnwrap(commits.first)
        let value14 = await Git.dropProblem(first, in: root)
        XCTAssertNotNil(value14, "the first commit")
        try git("switch", "-q", "-c", "side")
        let side = try await commit("s.txt", "s\n", "Side")
        try git("switch", "-q", "main")
        let mainOwn = try await commit("m.txt", "m\n", "Main")
        let elsewhereFound = await Git.commits("side", in: root, limit: 1).first
        let elsewhere = try XCTUnwrap(elsewhereFound)
        XCTAssertEqual(elsewhere.hash, side)
        let value15 = await Git.dropProblem(elsewhere, in: root)
        XCTAssertNotNil(value15, "not on the current branch")
        try git("merge", "-q", "--no-edit", "side")
        let beforeMergeFound = await Git.commits("HEAD", in: root, limit: 10).first { $0.hash == mainOwn }
        let beforeMerge = try XCTUnwrap(beforeMergeFound)
        let value16 = await Git.dropProblem(beforeMerge, in: root)
        XCTAssertNotNil(value16, "a merge came after it")
        let mergeFound = await Git.commits("HEAD", in: root, limit: 1).first
        let merge = try XCTUnwrap(mergeFound)
        let value17 = await Git.dropProblem(merge, in: root)
        XCTAssertNotNil(value17, "a merge")
    }

    func testAnArchiveHoldsTheCommitsFilesInOneFolder() async throws {
        let first = try await output("rev-parse", "HEAD")
        _ = try await commit("c.txt", "see\n", "Later")
        let zip = scratch.appendingPathComponent("app-1234567.zip")
        try await Git.archive(first, to: zip, in: root)
        let listing = try run("/usr/bin/unzip", "-Z1", zip.path)
        XCTAssertEqual(Set(listing.split(separator: "\n").map(String.init)), ["app-1234567/", "app-1234567/a.txt", "app-1234567/b.txt"])
        let tarball = scratch.appendingPathComponent("app-v1.tar.gz")
        try await Git.archive(first, to: tarball, in: root)
        let entries = try run("/usr/bin/tar", "-tzf", tarball.path)
        XCTAssertTrue(entries.contains("app-v1/a.txt"))
        XCTAssertEqual(Git.archiveFormat(for: URL(fileURLWithPath: "/x/a.tgz")), "tar.gz")
        XCTAssertEqual(Git.archiveFormat(for: URL(fileURLWithPath: "/x/a.ZIP")), "zip")
        XCTAssertEqual(Git.archiveStem(URL(fileURLWithPath: "/x/app-v1.tar.gz")), "app-v1")
    }

    private func run(_ tool: String, _ arguments: String...) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: tool)
        process.arguments = arguments
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(decoding: data, as: UTF8.self)
    }

    func testPullRequestPagesOnTheHostsThatHaveThem() {
        let cases: [(String, String, String?)] = [
            ("git@github.com:me/app.git", "feature/x", "https://github.com/me/app/pull/new/feature/x"),
            ("https://github.com/me/app", "fix", "https://github.com/me/app/pull/new/fix"),
            ("ssh://git@gitlab.com:2222/group/sub/app.git", "a b", "https://gitlab.com/group/sub/app/-/merge_requests/new?merge_request%5Bsource_branch%5D=a%20b"),
            ("https://user@gitlab.example.com/team/app.git", "dev", "https://gitlab.example.com/team/app/-/merge_requests/new?merge_request%5Bsource_branch%5D=dev"),
            ("git@bitbucket.org:me/app.git", "dev", "https://bitbucket.org/me/app/pull-requests/new?source=dev"),
            ("git@example.com:me/app.git", "dev", nil),
            ("/srv/git/app.git", "dev", nil),
        ]
        for (remote, branch, page) in cases {
            XCTAssertEqual(Git.pullRequestURL(remoteURL: remote, branch: branch)?.absoluteString, page, remote)
        }
        let urls = Git.parseRemoteURLs("origin\tgit@github.com:me/app.git (fetch)\norigin\tgit@github.com:me/app.git (push)\nfork\t/tmp/f (fetch)\n")
        XCTAssertEqual(urls, ["origin": "git@github.com:me/app.git", "fork": "/tmp/f"])
        let local = GitRef(name: "refs/heads/fix", shortName: "fix", kind: .local, target: "", upstream: "origin/fix", date: Date())
        XCTAssertEqual(AppStore.pullRequestPage(for: local, remoteURLs: urls)?.absoluteString, "https://github.com/me/app/pull/new/fix")
        let unpushed = GitRef(name: "refs/heads/new", shortName: "new", kind: .local, target: "", upstream: nil, date: Date())
        XCTAssertNil(AppStore.pullRequestPage(for: unpushed, remoteURLs: urls))
        let fork = GitRef(name: "refs/remotes/fork/x", shortName: "fork/x", kind: .remote, target: "", upstream: nil, date: Date())
        XCTAssertNil(AppStore.pullRequestPage(for: fork, remoteURLs: urls))
    }
}
