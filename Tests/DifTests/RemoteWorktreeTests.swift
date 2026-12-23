import XCTest
@testable import DifKit

/// Linked work trees of a repository on another computer (#166). A local shell stands in for ssh, as in `SSHTests`.
final class RemoteWorktreeTests: XCTestCase {
    private var base: URL!
    private var shop: URL!
    private var store: AppStore!
    private let target = SSHTarget(user: "test", host: "stand-in")
    private static var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))?

    @MainActor override func setUp() async throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        let made = FileManager.default.temporaryDirectory.appendingPathComponent("dif-remote-worktrees-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: made, withIntermediateDirectories: true)
        // As git names it: /private/var, not /var.
        base = URL(fileURLWithPath: made.path.withCString { String(cString: realpath($0, nil)) })
        shop = base.appendingPathComponent("shop")
        try FileManager.default.createDirectory(at: shop, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try Data("one\n".utf8).write(to: shop.appendingPathComponent("a.txt"))
        try git("add", "-A")
        try git("commit", "-q", "-m", "Start")
        store = AppStore(single: SingleRepository(folder: base, roots: [], inRepository: false))
    }

    @MainActor override func tearDown() async throws {
        store.closeDown()
        store = nil
        if let saved = Self.savedLauncher { SSH.launcher = saved }
        try? FileManager.default.removeItem(at: base)
    }

    private func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = shop
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    private func there(_ path: String) -> URL { .ssh(target, path: base.appendingPathComponent(path).path) }

    @MainActor private func add(_ path: String) -> Project {
        let project = Project(url: there(path))
        store.addInstalled(project)
        store.select(project)
        return project
    }

    /// The listed projects: their folder's path below `base`, with a + for those git listed.
    @MainActor private var listed: [String] {
        store.projects.map { ($0.isDerived ? "+" : "") + $0.url.remotePath.dropFirst(base.path.count + 1) }
    }

    @MainActor private func waitUntil(_ what: String, _ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<1000 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("timed out: \(what); \(listed) \(store.projects.map { $0.errorMessage ?? "-" })", file: file, line: line)
    }

    /// The look at its status says which there are, and git lists them as it does here, one whose folder is gone marked
    /// by us as well as by git.
    func testTheyAreNoticedAndListed() async throws {
        let main = there("shop")
        let found = await Git.gitDirectory(in: main)
        let directory = try XCTUnwrap(found)
        func noticed() async throws -> [String] {
            let text = await Git.state(in: directory).worktrees
            return try XCTUnwrap(text).split(separator: "\n").map(String.init).sorted()
        }
        var now = try await noticed()
        XCTAssertEqual(now, [])
        let here = await Git.state(in: shop.appendingPathComponent(".git"))
        XCTAssertNil(here.worktrees, "a folder here is watched instead")
        var list = await Git.worktrees(in: main)
        XCTAssertEqual(list, [Git.Worktree(path: shop.path, branch: "refs/heads/main")])

        let fix = base.appendingPathComponent(".worktrees/fix/shop"), odd = base.appendingPathComponent("it's (new)/x y")
        try git("worktree", "add", "-q", "-b", "fix", fix.path)
        try git("worktree", "add", "-q", "--detach", odd.path)
        now = try await noticed()
        XCTAssertEqual(now, [fix.path + "/.git", odd.path + "/.git"])
        // The same list as here; from a linked one too.
        let expected = await Git.worktrees(in: shop)
        XCTAssertEqual(expected.map(\.path), [shop.path, fix.path, odd.path])
        list = await Git.worktrees(in: main)
        XCTAssertEqual(list, expected)
        list = await Git.worktrees(in: there(".worktrees/fix/shop"))
        XCTAssertEqual(list, expected)
        // Asked by a link to its folder, it is still the first; the others by what git says.
        try FileManager.default.createSymbolicLink(at: base.appendingPathComponent("link"), withDestinationURL: shop)
        list = await Git.worktrees(in: there("link"))
        XCTAssertEqual(list.map(\.path), [base.path + "/link", fix.path, odd.path])

        // Newer gits can keep a path from there instead (`worktree.useRelativePaths`).
        let said = try String(contentsOf: fix.appendingPathComponent(".git"), encoding: .utf8)
        let kept = said.dropFirst("gitdir: ".count).trimmingCharacters(in: .newlines) + "/gitdir"
        let relative = "../../../../.worktrees/fix/shop/.git"
        try Data((relative + "\n").utf8).write(to: URL(fileURLWithPath: kept))
        now = try await noticed()
        XCTAssertEqual(now, [relative, odd.path + "/.git"])
        try Data((fix.path + "/.git\n").utf8).write(to: URL(fileURLWithPath: kept))

        // Its folder deleted, without a word to git.
        try FileManager.default.removeItem(at: fix)
        now = try await noticed()
        XCTAssertEqual(now, [odd.path + "/.git"])
        list = await Git.worktrees(in: main)
        XCTAssertEqual(list.map(\.isPrunable), [false, true, false])
        // Nowhere to ask: nothing is known, which is not the same as none.
        let nowhere = await Git.state(in: there("gone/.git"))
        XCTAssertNil(nowhere.worktrees)
        list = await Git.worktrees(in: there("gone"))
        XCTAssertEqual(list, [])
    }

    @MainActor func testTheyAreListedAsThoseHere() async throws {
        try git("worktree", "add", "-q", "-b", "fix", "../.worktrees/fix/shop")
        let main = add("shop")
        try await waitUntil("the one there is") { store.projects.count == 2 && store.projects[1].hasLoaded }
        let fix = store.projects[1]
        XCTAssertEqual(listed, ["shop", "+.worktrees/fix/shop"])
        XCTAssertEqual(fix.worktreeOf, main.id)
        XCTAssertEqual(fix.status.branch, "fix")

        // Its changes count, and it can be selected, as one here.
        try Data("two\n".utf8).write(to: base.appendingPathComponent(".worktrees/fix/shop/a.txt"))
        store.select(fix)
        try await waitUntil("its change") { fix.status.changes.count == 1 }
        XCTAssertEqual(main.status.changes.count, 0)

        // One made there meanwhile comes at the next look, with no Refresh asked for; a folder deleted goes.
        store.countsAsInFront = true
        store.select(main)
        try await waitUntil("the last look") { store.projects.allSatisfy { !$0.isBeingRead } }
        try git("worktree", "add", "-q", "-b", "cart", "../cart")
        try await waitUntil("the new one") { store.projects.count == 3 && store.projects.allSatisfy { $0.hasLoaded && !$0.isBeingRead } }
        // Shown with no refresh of its own, as a file found by a search is: looked at now, not when it was planned.
        let shown = Date()
        store.selectedProjectID = fix.id
        try await waitUntil("a look at the one on screen") { fix.isBeingRead }
        XCTAssertLessThan(Date().timeIntervalSince(shown), 2)
        XCTAssertEqual(listed.last, "+cart")
        try FileManager.default.removeItem(at: base.appendingPathComponent(".worktrees"))
        main.refresh()
        try await waitUntil("the deleted one gone") { store.projects.count == 2 }
        XCTAssertEqual(listed, ["shop", "+cart"])
        XCTAssertEqual(store.currentProject?.id, main.id, "back to its repository")

        // Removed the way git does it, the last one goes too.
        try git("worktree", "remove", "../cart")
        main.refresh()
        try await waitUntil("the last one gone") { store.projects.count == 1 }
    }

    /// One the user added stays theirs and goes under its repository, whichever of the two came first.
    @MainActor func testOneAddedByHandGoesUnderItsRepository() async throws {
        try git("worktree", "add", "-q", "-b", "fix", "../fix")
        let fix = add("fix")
        try await waitUntil("the work tree on its own") { fix.worktreesStamp != nil }
        XCTAssertEqual(store.projects.count, 1)
        XCTAssertNil(fix.worktreeOf, "its repository is not listed")
        let main = add("shop")
        try await waitUntil("its repository") { fix.worktreeOf == main.id }
        XCTAssertEqual(listed, ["fix", "shop"])

        // Made and added between two looks at the repository: asked for itself, it finds its place.
        main.stopWatching()
        try git("worktree", "add", "-q", "-b", "cart", "../cart")
        let cart = add("cart")
        try await waitUntil("the new one") { cart.worktreeOf == main.id }
        XCTAssertFalse(cart.isDerived)

        // One git listed, then typed as an address: the user's from then on.
        try git("worktree", "add", "-q", "-b", "search", "../search")
        main.refresh()
        try await waitUntil("the one git lists") { store.projects.count == 4 }
        XCTAssertEqual(listed.last, "+search")
        store.addSSHProject("test@stand-in:\(base.path)/search")
        try await waitUntil("the user's own") { !store.projects[3].isDerived }
        XCTAssertEqual(store.projects.count, 4)
        XCTAssertEqual(store.currentProject?.id, store.projects[3].id)
    }

    /// A branch checked out in a work tree there that is not listed (yet): added and shown, then the same one again.
    @MainActor func testABranchCheckedOutThereOpensItsWorkTree() async throws {
        let main = add("shop")
        try await waitUntil("the repository") { main.worktreesStamp != nil }
        main.stopWatching()
        try git("worktree", "add", "-q", "-b", "fix", "../fix")
        let branch = try await Git.refs(in: shop).first { $0.shortName == "fix" }
        let fix = try XCTUnwrap(branch)
        store.checkout(fix, in: main)
        try await waitUntil("its work tree") { store.projects.count == 2 && store.projects[1].worktreeOf == main.id }
        XCTAssertEqual(store.projects[1].key, there("fix").projectKey)
        XCTAssertEqual(store.currentProject?.id, store.projects[1].id)
        store.select(main)
        store.checkout(fix, in: main)
        try await waitUntil("the same one") { store.currentProject?.id == store.projects[1].id }
        XCTAssertEqual(store.projects.count, 2)
    }

    /// The work tree selected at the last launch is selected again once it is listed, unless something was picked in the
    /// meantime: another computer takes its time.
    @MainActor func testTheOneSelectedLastTimeComesBackUnlessAnotherWasPicked() async throws {
        try git("worktree", "add", "-q", "-b", "fix", "../fix")
        for picked in [false, true] {
            store.projects = []
            let main = Project(url: there("shop"))
            store.addInstalled(main)
            store.awaitWorktree(there("fix").projectKey)
            if picked { store.select(main) }
            try await waitUntil("the work tree") { store.projects.count == 2 }
            XCTAssertEqual(store.currentProject?.id, picked ? main.id : store.projects[1].id, "picked: \(picked)")
        }
    }

    /// A merge there that stops at conflicts is told from one that failed: its marker files are on that computer.
    @MainActor func testAMergeThereThatStopsAtConflictsSaysSo() async throws {
        try git("checkout", "-q", "-b", "other")
        try Data("theirs\n".utf8).write(to: shop.appendingPathComponent("a.txt"))
        try git("commit", "-q", "-am", "Theirs")
        try git("checkout", "-q", "main")
        try Data("ours\n".utf8).write(to: shop.appendingPathComponent("a.txt"))
        try git("commit", "-q", "-am", "Ours")
        let main = add("shop")
        try await waitUntil("the repository") { main.hasLoaded }
        let branch = try await Git.refs(in: shop).first { $0.shortName == "other" }
        store.merge(try XCTUnwrap(branch), in: main)
        try await waitUntil("the dialog") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.title, L("The merge stopped at conflicts", "合并在冲突处停下了"))
    }
}
