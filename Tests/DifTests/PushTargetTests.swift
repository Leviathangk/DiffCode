import XCTest
@testable import DifKit

/// Pushing to and pulling from a branch the current one does not follow (#143), against remotes in a folder.
@MainActor
final class PushTargetTests: XCTestCase {
    private var folder: URL!
    private var project: Project!
    private var store: AppStore!

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-target-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for bare in ["origin.git", "mirror.git"] { try git(folder, "init", "-q", "--bare", "-b", "main", bare) }
        let shop = folder.appendingPathComponent("shop")
        try git(folder, "clone", "-q", folder.appendingPathComponent("origin.git").path, "shop")
        try git(shop, "config", "user.name", "Test Author")
        try git(shop, "config", "user.email", "test@example.com")
        try git(shop, "config", "commit.gpgsign", "false")
        try git(shop, "switch", "-q", "-C", "main")
        try commit("a.txt", "Start", in: shop)
        try git(shop, "push", "-q", "-u", "origin", "main")
        try git(shop, "push", "-q", "origin", "main:release")
        project = Project(url: shop)
        store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        store.projects = [project]
        store.selectedProjectID = project.id
        try await read()
    }

    override func tearDown() async throws {
        store.closeDown()
        try? FileManager.default.removeItem(at: folder)
    }

    @discardableResult
    private func git(_ dir: URL, _ arguments: String...) throws -> String {
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = dir
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let out = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
        return String(decoding: out, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func commit(_ file: String, _ subject: String, in dir: URL) throws {
        try Data((subject + "\n").utf8).write(to: dir.appendingPathComponent(file))
        try git(dir, "add", "-A")
        try git(dir, "commit", "-q", "-m", subject)
    }

    /// Someone else's commit on `branch` of origin.
    private func commitElsewhere(_ file: String, _ subject: String, on branch: String) throws {
        let other = folder.appendingPathComponent("other")
        if !FileManager.default.fileExists(atPath: other.path) {
            try git(folder, "clone", "-q", folder.appendingPathComponent("origin.git").path, "other")
            try git(other, "config", "user.name", "Test Author")
            try git(other, "config", "user.email", "test@example.com")
            try git(other, "config", "commit.gpgsign", "false")
        }
        try git(other, "switch", "-q", branch)
        try commit(file, subject, in: other)
        try git(other, "push", "-q", "origin", branch)
    }

    private func wait(_ what: String, _ condition: () -> Bool) async throws {
        for _ in 0..<500 { if condition() { break }; try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(condition(), what)
    }

    private func read() async throws {
        project.refresh()
        try await wait("read") { !project.isBeingRead && project.status.branch != nil }
    }

    /// Waits for the picker's rows, as "name" or "+name" for a new one.
    private func rows() async throws -> [String] {
        try await wait("the picker") { store.popup == .quickOpen && store.quickOpen.scope == .remoteBranches && !store.quickOpen.isIndexing }
        return listed
    }

    private var listed: [String] {
        store.quickOpen.items.map { item in
            switch item {
            case .ref(let ref, _): return ref.shortName
            case .newRemoteBranch(let target): return "+" + target.name
            default: return "?"
            }
        }
    }

    private func pick(_ row: String) throws {
        store.quickOpen.activate(try XCTUnwrap(listed.firstIndex(of: row), "\(listed)"))
    }

    private var origin: URL { folder.appendingPathComponent("origin.git") }

    func testPushingToAnotherBranchLeavesTheOneItFollows() async throws {
        try commit("b.txt", "Second", in: project.url)
        try await read()
        store.push(in: project)
        try await wait("the push dialog") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.target?.title, "origin/main")
        XCTAssertNil(store.dialog?.option)

        store.changeDialogTarget()
        let offered = try await rows()
        XCTAssertEqual(offered, ["origin/main", "origin/release"])
        try pick("origin/release")
        try await wait("asked again") { store.dialog?.target?.title == "origin/release" }
        XCTAssertEqual(store.dialog?.items.filter { !$0.isHeader }.map(\.title), ["Second", "b.txt"])
        XCTAssertEqual(store.dialog?.option?.isOn, false)
        store.answerDialog(confirmed: true)
        try await wait("pushed") { store.toast?.contains("origin/release") == true }
        let head = try git(project.url, "rev-parse", "HEAD")
        XCTAssertEqual(try git(origin, "rev-parse", "release"), head)
        XCTAssertNotEqual(try git(origin, "rev-parse", "main"), head, "only the one picked")
        XCTAssertEqual(try git(project.url, "rev-parse", "--abbrev-ref", "@{upstream}"), "origin/main")

        // Level with it now: nothing to push there, and the way to another branch.
        store.push("main", to: .init(remote: "origin", branch: "release"), in: project)
        try await wait("level") { store.toastAction != nil && store.toast?.contains("origin/release") == true }
        XCTAssertNil(store.dialog)
    }

    /// "New Tag…" in Find Action and the Git menu (#158): the last commit gets it, and so does the remote when ticked.
    func testTheTagCommandTagsTheLastCommitAndPushesItWhenTicked() async throws {
        let command = try XCTUnwrap(store.commands.first { $0.id == "git.newTag" })
        XCTAssertEqual(command.key, "", "no key until the user gives it one")
        XCTAssertTrue(command.title.lowercased().contains("tag"), "what is typed in Find Action, whichever the language")
        XCTAssertEqual(command.isEnabled?(), true)
        try commit("b.txt", "Second", in: project.url)
        let head = try git(project.url, "rev-parse", "HEAD")
        command.action()
        try await wait("asked") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.message, "Second")
        XCTAssertEqual(store.dialog?.title.contains(head.prefix(7)), true)
        XCTAssertEqual(store.dialog?.option?.isOn, false)
        store.toggleDialogOption()
        store.answerDialog(confirmed: true, text: "v1.0")
        try await wait("tagged") { store.toast?.contains("v1.0") == true && project.activity == nil }
        XCTAssertEqual(try git(project.url, "rev-parse", "v1.0"), head)
        XCTAssertEqual(try git(origin, "rev-parse", "v1.0"), head)

        // Nothing to tag in a repository without a commit.
        try git(folder, "init", "-q", "-b", "main", "empty")
        project = Project(url: folder.appendingPathComponent("empty"))
        store.projects = [project]
        store.selectedProjectID = project.id
        try await read()
        store.toast = nil
        command.action()
        try await wait("told") { store.toast != nil }
        XCTAssertEqual(store.toast, L("There are no commits yet", "还没有提交"))
        XCTAssertNil(store.dialog)
        store.projects = []
        XCTAssertEqual(command.isEnabled?(), false)
    }

    func testANewBranchIsTypedAndFollowedWhenTicked() async throws {
        try git(project.url, "remote", "add", "mirror", folder.appendingPathComponent("mirror.git").path)
        // Nothing to push to the one it follows; the message leads on.
        store.push(in: project)
        try await wait("nothing to push") { store.toastAction != nil }
        store.toastAction?.handler()
        let offered = try await rows()
        XCTAssertEqual(offered, ["+mirror/main", "origin/main", "origin/release"], "its own name, where that does not exist")
        store.quickOpen.query = "topic/x"
        store.quickOpen.update()
        XCTAssertEqual(listed, ["+origin/topic/x", "+mirror/topic/x"])
        store.quickOpen.query = "mirror/topic/x"
        store.quickOpen.update()
        XCTAssertEqual(listed, ["+mirror/topic/x"])
        store.quickOpen.query = "bad..name"
        store.quickOpen.update()
        XCTAssertEqual(listed, [])
        store.quickOpen.query = "mirror/topic/x"
        store.quickOpen.update()
        try pick("+mirror/topic/x")
        try await wait("asked") { store.dialog?.target?.title == "mirror/topic/x" }
        XCTAssertEqual(store.dialog?.option?.isOn, false)
        store.toggleDialogOption()
        store.answerDialog(confirmed: true)
        try await wait("pushed") { store.toast?.contains("mirror/topic/x") == true && project.activity == nil }
        XCTAssertEqual(try git(folder.appendingPathComponent("mirror.git"), "rev-parse", "topic/x"), try git(project.url, "rev-parse", "HEAD"))
        XCTAssertEqual(try git(project.url, "rev-parse", "--abbrev-ref", "@{upstream}"), "mirror/topic/x")
    }

    func testSeveralRemotesAndNoUpstreamAsksWhichRatherThanGivingUp() async throws {
        try git(project.url, "remote", "rename", "origin", "home")
        try git(project.url, "remote", "add", "mirror", folder.appendingPathComponent("mirror.git").path)
        try git(project.url, "switch", "-q", "-c", "topic")
        try await read()
        store.push(in: project)
        let offered = try await rows()
        XCTAssertEqual(offered, ["+home/topic", "+mirror/topic", "home/main", "home/release"].sorted { a, b in
            // `git remote` lists them by name.
            a.hasPrefix("+") != b.hasPrefix("+") ? a.hasPrefix("+") : a < b
        })
        try pick("+mirror/topic")
        try await wait("asked") { store.dialog?.target?.title == "mirror/topic" }
        XCTAssertEqual(store.dialog?.option?.isOn, true, "it follows none yet")
        store.answerDialog(confirmed: true)
        try await wait("pushed") { store.toast?.contains("mirror/topic") == true && project.activity == nil }
        XCTAssertEqual(try git(project.url, "rev-parse", "--abbrev-ref", "@{upstream}"), "mirror/topic")
    }

    func testATargetWithCommitsOfItsOwnIsPulledFirst() async throws {
        try commitElsewhere("theirs.txt", "Theirs", on: "release")
        try git(project.url, "fetch", "-q")
        try commit("b.txt", "Mine", in: project.url)
        try git(project.url, "config", "pull.rebase", "false")
        try await read()
        store.push("main", to: .init(remote: "origin", branch: "release"), in: project)
        try await wait("told") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.items.map(\.title), ["Theirs"])
        XCTAssertNil(store.dialog?.alternateTitle, "no force push here")
        XCTAssertEqual(store.dialog?.target?.title, "origin/release")
        store.answerDialog(confirmed: true)
        try await wait("pulled") { store.toast != nil && project.activity == nil }
        XCTAssertTrue(FileManager.default.fileExists(atPath: project.url.appendingPathComponent("theirs.txt").path))
        XCTAssertEqual(store.toast, L("Pulled 1 commit from origin/release", "已从 origin/release 拉取 1 个提交"))
        XCTAssertEqual(try git(project.url, "rev-parse", "--abbrev-ref", "@{upstream}"), "origin/main")
    }

    func testPullAsksWhereFromAndCanPullAnotherBranch() async throws {
        // Not fetched here yet: the pull itself brings it.
        try commitElsewhere("theirs.txt", "Theirs", on: "release")
        store.askToPull(in: project)
        try await wait("asked") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.target?.title, "origin/main")
        XCTAssertEqual(store.dialog?.items.count, 0)
        store.changeDialogTarget()
        let offered = try await rows()
        XCTAssertEqual(offered, ["origin/main", "origin/release"], "nothing new to make for a pull")
        store.quickOpen.query = "nowhere"
        store.quickOpen.update()
        XCTAssertEqual(listed, [])
        store.quickOpen.query = ""
        store.quickOpen.update()
        try pick("origin/release")
        try await wait("asked again") { store.dialog?.target?.title == "origin/release" }
        XCTAssertTrue(store.dialog?.message.contains("origin/main") == true, "it says what the branch goes on following")
        store.answerDialog(confirmed: true)
        try await wait("pulled") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(store.toast, L("Pulled 1 commit from origin/release", "已从 origin/release 拉取 1 个提交"))
        XCTAssertEqual(try git(project.url, "log", "-1", "--format=%s"), "Theirs")

        // Local changes in the way: put aside, and the same branch pulled again.
        try commitElsewhere("theirs.txt", "Theirs again", on: "release")
        try Data("mine\n".utf8).write(to: project.url.appendingPathComponent("theirs.txt"))
        try await read()
        store.pull(in: project, from: .init(remote: "origin", branch: "release"))
        try await wait("in the way") { store.dialog != nil }
        store.answerDialog(confirmed: true)
        try await wait("pulled again") { project.activity == nil && store.dialog != nil }
        XCTAssertEqual(try git(project.url, "log", "-1", "--format=%s"), "Theirs again")
    }

    func testABranchThatFollowsNonePicksWhereToPullFrom() async throws {
        try git(project.url, "switch", "-q", "-c", "topic")
        try await read()
        store.askToPull(in: project)
        let offered = try await rows()
        XCTAssertEqual(offered, ["origin/main", "origin/release"])
        try pick("origin/main")
        try await wait("asked") { store.dialog?.target?.title == "origin/main" }
    }

    func testTheCommitsLookedAtInTheLogArePushedWhereTheyWereToGo() async throws {
        try commit("b.txt", "Second", in: project.url)
        try await read()
        let release = Git.RemoteBranch(remote: "origin", branch: "release")
        store.push("main", to: release, in: project)
        try await wait("asked") { store.dialog?.target?.title == "origin/release" }
        store.answerDialogAlternate()
        XCTAssertEqual(project.logRange?.push, .init(local: "main", target: release))
        XCTAssertEqual(project.logRange?.exclude, "refs/remotes/origin/release")
    }

    /// The Push button over the changes (#163) asks, or pushes at once to the branch it follows, as the setting for Commit
    /// and Push says. A new branch is asked about either way, and so is every push from a menu.
    func testThePanelsPushButtonGoesByTheSettingForCommitAndPush() async throws {
        let settings = store.settings, before = settings.confirmCommitPush
        defer { settings.confirmCommitPush = before }
        func pushed() -> String? { try? git(origin, "log", "-1", "--format=%s", "main") }
        try commit("b.txt", "Second", in: project.url)
        try await read()
        settings.confirmCommitPush = true
        store.pushFromPanel(in: project)
        try await wait("asked") { store.dialog?.target?.title == "origin/main" }
        store.answerDialog(confirmed: false)
        settings.confirmCommitPush = false
        // Pressed twice: pushed once, and no word about the other.
        store.pushFromPanel(in: project)
        store.pushFromPanel(in: project)
        let done = L("Pushed 1 commit", "已推送 1 个提交")
        try await wait("pushed") { store.toast?.contains(done) == true && project.activity == nil }
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertTrue(store.toast?.contains(done) == true, store.toast ?? "-")
        XCTAssertNil(store.dialog)
        XCTAssertEqual(pushed(), "Second")

        try commit("c.txt", "Third", in: project.url)
        try await read()
        store.push(in: project)
        try await wait("a menu asks") { store.dialog?.target?.title == "origin/main" }
        store.answerDialog(confirmed: false)
        store.pushFromPanel(in: project)
        try await wait("the next one") { project.activity == nil && pushed() == "Third" }

        // Someone else's commits come first, and a new branch has nowhere to go yet.
        try commitElsewhere("theirs.txt", "Theirs", on: "main")
        try git(project.url, "fetch", "-q")
        try commit("d.txt", "Fourth", in: project.url)
        try await read()
        store.pushFromPanel(in: project)
        try await wait("asked to pull") { store.dialog != nil }
        store.answerDialog(confirmed: false)
        XCTAssertEqual(pushed(), "Theirs")
        try git(project.url, "switch", "-q", "-c", "topic")
        try await read()
        store.pushFromPanel(in: project)
        try await wait("a new branch") { store.dialog?.target?.title == "origin/topic" }
    }

    /// The commit button does what was last picked in its menu (#121), and is named for it.
    func testTheCommitButtonGoesOnWithTheWayLastPicked() async throws {
        let origin = folder.appendingPathComponent("origin.git"), settings = store.settings
        let before = (settings.commitThenPush, settings.confirmCommitPush)
        defer { (settings.commitThenPush, settings.confirmCommitPush) = before; settings.save() }
        (settings.commitThenPush, settings.confirmCommitPush) = (false, false)
        func commit(_ subject: String, pushed: Bool, _ start: () -> Void) async throws {
            try Data((subject + "\n").utf8).write(to: project.url.appendingPathComponent("a.txt"))
            try await read()
            project.commitMessage = subject
            start()
            try await wait(subject) { !project.isCommitting && project.commitMessage.isEmpty }
            XCTAssertEqual(try git(project.url, "log", "-1", "--format=%s"), subject)
            if pushed { try await wait("\(subject) pushed") { (try? git(origin, "log", "-1", "--format=%s", "main")) == subject && project.activity == nil } }
        }
        try await commit("Kept here", pushed: false) { store.commitAsUsual() }
        try await commit("Sent", pushed: true) { store.commitFromMenu(thenPush: true) }
        XCTAssertTrue(settings.commitThenPush)
        try await commit("Sent as well", pushed: true) { store.commitAsUsual() }
        try await commit("Kept again", pushed: false) { store.commitFromMenu(thenPush: false) }
        XCTAssertFalse(settings.commitThenPush)
        // The shortcut for the other way changes nothing for the button.
        try await commit("Sent once", pushed: true) { store.commitCurrent(thenPush: true) }
        try await commit("Kept as before", pushed: false) { store.commitAsUsual() }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(try git(origin, "log", "-1", "--format=%s", "main"), "Sent once")
    }

    func testTheCommitButtonSaysWhetherItPushes() {
        for (merging, amend) in [(false, false), (false, true), (true, false)] {
            let plain = CommitPanel.commitTitle(merging: merging, amend: amend, thenPush: false)
            let pushing = CommitPanel.commitTitle(merging: merging, amend: amend, thenPush: true)
            XCTAssertFalse(plain.contains("Push") || plain.contains("推送"), plain)
            XCTAssertTrue(pushing.contains("Push") || pushing.contains("推送"), pushing)
        }
    }
}
