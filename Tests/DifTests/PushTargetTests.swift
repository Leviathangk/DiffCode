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
    private func git(_ dir: URL, _ arguments: String...) throws -> String { try git(dir, arguments) }

    @discardableResult
    private func git(_ dir: URL, _ arguments: [String]) throws -> String {
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = dir
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let out = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitToEnd()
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
        try git(other, "fetch", "-q")
        try git(other, "switch", "-q", branch)
        try git(other, "merge", "-q", "--ff-only", "origin/" + branch)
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

    /// A branch moved back (reset) has nothing to push, but the remote can be made to follow it, or the commits brought back
    /// (#228). One that is only behind says so, as ever.
    func testABranchMovedBackIsForcePushedOrPulled() async throws {
        let shop = project.url
        try git(shop, "switch", "-q", "-c", "feature")
        try commit("b.txt", "One", in: shop)
        try commit("c.txt", "Two", in: shop)
        try git(shop, "push", "-q", "-u", "origin", "feature")
        try git(shop, "reset", "-q", "--hard", "HEAD~1")
        try await read()
        let target = "origin/feature"
        store.push(in: project)
        try await wait("asked") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.title, L("feature was moved back behind \(target)", "feature 已回退，落后于 \(target)"))
        XCTAssertEqual(store.dialog?.items.map(\.title), ["Two"])
        XCTAssertEqual(store.dialog?.confirmTitle, L("Pull", "拉取"))
        XCTAssertEqual(store.dialog?.alternateTitle, L("Force Push…", "强制推送…"))
        let two = try git(origin, "rev-parse", "feature")
        store.answerDialogAlternate()
        try await wait("asked again") { store.dialog?.confirmTitle == L("Force Push", "强制推送") }
        XCTAssertEqual(store.dialog?.items.map(\.title), ["Two"])
        XCTAssertEqual(try git(origin, "rev-parse", "feature"), two, "nothing before that is answered")
        store.answerDialog(confirmed: true)
        try await wait("pushed") { store.toast?.contains(target) == true && project.activity == nil }
        XCTAssertEqual(try git(origin, "rev-parse", "feature"), try git(shop, "rev-parse", "HEAD"))

        // Moved back by mistake: a pull brings them here again.
        try commit("d.txt", "Three", in: shop)
        try git(shop, "push", "-q")
        try git(shop, "reset", "-q", "--hard", "HEAD~1")
        try await read()
        (store.toast, store.dialog) = (nil, nil)
        store.push(in: project)
        try await wait("asked") { store.dialog?.alternateTitle != nil }
        store.answerDialog(confirmed: true)
        try await wait("pulled") { (try? git(shop, "log", "-1", "--format=%s")) == "Three" && project.activity == nil }

        // Someone else's commit, which was never here.
        try commitElsewhere("e.txt", "Theirs", on: "feature")
        try git(shop, "fetch", "-q")
        try await read()
        (store.toast, store.dialog) = (nil, nil)
        store.push(in: project)
        try await wait("told") { store.toast?.contains(target) == true }
        XCTAssertNil(store.dialog)
    }

    /// main is force-pushed only once Settings allows it; where it was rewritten, the dialog says where that is (#228).
    func testSettingsSaysWhetherMainCanBeForcePushed() async throws {
        let settings = store.settings, before = (settings.forcePushProtected, SettingsView.lastSection)
        defer { (settings.forcePushProtected, SettingsView.lastSection) = before; settings.save() }
        (settings.forcePushProtected, SettingsView.lastSection) = (false, .general)
        let shop = project.url
        func askedToPush(_ what: String) async throws -> DialogRequest {
            try await read()
            (store.toast, store.dialog) = (nil, nil)
            store.push(in: project)
            try await wait(what) { store.dialog != nil }
            return try XCTUnwrap(store.dialog)
        }
        // Both moved on, and nothing was rewritten: no word of it.
        try commitElsewhere("theirs.txt", "Theirs", on: "main")
        try git(shop, "fetch", "-q")
        try commit("mine.txt", "Mine", in: shop)
        var asked = try await askedToPush("both moved on")
        XCTAssertNil(asked.alternateTitle)
        XCTAssertFalse(asked.message.contains("Git"))

        try git(shop, "pull", "-q", "--rebase")
        try git(shop, "push", "-q")
        try git(shop, "commit", "-q", "--amend", "-m", "Mine, reworded")
        asked = try await askedToPush("amended")
        XCTAssertEqual(asked.alternateTitle, L("Git Settings…", "Git 设置…"))
        XCTAssertEqual(asked.choices.count, 2)
        try git(shop, "reset", "-q", "--hard", "HEAD~1")
        asked = try await askedToPush("moved back")
        XCTAssertEqual(asked.items.map(\.title), ["Mine"])
        XCTAssertTrue(asked.message.contains(L("unless Settings › Git allows it", "除非在 设置 → Git 里允许")))
        store.answerDialogAlternate()
        XCTAssertEqual(store.popup, .settings)
        XCTAssertEqual(SettingsView.lastSection, .git)
        store.dismissPopup()

        settings.forcePushProtected = true
        asked = try await askedToPush("allowed")
        XCTAssertEqual(asked.alternateTitle, L("Force Push…", "强制推送…"))
        store.answerDialogAlternate()
        store.answerDialog(confirmed: true)
        try await wait("pushed") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(try git(origin, "rev-parse", "main"), try git(shop, "rev-parse", "HEAD"))
    }

    /// The tags on a commit are in its menu, each with a menu of its own (#228).
    func testACommitsMenuHasItsTags() async throws {
        let shop = project.url
        try git(shop, "tag", "v1")
        try git(shop, "tag", "-a", "-m", "Second", "v2")
        try git(shop, "remote", "add", "mirror", folder.appendingPathComponent("mirror.git").path)
        project.loadLog(reset: true)
        try await wait("the log") { project.commits.count == 1 && project.remoteNames.count == 2 }
        let commit = try XCTUnwrap(project.commits.first)
        func tags(_ menu: NSMenu) -> [NSMenuItem] {
            menu.items.filter { $0.submenu != nil && $0.title.contains("v") }.sorted { $0.title < $1.title }
        }
        let menu = store.logCommitMenu(commit, in: project)
        XCTAssertEqual(tags(menu).map(\.title), [L("Tag v1", "标签 v1"), L("Tag v2", "标签 v2")])
        let items = try XCTUnwrap(tags(menu).last?.submenu?.items.filter { !$0.isSeparatorItem })
        XCTAssertEqual(items.map(\.title), [L("Push to mirror", "推送到 mirror"), L("Push to origin", "推送到 origin"), L("Delete", "删除"),
                                            L("Delete from mirror…", "从 mirror 删除…"), L("Delete from origin…", "从 origin 删除…")])
        func choose(_ index: Int) { _ = items[index].target?.perform(items[index].action, with: items[index]) }
        choose(1)
        try await wait("pushed") { store.toast?.contains("v2") == true && project.activity == nil }
        XCTAssertEqual(try git(origin, "tag"), "v2")
        choose(4)
        try await wait("asked") { store.dialog != nil }
        store.answerDialog(confirmed: true)
        try await wait("deleted there") { (try? git(origin, "tag")) == "" && project.activity == nil }
        XCTAssertEqual(try git(shop, "tag"), "v1\nv2", "the one here stays")
        choose(2)
        try await wait("deleted here") { (try? git(shop, "tag")) == "v1" && project.activity == nil }

        // The graph's too; and a commit with very many says how many are not in the menu.
        var many = commit
        many.refs = (1...12).map { "tag: refs/tags/r\($0)" }
        let long = NSMenu()
        store.addTagItems(to: long, commit: many, in: project, remotes: [])
        XCTAssertEqual(long.items.count, 11)
        XCTAssertNil(long.items.last?.submenu)
        XCTAssertTrue(long.items.last?.title.contains("2") == true)
        XCTAssertEqual(long.items.first?.submenu?.items.count, 1, "with no remote there is only Delete")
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
        XCTAssertEqual(store.dialog?.confirmTitle, L("Pull and Push", "拉取并推送"))
        store.answerDialog(confirmed: true)
        try await wait("pushed") { store.toast != nil && project.activity == nil }
        XCTAssertTrue(FileManager.default.fileExists(atPath: project.url.appendingPathComponent("theirs.txt").path))
        XCTAssertEqual(store.toast, L("Pulled · Pushed main to origin/release", "已拉取 · 已把 main 推送到 origin/release"))
        XCTAssertEqual(try git(origin, "rev-parse", "release"), try git(project.url, "rev-parse", "HEAD"))
        XCTAssertEqual(try git(project.url, "rev-parse", "--abbrev-ref", "@{upstream}"), "origin/main")

        // Nothing of its own to push there: a plain pull, which only moves the branch forward.
        try commitElsewhere("more.txt", "More", on: "release")
        try git(project.url, "fetch", "-q")
        (store.toast, store.dialog) = (nil, nil)
        store.push("main", to: .init(remote: "origin", branch: "release"), in: project)
        try await wait("told again") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.choices.count, 0)
        XCTAssertEqual(store.dialog?.confirmTitle, L("Pull", "拉取"))
        store.answerDialog(confirmed: true)
        try await wait("pulled") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(store.toast, L("Pulled 1 commit from origin/release", "已从 origin/release 拉取 1 个提交"))
    }

    // MARK: Both sides have commits (#223)

    /// Theirs is on the remote's main and `mine` here; both are known here unless `fetched` is false.
    private func part(_ theirs: String, _ mine: String, in file: String = "mine.txt", fetched: Bool = true) async throws {
        try commitElsewhere("theirs.txt", theirs, on: "main")
        if fetched { try git(project.url, "fetch", "-q") }
        try commit(file, mine, in: project.url)
        try await read()
        (store.toast, store.dialog) = (nil, nil)
    }

    private func subjects(_ dir: URL, _ arguments: String...) throws -> [String] {
        try git(dir, ["log", "--format=%s", "--topo-order"] + arguments).split(separator: "\n").map(String.init)
    }

    private func answer(_ way: PullMode) {
        store.pickDialogChoice(way == .rebase ? 1 : 0)
        store.answerDialog(confirmed: true)
    }

    private func keepingPullWays() -> () -> Void {
        let settings = store.settings, before = settings.pullsOtherwise
        settings.pullsOtherwise = []
        return { settings.pullsOtherwise = before; settings.save() }
    }

    func testAPushOntoNewCommitsPullsTheWayPickedAndGoesOn() async throws {
        let restore = keepingPullWays()
        defer { restore() }
        try await part("Theirs", "Mine")
        store.push(in: project)
        try await wait("asked") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.items.map(\.title), ["Theirs"])
        XCTAssertEqual(store.dialog?.confirmTitle, L("Pull and Push", "拉取并推送"))
        XCTAssertEqual(store.dialog?.choices.map(\.title), [L("Merge", "合并"), L("Rebase", "变基")])
        XCTAssertEqual(store.dialog?.choice, 0, "git's own way")
        answer(.rebase)
        try await wait("pushed") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(store.toast, L("Pulled · Pushed 1 commit to origin/main", "已拉取 · 已推送 1 个提交到 origin/main"))
        XCTAssertEqual(try subjects(origin, "main"), ["Mine", "Theirs", "Start"])
        XCTAssertEqual(try git(origin, "rev-parse", "main"), try git(project.url, "rev-parse", "HEAD"))
        let isSet = await Git.configuredPull(into: "main", in: project.url) != nil
        XCTAssertEqual(store.settings.pullsOtherwise, [isSet ? "merge" : "none"])

        try await part("Theirs 2", "Mine 2")
        store.push(in: project)
        try await wait("asked again") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.choice, 1, "as the last time")
        answer(.merge)
        try await wait("pushed again") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(store.toast, L("Pulled · Pushed 2 commits to origin/main", "已拉取 · 已推送 2 个提交到 origin/main"))
        XCTAssertEqual(try git(origin, "rev-list", "--merges", "--count", "main"), "1")
        XCTAssertEqual(store.settings.pullsOtherwise, [])
    }

    /// Someone switched branches in a terminal while the question stood there.
    func testNothingIsPulledIntoAnotherBranchThanTheOneAskedAbout() async throws {
        let restore = keepingPullWays()
        defer { restore() }
        try await part("Theirs", "Mine")
        for target in [nil, Git.RemoteBranch(remote: "origin", branch: "main")] {
            if let target { store.push("main", to: target, in: project) } else { store.push(in: project) }
            try await wait("asked") { store.dialog?.choices.isEmpty == false }
            try git(project.url, "switch", "-q", "-C", "topic", "--track", "origin/release")
            try await read()
            let head = try git(project.url, "rev-parse", "HEAD")
            store.toast = nil
            answer(.rebase)
            XCTAssertEqual(store.toast, L("main is no longer checked out · nothing was pulled", "已经不在 main 分支上 · 没有拉取"))
            XCTAssertNil(project.activity)
            XCTAssertEqual(try git(project.url, "rev-parse", "HEAD"), head)
            try git(project.url, "switch", "-q", "main")
            try await read()
        }
    }

    func testAPullThatStopsAtConflictsPushesNothing() async throws {
        let restore = keepingPullWays()
        defer { restore() }
        try await part("Theirs", "Mine", in: "theirs.txt")
        let there = try git(origin, "rev-parse", "main")
        for way in [PullMode.merge, .rebase] {
            store.dialog = nil
            store.push(in: project)
            try await wait("asked") { store.dialog?.choices.isEmpty == false }
            answer(way)
            try await wait("stopped") { store.dialog != nil && project.activity == nil }
            XCTAssertEqual(store.dialog?.title, L("The pull stopped at conflicts", "拉取在冲突处停下了"))
            XCTAssertTrue(store.dialog?.message.contains(L("Nothing was pushed yet", "还没有推送")) == true)
            XCTAssertEqual(try git(origin, "rev-parse", "main"), there)
            try git(project.url, way == .merge ? "merge" : "rebase", "--abort")
            try await read()
        }
    }

    func testAPushTurnedAwayGoesOnAfterThePull() async throws {
        let restore = keepingPullWays()
        defer { restore() }
        // Not fetched: the push finds out.
        try await part("Theirs", "Mine", fetched: false)
        store.push(in: project)
        try await wait("asked to push") { store.dialog?.confirmTitle == L("Push", "推送") }
        store.answerDialog(confirmed: true)
        try await wait("turned away") { store.dialog?.choices.isEmpty == false && project.activity == nil }
        XCTAssertNotNil(store.dialog?.output)
        answer(.rebase)
        try await wait("pushed") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(try subjects(origin, "main"), ["Mine", "Theirs", "Start"])

        // To a new branch's name that someone took meanwhile, and which this one was to follow.
        try commit("mine.txt", "Mine 2", in: project.url)
        try git(folder.appendingPathComponent("other"), "push", "-q", "origin", "HEAD:refs/heads/topic")
        try commitElsewhere("else.txt", "Else", on: "topic")
        (store.toast, store.dialog) = (nil, nil)
        store.push("main", to: .init(remote: "origin", branch: "topic"), in: project)
        try await wait("asked about the branch") { store.dialog?.option != nil }
        store.toggleDialogOption()
        store.answerDialog(confirmed: true)
        try await wait("turned away again") { store.dialog?.choices.isEmpty == false && project.activity == nil }
        XCTAssertEqual(store.dialog?.choice, 1)
        store.answerDialog(confirmed: true)
        try await wait("pushed there") { store.toast?.contains("origin/topic") == true && project.activity == nil }
        XCTAssertEqual(try git(origin, "rev-parse", "topic"), try git(project.url, "rev-parse", "HEAD"))
        XCTAssertEqual(try git(project.url, "rev-parse", "--abbrev-ref", "@{upstream}"), "origin/topic")
    }

    func testLocalChangesInTheWayAreAskedAboutAndThePushGoesOn() async throws {
        let restore = keepingPullWays()
        defer { restore() }
        try await part("Theirs", "Mine")
        try Data("changed here\n".utf8).write(to: project.url.appendingPathComponent("a.txt"))
        try await read()
        store.push(in: project)
        try await wait("asked") { store.dialog?.choices.isEmpty == false }
        answer(.rebase)
        try await wait("in the way") { store.dialog?.output != nil && project.activity == nil }
        store.answerDialog(confirmed: true)
        try await wait("pushed") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(try subjects(origin, "main"), ["Mine", "Theirs", "Start"])
        XCTAssertEqual(try git(project.url, "diff", "--name-only"), "a.txt")
    }

    func testAPullAsksTheSameAndPushesNothing() async throws {
        let restore = keepingPullWays()
        defer { restore() }
        try await part("Theirs", "Mine")
        for fastForwardOnly in [false, true] {
            if fastForwardOnly {
                try git(project.url, "config", "pull.ff", "only")
            } else if await Git.configuredPull(into: "main", in: project.url) != nil {
                continue // The computer's own settings answer, as below.
            }
            store.dialog = nil
            store.pull(in: project)
            try await wait("asked") { store.dialog != nil && project.activity == nil }
            XCTAssertEqual(store.dialog?.choices.count, 2)
            XCTAssertEqual(store.dialog?.confirmTitle, L("Pull", "拉取"))
        }
        let there = try git(origin, "rev-parse", "main")
        answer(.merge)
        try await wait("pulled") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(store.toast, L("Pulled 1 commit from origin/main", "已从 origin/main 拉取 1 个提交"))
        XCTAssertEqual(try git(origin, "rev-parse", "main"), there)

        // Where git's settings say how, a pull does it without a question.
        try git(project.url, "config", "--unset", "pull.ff")
        try git(project.url, "config", "pull.rebase", "false")
        try await part("Theirs 2", "Mine 2")
        store.pull(in: project)
        try await wait("pulled again") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(store.toast, L("Pulled 1 commit from origin/main", "已从 origin/main 拉取 1 个提交"))
        XCTAssertNil(store.dialog)
    }

    func testGitsSettingsSayWhichWayUntilOneIsPicked() async throws {
        let restore = keepingPullWays()
        defer { restore() }
        let settings = store.settings
        func read() async -> PullMode? { await Git.configuredPull(into: "main", in: project.url) }
        try git(project.url, "config", "pull.rebase", "false")
        var configured = await read()
        XCTAssertEqual(configured, .merge)
        try git(project.url, "config", "branch.main.rebase", "merges")
        configured = await read()
        XCTAssertEqual(configured, .rebase, "the branch's own first")

        func ways() -> [PullMode] { [nil, .merge, .rebase].map { settings.pullWay(configured: $0) } }
        XCTAssertEqual(ways(), [.merge, .merge, .rebase])
        settings.keepPullWay(.rebase, configured: .merge)
        XCTAssertEqual(ways(), [.merge, .rebase, .rebase], "only where git's settings say the same")
        settings.keepPullWay(.rebase, configured: .rebase)
        settings.keepPullWay(.rebase, configured: .merge)
        XCTAssertEqual(settings.pullsOtherwise, ["merge"])
        settings.keepPullWay(.merge, configured: .merge)
        XCTAssertEqual(ways(), [.merge, .merge, .rebase])

        let defaults = ownDefaults(), kept = Settings(defaults: defaults)
        kept.keepPullWay(.rebase, configured: nil)
        XCTAssertEqual(Settings(defaults: defaults).pullsOtherwise, ["none"], "and after a restart")

        // "merges" keeps a merge of one's own, which a plain rebase would flatten.
        try git(project.url, "switch", "-q", "-c", "side")
        try commit("side.txt", "Side", in: project.url)
        try git(project.url, "switch", "-q", "main")
        try git(project.url, "merge", "-q", "--no-ff", "-m", "Merge side", "side")
        try await part("Theirs", "Mine")
        store.push(in: project)
        try await wait("asked") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.choice, 1)
        store.answerDialog(confirmed: true)
        try await wait("pushed") { store.toast != nil && project.activity == nil }
        XCTAssertEqual(try git(origin, "log", "--merges", "--format=%s", "main"), "Merge side")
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
