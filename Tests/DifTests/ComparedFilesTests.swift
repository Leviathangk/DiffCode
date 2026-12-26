import XCTest
@testable import DifKit

/// Compare Files with a server's file on a side (#197). A local shell stands in for ssh, as in `SSHTests`.
@MainActor
final class ComparedFilesTests: XCTestCase {
    private var folder: URL!
    private var suite = ""
    private var window: NSWindow?
    private static var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))?

    override func setUp() async throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { target, _ in
            // Refuses the login while its file is there.
            target.host.hasPrefix("closed-") ? ("/bin/sh", ["-c", "if [ -e '\(NSTemporaryDirectory())\(target.host)' ]; then echo 'me@host: Permission denied (publickey).' >&2; exit 255; fi; exec /bin/sh"])
                : ("/bin/sh", ["-c", "exec /bin/sh"])
        }
        suite = "dif-compared-\(UUID().uuidString)"
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        if let saved = Self.savedLauncher { SSH.launcher = saved }
        window = nil
        try? FileManager.default.removeItem(at: folder)
        UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite)
        UserDefaults.standard.removeObject(forKey: AppStore.comparedFilesKey)
    }

    private func write(_ name: String, _ text: String) throws -> URL {
        let url = folder.appendingPathComponent(name)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
        return url
    }

    private func there(_ url: URL, _ host: String = "stand-in-1") -> URL { .ssh(SSHTarget(user: "me", host: host), path: url.path) }

    private func open() throws -> (AppStore, CodeCanvasView) {
        let store = AppStore(comparesTexts: true)
        store.viewer.settings = Settings(defaults: try XCTUnwrap(UserDefaults(suiteName: suite)))
        store.bootstrap()
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 1000, height: 500))
        let window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = container
        self.window = window
        store.viewer.attach(container)
        return (store, container.canvas)
    }

    private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<800 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("timed out", file: file, line: line)
    }

    private func texts(_ store: AppStore) -> [String] {
        [store.viewer.document?.left, store.viewer.document?.right].map { $0?.lines.joined(separator: "\n") ?? "" }
    }

    func testASideIsAPathOrAServersFile() {
        func parsed(_ text: String) -> String? { ComparedFiles.parse(text)?.absoluteString }
        XCTAssertEqual(parsed(" /work/a b.yml "), "file:///work/a%20b.yml")
        XCTAssertEqual(parsed("\"/work/app.yml\""), "file:///work/app.yml")
        XCTAssertEqual(ComparedFiles.parse("~/app.yml")?.path, NSHomeDirectory() + "/app.yml")
        XCTAssertEqual(parsed("file:///work/app.yml"), "file:///work/app.yml")
        XCTAssertEqual(parsed("me@web1:/etc/nginx/nginx.conf"), "ssh://me@web1/etc/nginx/nginx.conf")
        XCTAssertEqual(parsed("ssh://me@web1:2222/etc/hosts"), "ssh://me@web1:2222/etc/hosts")
        XCTAssertEqual(parsed("me@pc:d:\\conf\\app.ini"), "ssh://me@pc/D:/conf/app.ini")
        XCTAssertEqual(parsed("web1:~/app.yml"), parsed("web1:app.yml"))
        for text in ["", "app.yml", "./app.yml", "https://example.com/a.yml", "ftp://web1/a", "me@web1"] { XCTAssertNil(parsed(text), text) }
        // Shown as it is typed.
        for text in ["me@web1:/etc/hosts", "web1:~/conf/app.yml", "me@pc:D:/conf/app.ini", "ssh://me@web1:2222/etc/hosts", "ssh://web1:2222/~/app.yml", "~/app.yml", "/etc/hosts"] {
            XCTAssertEqual(ComparedFiles.parse(text).map(ComparedFiles.label), text)
            XCTAssertEqual(ComparedFiles.parse(text), ComparedFiles.parse(text).map(ComparedFiles.label).flatMap(ComparedFiles.parse), text)
        }
    }

    func testAServersNameAloneTakesTheOthersPath() {
        func pair(_ left: String, _ right: String) -> [String]? { ComparedFiles.pair(left, right)?.map(ComparedFiles.label) }
        XCTAssertEqual(pair("web1:/etc/hosts", "me@web2:"), ["web1:/etc/hosts", "me@web2:/etc/hosts"])
        XCTAssertEqual(pair("web2:", "web1:~/app.yml"), ["web2:~/app.yml", "web1:~/app.yml"])
        XCTAssertNil(pair("web1:", "web2:"))
        XCTAssertNil(pair("/etc/hosts", "web2:"), "the paths of two kinds of computer are seldom the same")
        XCTAssertNil(pair("/etc/hosts", "app.yml"))
    }

    func testWhatIsWrongWithASideIsSaid() throws {
        let file = try write("app.yml", "a: 1\n")
        XCTAssertNil(ComparedFiles.problem(file.path))
        XCTAssertNil(ComparedFiles.problem("web1:/etc/hosts"), "only the server knows")
        for text in ["app.yml", folder.path, file.path + ".gone"] { XCTAssertNotNil(ComparedFiles.problem(text), text) }
    }

    /// Two files opened at once in Finder are compared, as `diffcode a b` does; anything else opens as it did.
    func testTwoFilesOpenedAtOnceInFinderAreCompared() throws {
        let first = try write("app 2.yml", "a: 1\n"), second = try write("app 10.yml", "a: 2\n"), third = try write("dev/app.yml", "a: 3\n")
        let link = folder.appendingPathComponent("link.yml"), inner = third.deletingLastPathComponent()
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: third)
        func compared(_ urls: URL...) -> [URL]? { ComparedFiles.openedTogether(urls) }
        XCTAssertEqual(compared(first, second), [first, second])
        XCTAssertEqual(compared(second, first), [first, second], "by name, as Finder lists them, whichever was picked first")
        XCTAssertEqual(compared(link, first), [first, link])
        XCTAssertNil(compared(first), "one opens in the main window")
        XCTAssertNil(compared(first, second, third))
        XCTAssertNil(compared(first, inner), "a folder joins the list")
        XCTAssertNil(compared(folder, inner))
        XCTAssertNil(compared(first, folder.appendingPathComponent("gone.yml")))
        XCTAssertNil(compared(first, there(second)))
    }

    func testFilesOnTwoComputersAreToldApartByTheComputer() {
        func titles(_ left: String, _ right: String) -> [String?] { TextComparison.titles([ComparedFiles.parse(left), ComparedFiles.parse(right)]) }
        XCTAssertEqual(titles("web1:/etc/hosts", "me@web2:/etc/hosts"), ["web1:/etc/hosts", "me@web2:/etc/hosts"])
        XCTAssertEqual(titles("/work/hosts", "web1:/etc/hosts"), ["hosts", "web1:/etc/hosts"])
        XCTAssertEqual(titles("web1:/srv/a/app.yml", "web1:/srv/b/app.yml"), ["a/app.yml", "b/app.yml"], "on one computer as on this Mac")
        XCTAssertEqual(TextComparison.titles([nil, ComparedFiles.parse("web1:/etc/hosts")]), [nil, "web1:/etc/hosts"])
    }

    /// A server's file beside one of this Mac: shown from the first difference, read again once it was written there.
    func testAServersFileIsReadAndReadAgain() async throws {
        let here = try write("here/it's app.yml", "a: 1\nb: 2\n"), file = try write("there/it's app.yml", "a: 1\r\nb: 3\r\n")
        let (store, _) = try open()
        store.compareFiles(here, there(file))
        XCTAssertEqual(store.viewer.container?.canvas.placeholder?.contains("me@stand-in-1"), true, "says what it waits for")
        try await waitUntil { store.viewer.focusedHunk == 0 }
        XCTAssertEqual(texts(store), ["a: 1\nb: 2\n", "a: 1\nb: 3\n"])
        XCTAssertEqual(store.viewer.container?.canvas.placeholder?.contains("stand-in"), false)
        XCTAssertEqual(store.viewer.textTitles, ["it's app.yml · LF", "me@stand-in-1:\(file.path) · CRLF"])
        XCTAssertNil(store.dialog)
        // Not written: nothing is read, and nothing compared again.
        let revision = store.viewer.diffRevision
        store.readWrittenTexts()
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(store.viewer.diffRevision, revision)
        // The same size, in the same second.
        _ = try write("there/it's app.yml", "a: 1\r\nb: 4\r\n")
        store.readWrittenTexts()
        try await waitUntil { texts(store)[1] == "a: 1\nb: 4\n" }
        // Gone there, the last text of it stays.
        try FileManager.default.removeItem(at: file)
        store.readWrittenTexts()
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(texts(store)[1], "a: 1\nb: 4\n")
        XCTAssertNil(store.dialog)
    }

    func testWhyAServersFileCannotBeReadIsSaid() async throws {
        func reason(_ url: URL) async -> String? {
            if case .failure(let refusal) = await TextComparison.fetch(url) { return refusal.reason }
            return nil
        }
        let shut = try write("shut/deep/app.yml", "a\n"), big = try write("big.txt", String(repeating: "a", count: TextEditing.maxEditableBytes + 1))
        let binary = folder.appendingPathComponent("app.bin"), empty = try write("empty.txt", "")
        try Data([0, 1, 2, 0]).write(to: binary)
        let closed = folder.appendingPathComponent("shut")
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: closed.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: closed.path) }
        var said: [String?] = []
        for url in [folder.appendingPathComponent("gone.txt"), folder!, shut, big, binary, URL(fileURLWithPath: "/dev/null")] { said.append(await reason(there(url))) }
        XCTAssertFalse(said.contains(nil), "\(said)")
        XCTAssertEqual(Set(said).count, 6, "each its own words: \(said)")
        XCTAssertTrue(said[2]?.contains(L("No permission", "没有权限")) == true, "not that there is no such file")
        guard case .success(let read) = await TextComparison.fetch(there(empty)) else { return XCTFail("an empty file is one") }
        // Read again only once it was written.
        let unchanged = await TextComparison.fetchIfWritten(there(empty), since: read.state)
        XCTAssertNil(unchanged)
        try Data("now\n".utf8).write(to: empty)
        let written = await TextComparison.fetchIfWritten(there(empty), since: read.state)
        XCTAssertEqual(written?.text, "now\n")
    }

    /// A server that lets nobody in: said in a dialog, whose button asks it again.
    func testAServerThatCouldNotBeReachedIsAskedAgain() async throws {
        let host = "closed-\(UUID().uuidString.lowercased())", lock = URL(fileURLWithPath: NSTemporaryDirectory() + host)
        try Data().write(to: lock)
        defer { try? FileManager.default.removeItem(at: lock) }
        let here = try write("here.yml", "a: 1\n"), file = try write("there.yml", "a: 2\n")
        let (store, _) = try open()
        store.compareFiles(here, there(file, host))
        try await waitUntil { store.dialog != nil }
        XCTAssertTrue(store.dialog?.title.contains("me@\(host):\(file.path)") == true)
        XCTAssertTrue(store.dialog?.message.contains("Permission denied") == true)
        XCTAssertTrue(store.dialog?.alternateTitle?.contains("ssh") == true, "how to try it in a terminal")
        XCTAssertEqual(texts(store), ["a: 1\n", ""], "the other side is there")
        try FileManager.default.removeItem(at: lock)
        store.answerDialog(confirmed: true)
        try await waitUntil { store.viewer.focusedHunk == 0 }
        XCTAssertEqual(texts(store), ["a: 1\n", "a: 2\n"])
        XCTAssertNil(store.dialog)
    }

    /// File ▸ Compare Files…: what was typed goes to the window; two servers' files are proposed the next time.
    func testTheDialogTakesPathsAndServers() async throws {
        let old = try write("old.yml", "a: 1\n"), new = try write("new.yml", "a: 2\n")
        let (store, _) = try open()
        store.presentFileComparison()
        XCTAssertEqual([store.dialog?.input?.text, store.dialog?.secondInput?.text], ["", ""])
        store.answerDialog(confirmed: true, text: ComparedFiles.label(there(old)), secondText: "stand-in-2:")
        try await waitUntil { store.viewer.comparesFiles }
        XCTAssertEqual(store.viewer.comparedURLs, [there(old), .ssh(SSHTarget(host: "stand-in-2"), path: old.path)])
        // In a window that compares two files: those, to change one of them.
        store.presentFileComparison()
        XCTAssertEqual([store.dialog?.input?.text, store.dialog?.secondInput?.text], ["me@stand-in-1:\(old.path)", "stand-in-2:\(old.path)"])
        store.answerDialog(confirmed: false)
        // Elsewhere: the last two.
        let main = AppStore()
        main.presentFileComparison()
        XCTAssertEqual(main.dialog?.input?.text, "me@stand-in-1:\(old.path)")
        // A server without a path has nothing to go by here: asked again, with what was typed.
        main.answerDialog(confirmed: true, text: old.path, secondText: "stand-in-2:")
        XCTAssertEqual(main.dialog?.input?.text, old.path)
        XCTAssertNotNil(main.toast)
        main.answerDialog(confirmed: false)
        // Two files of this Mac are not kept.
        let (another, _) = try open()
        another.presentFileComparison()
        another.answerDialog(confirmed: true, text: old.path, secondText: new.path)
        try await waitUntil { another.viewer.comparesFiles }
        XCTAssertNil(UserDefaults.standard.stringArray(forKey: AppStore.comparedFilesKey))
    }
}
