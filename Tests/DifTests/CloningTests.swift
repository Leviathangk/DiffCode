import XCTest
@testable import DifKit

/// Cloning a repository from its address (#196).
final class CloningTests: XCTestCase {
    private var root = URL(fileURLWithPath: "/")

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-clone-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: root) }

    // MARK: Addresses

    func testAnAddressIsReadAsItIsPasted() {
        let https = "https://github.com/owner/repo.git"
        for (typed, address) in [
            (" \(https)\n", https),
            ("git clone \(https)", https),
            ("git clone --depth 1 -b dev \"\(https)\" folder", https),
            ("git clone git@github.com:owner/repo.git", "git@github.com:owner/repo.git"),
            ("'git@github.com:owner/repo.git'", "git@github.com:owner/repo.git"),
            ("github.com/owner/repo", "https://github.com/owner/repo"),
            ("https://github.com/owner/repo/tree/main/src?tab=readme#top", "https://github.com/owner/repo"),
            ("https://www.github.com/owner/repo/", "https://www.github.com/owner/repo"),
            ("https://gitlab.com/group/sub/repo/-/tree/main", "https://gitlab.com/group/sub/repo"),
            ("https://git.example.com/a/b/c/d", "https://git.example.com/a/b/c/d"),
            ("https://github.com/owner", "https://github.com/owner"),
        ] { XCTAssertEqual(Cloning.address(typed), address, typed) }
    }

    func testWhatGitCanCloneFrom() {
        for address in ["https://github.com/owner/repo", "http://git.example.com/repo.git", "ssh://git@server:2222/srv/repo.git", "git://server/repo",
                        "file:///srv/repo.git", "git@github.com:owner/repo.git", "server:repo", "/srv/repo", "~/code/repo"] {
            XCTAssertNil(Cloning.problem(address), address)
        }
        // "ext::" runs a command, and a leading dash would be an option.
        for text in ["", "repo", "owner/repo", "https://github.com", "https://github.com/", "ftp://server/repo", "ext::sh -c true", "-u:repo", "git clone",
                     "a b:repo", "server:", "/"] {
            XCTAssertNotNil(Cloning.problem(text), text)
        }
    }

    func testTheFolderIsNamedAsGitNamesIt() {
        for (address, name) in [
            ("https://github.com/owner/repo.git", "repo"), ("https://github.com/owner/repo/", "repo"), ("git@github.com:owner/repo.git", "repo"),
            ("server:repo.git", "repo"), ("/srv/shop/.git", "shop"), ("/srv/shop.git/", "shop"), ("ssh://git@server:2222/a/b.c.git", "b.c"),
            ("/srv/shop.bundle", "shop"), ("https://github.com", ""), ("server:", ""), ("/", ""), ("server:..", ""),
        ] { XCTAssertEqual(Cloning.folderName(of: address), name, address) }
    }

    func testAddressesOfSitesThatOnlyStoreRepositories() {
        for address in ["git@github.com:owner/repo.git", "ssh://git@github.com/owner/repo.git", "ssh://git@ssh.github.com:443/owner/repo.git",
                        "https://git.example.com/repo.git", "git@gitee.com:owner/repo.git", "git clone git@gitlab.com:a/b.git", "GitHub.com:owner/repo"] {
            XCTAssertTrue(Cloning.isHosted(address), address)
        }
        for location in ["me@server:/srv/app", "ssh://me@server:2222/srv/app", "git@git.example.com:team/app.git", "me@pc:D:/code/app", ""] {
            XCTAssertFalse(Cloning.isHosted(location), location)
        }
        XCTAssertEqual(SSHLocation(parsing: "git@git.example.com:team/app")?.looksCloned, true)
        XCTAssertEqual(SSHLocation(parsing: "me@server:/srv/app.git")?.looksCloned, true)
        XCTAssertEqual(SSHLocation(parsing: "me@server:/srv/app")?.looksCloned, false)
        XCTAssertEqual(Cloning.site(of: "https://me@github.com:443/owner/repo"), "github.com")
        XCTAssertEqual(Cloning.site(of: "git@github.com:owner/repo.git"), "github.com")
    }

    // MARK: What git says

    func testHowFarItIs() {
        let at = { (text: String) in Cloning.progress(in: text) }
        XCTAssertEqual(at("Cloning into 'repo'...\nremote: Enumerating objects: 12, done.\nremote: Counting objects:  50% (6/12)\r"), .init(phase: .preparing))
        XCTAssertEqual(at("Receiving objects:  42% (5/12), 1.20 MiB | 500.00 KiB/s\r"), .init(phase: .receiving, percent: 42, amount: "1.20 MiB, 500.00 KiB/s"))
        XCTAssertEqual(at("Receiving objects:  42% (5/12)\rReceiving objects: 100% (12/12), 2.00 MiB | 1.00 MiB/s, done.\nResolving deltas:  10% (1/10)\r"),
                       .init(phase: .resolving, percent: 10))
        XCTAssertEqual(at("Receiving objects: 100% (12/12), 2.00 MiB | 1.00 MiB/s, done.\n"), .init(phase: .receiving, percent: 100, amount: "2.00 MiB, 1.00 MiB/s"))
        XCTAssertEqual(at("Updating files:  70% (7/10)\r"), .init(phase: .writing, percent: 70))
        XCTAssertEqual(at("Filtering content:  25% (1/4), 1.00 MiB | 2.00 MiB/s\r"), .init(phase: .large, percent: 25, amount: "1.00 MiB, 2.00 MiB/s"))
        XCTAssertNil(at("Cloning into 'repo'...\nwarning: redirecting to https://example.com/\n"))
        // Cut in the middle of a line.
        XCTAssertNil(at("ceiving objects:  42% (5"))
        XCTAssertNil(at("Receiving objects:  4"))
    }

    func testWhyItFailedIsWhatIsLeftWithoutTheProgress() {
        XCTAssertEqual(Cloning.message("Cloning into 'repo'...\nremote: Enumerating objects: 3, done.\nremote: Total 3 (delta 0), reused 0\nReceiving objects:  42% (5/12)\rfatal: early EOF\n"),
                       "fatal: early EOF")
        XCTAssertEqual(Cloning.message("Cloning into 'repo'...\nremote: Repository not found.\nfatal: repository 'x' not found\n"),
                       "remote: Repository not found.\nfatal: repository 'x' not found")
    }

    // MARK: Git at work

    /// A repository to clone: two files on `main`.
    private func source() async throws -> URL {
        let folder = root.appendingPathComponent("origin/shop")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for name in ["a.txt", "b.txt"] { try "one\n".write(to: folder.appendingPathComponent(name), atomically: true, encoding: .utf8) }
        for arguments in [["init", "-q", "-b", "main"], ["add", "."], ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "commit", "-qm", "First"]] {
            _ = try await Git.run(arguments, in: folder)
        }
        return folder
    }

    func testACloneArrivesWithTheFoldersOnTheWay() async throws {
        let source = try await source(), target = root.appendingPathComponent("new/deep/shop")
        XCTAssertEqual(Cloning.start(for: target).directory.path, root.path)
        XCTAssertEqual(Cloning.start(for: target).path, "new/deep/shop")
        let seen = Seen()
        try await Git.clone("file://" + source.path, into: target) { seen.add($0) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: target.appendingPathComponent("b.txt").path))
        XCTAssertTrue(seen.all.contains { $0.phase == .receiving && $0.percent == 100 }, "\(seen.all)")
    }

    func testAFailedCloneSaysWhyAndLeavesNoFolders() async throws {
        do {
            try await Git.clone("file://" + root.path + "/nowhere", into: root.appendingPathComponent("new/shop")) { _ in }
            XCTFail("there is nothing to clone")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("fatal:"), error.localizedDescription)
            XCTAssertFalse(error.localizedDescription.contains("Cloning into"), error.localizedDescription)
        }
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: root.path), [])
    }

    func testAStoppedCloneLeavesNothing() async throws {
        let server = try SilentServer(), files = FileManager.default
        let empty = root.appendingPathComponent("empty")
        try files.createDirectory(at: empty, withIntermediateDirectories: true)
        for target in [root.appendingPathComponent("new/shop"), empty] {
            let task = Task { try await Git.clone("http://127.0.0.1:\(server.port)/shop.git", into: target) { _ in } }
            for _ in 0..<500 where !files.fileExists(atPath: target.appendingPathComponent(".git").path) { try await Task.sleep(for: .milliseconds(20)) }
            XCTAssertTrue(files.fileExists(atPath: target.appendingPathComponent(".git").path), "it waits for the server")
            task.cancel()
            do {
                try await task.value
                XCTFail("stopped")
            } catch { XCTAssertTrue(error is CancellationError, "\(error)") }
        }
        XCTAssertEqual(try files.contentsOfDirectory(atPath: root.path), ["empty"], "that one was there before")
        XCTAssertEqual(try files.contentsOfDirectory(atPath: empty.path), [])
    }

    /// A program git started that outlives it holds its output: stopping ends that one too.
    func testStoppingGitEndsWhatItStarted() async throws {
        let folder = root
        let task = Task { try await Git.run(["-c", "alias.wait=!sleep 30 & sleep 30", "wait"], in: folder) }
        try await Task.sleep(for: .seconds(1))
        let stopped = Date()
        task.cancel()
        _ = try? await task.value
        XCTAssertLessThan(Date().timeIntervalSince(stopped), 5)
    }

    func testWhatGitLeftIsTakenAway() throws {
        let files = FileManager.default
        for (name, there) in [("made", false), ("was", true)] {
            let folder = root.appendingPathComponent(name)
            try files.createDirectory(at: folder.appendingPathComponent(".git/objects"), withIntermediateDirectories: true)
            try "half".write(to: folder.appendingPathComponent("a.txt"), atomically: true, encoding: .utf8)
            Cloning.cleanUp(folder, there: there)
        }
        XCTAssertEqual(try files.contentsOfDirectory(atPath: root.path), ["was"])
        XCTAssertEqual(try files.contentsOfDirectory(atPath: root.appendingPathComponent("was").path), [])
    }

    // MARK: In the window

    @MainActor private func makeStore() -> AppStore {
        let before = UserDefaults.standard.object(forKey: AppStore.cloneFolderKey)
        addTeardownBlock { UserDefaults.standard.set(before, forKey: AppStore.cloneFolderKey) }
        UserDefaults.standard.removeObject(forKey: AppStore.cloneFolderKey)
        // A window of one folder: the list the user has is not touched.
        return AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false))
    }

    @MainActor private func wait(for what: String, line: UInt = #line, _ isThere: () -> Bool) async throws {
        for _ in 0..<500 where !isThere() { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(isThere(), what, line: line)
    }

    /// The first repository opens; with one on screen already, that stays, and a button opens the new one.
    @MainActor func testTheRepositoryJoinsTheList() async throws {
        let source = try await source(), store = makeStore(), work = root.appendingPathComponent("work")
        try FileManager.default.createDirectory(at: work, withIntermediateDirectories: true)
        UserDefaults.standard.set(work.path, forKey: AppStore.cloneFolderKey)

        store.presentClone()
        let request = try XCTUnwrap(store.dialog)
        XCTAssertEqual(request.secondInput?.text, "")
        let place = try XCTUnwrap(request.secondInput?.follows)("git clone " + source.path)
        XCTAssertEqual(URL(fileURLWithPath: (place as NSString).expandingTildeInPath).path, work.path + "/shop")
        try XCTUnwrap(request.onAnswer)(.init(text: "git clone " + source.path, choice: 0, option: false, secondText: place))
        XCTAssertEqual(store.clones.map(\.name), ["shop"])
        XCTAssertNotNil(request.secondInput?.problem(place), "a second one cannot go there")
        try await wait(for: "the clone") { store.currentProject?.name == "shop" }
        XCTAssertTrue(store.clones.isEmpty)
        XCTAssertEqual(store.toast, L("Cloned \("shop")", "已克隆 \("shop")"))
        XCTAssertNotNil(request.secondInput?.problem(place), "the folder is not empty any more")

        let second = root.appendingPathComponent("elsewhere/shop-2")
        store.clone(source.path, into: second)
        try await wait(for: "the second") { store.projects.count == 2 && store.toastAction != nil }
        XCTAssertEqual(store.currentProject?.name, "shop", "nobody is taken away from their work")
        XCTAssertEqual(UserDefaults.standard.string(forKey: AppStore.cloneFolderKey), root.path + "/elsewhere", "where the next one goes")
        store.toastAction?.handler()
        XCTAssertEqual(store.currentProject?.name, "shop-2")
    }

    @MainActor func testAFailureOffersToTryAgainWithTheSameAnswers() async throws {
        let store = makeStore(), target = root.appendingPathComponent("shop")
        store.clone(root.path + "/nowhere", into: target)
        try await wait(for: "the reason") { store.dialog != nil }
        XCTAssertEqual(store.dialog?.title, L("Could not clone \("shop")", "无法克隆 \("shop")"))
        XCTAssertTrue(store.dialog?.output?.contains("fatal:") == true)
        XCTAssertTrue(store.clones.isEmpty)
        store.dialog?.onConfirm()
        XCTAssertEqual(store.dialog?.input?.text, root.path + "/nowhere")
        XCTAssertEqual(store.dialog?.secondInput?.text, (target.path as NSString).abbreviatingWithTildeInPath)
    }

    @MainActor func testStoppingAndClosingTheWindow() async throws {
        let server = try SilentServer(), store = makeStore(), target = root.appendingPathComponent("shop")
        let isThere = { FileManager.default.fileExists(atPath: target.path) }
        let address = "http://127.0.0.1:\(server.port)/shop.git"
        store.clone(address, into: target)
        try await wait(for: "git at work", isThere)
        XCTAssertEqual(store.cloneItems.map(\.title), ["shop"])
        store.clones[0].stop()
        XCTAssertEqual(store.clones[0].detail, L("Stopping…", "正在停止…"))
        try await wait(for: "the end") { store.clones.isEmpty }
        XCTAssertFalse(isThere())
        XCTAssertNil(store.dialog, "stopped is not failed")

        store.clone(address, into: target)
        try await wait(for: "git at work again", isThere)
        store.closeDown()
        XCTAssertFalse(isThere(), "gone before the window is")
    }

    @MainActor func testAStoringSitesAddressTypedForSSHIsOffered() throws {
        let store = makeStore()
        store.presentAddSSHProject()
        let request = try XCTUnwrap(store.dialog), address = "git@github.com:owner/repo.git"
        XCTAssertNil(request.input?.problem(address))
        XCTAssertNil(request.input?.problem("https://github.com/owner/repo"))
        XCTAssertNotNil(request.input?.problem("repo"))
        request.onSubmit(address)
        XCTAssertEqual(store.dialog?.title, L("Clone this repository instead?", "改为克隆这个仓库？"))
        XCTAssertTrue(store.dialog?.message.contains("github.com") == true)
        store.dialog?.onConfirm()
        XCTAssertEqual(store.dialog?.input?.text, address)
        XCTAssertEqual(store.dialog?.secondInput.map { ($0.text as NSString).lastPathComponent }, "repo")
    }
}

private final class Seen: @unchecked Sendable {
    private let lock = NSLock()
    private var list: [Cloning.Progress] = []
    func add(_ progress: Cloning.Progress) { lock.withLock { list.append(progress) } }
    var all: [Cloning.Progress] { lock.withLock { list } }
}

/// Takes connections and never says a word: git waits for it until it is stopped.
private final class SilentServer {
    private let socket: Int32
    let port: UInt16

    init() throws {
        socket = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let socket = socket
        let bound = withUnsafeMutablePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(socket, $0, size) == 0 && listen(socket, 8) == 0 && getsockname(socket, $0, &size) == 0 }
        }
        guard bound else { throw POSIXError(.EADDRNOTAVAIL) }
        port = UInt16(bigEndian: address.sin_port)
    }

    deinit { close(socket) }
}
