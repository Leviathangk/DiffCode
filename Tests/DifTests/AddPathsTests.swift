import XCTest
@testable import DifKit

/// Projects added from a list of folders, one to a line (#227).
final class AddPathsTests: XCTestCase {
    func testALineIsAFolder() {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let text = "\u{feff}  /code/shop app \r\n\r\n\"/code/shop app\"\n/code/tools\n/code/tools/\n~/work\nshop\nme@server:/srv/app\nshop\n\t\n"
        let lines = PathList.parse(text)
        XCTAssertEqual(lines.map { $0.url?.path }, ["/code/shop app", "/code/tools", home + "/work", nil, nil])
        XCTAssertEqual(lines.map(\.text), ["/code/shop app", "/code/tools", "~/work", "shop", "me@server:/srv/app"])
        XCTAssertTrue(PathList.parse(" \r\n\n").isEmpty)
    }

    /// A window of one folder, so that the list the user has is not touched, and repositories at `names` in it.
    @MainActor
    private func start(_ names: [String]) async throws -> (AppStore, URL) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-paths-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        for name in names { try await make(root.appendingPathComponent(name)) }
        return (AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false)), root)
    }

    private func make(_ folder: URL) async throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        _ = try await Git.run(["init", "-q"], in: folder)
    }

    @MainActor
    private func wait(_ what: String, _ done: () -> Bool) async throws {
        for _ in 0..<1000 where !done() { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(done(), what)
    }

    @MainActor
    func testAListIsAddedAndTheRestComesBackWithTheReasons() async throws {
        let (store, root) = try await start(["shop", "tools", "work/billing", "work/docs"])
        let at = { (name: String) in root.appendingPathComponent(name).path }
        try FileManager.default.createDirectory(atPath: at("notes"), withIntermediateDirectories: true)
        try "a".write(toFile: at("read me.txt"), atomically: true, encoding: .utf8)
        // git will not open it: that is no pointer to a repository.
        try FileManager.default.createDirectory(atPath: at("broken"), withIntermediateDirectories: true)
        try "nothing\n".write(toFile: at("broken/.git"), atomically: true, encoding: .utf8)

        store.presentAddPaths()
        store.answerDialog(confirmed: true, text: " \n\n")
        XCTAssertNotNil(store.dialog, "nothing named yet")
        let list = [at("tools"), at("broken"), at("notes"), at("work"), "shop", at("gone"), "\"\(at("shop"))\"", at("read me.txt"), at("tools")]
        store.answerDialog(confirmed: true, text: list.joined(separator: "\n"))
        XCTAssertNil(store.dialog)
        XCTAssertNotNil(store.toast, "it says that it is at work")
        try await wait("the rest") { store.dialog != nil }
        XCTAssertNil(store.toast)
        XCTAssertEqual(store.projects.map(\.name), ["tools", "billing", "docs", "shop"], "in the list's order")
        XCTAssertEqual(store.currentProject?.name, "tools")
        let dialog = try XCTUnwrap(store.dialog)
        XCTAssertEqual(dialog.input?.text, [at("gone"), at("read me.txt"), "shop", at("notes"), at("broken")].joined(separator: "\n"))
        XCTAssertTrue(dialog.output?.contains("gitfile") == true, dialog.output ?? "-")
        for part in ["4", L("(3)", "（3 个）"), L("(1)", "（1 个）")] { XCTAssertTrue(dialog.message.contains(part), dialog.message) }

        // Put right, it is added; one that is there already is not counted.
        try await make(root.appendingPathComponent("notes"))
        store.toast = nil
        store.answerDialog(confirmed: true, text: at("notes") + "\n" + at("shop"))
        try await wait("the last one") { store.toast == L("Added 1 repository", "已添加 1 个仓库") }
        XCTAssertEqual(store.projects.count, 5)
        XCTAssertNil(store.dialog)
        store.addListed(at("shop"))
        try await wait("no news") { store.toast == L("Already in the list", "已经在列表里了") }
        XCTAssertEqual(store.projects.count, 5)
    }

    @MainActor
    func testAQuestionOnScreenIsNotTakenAway() async throws {
        let (store, root) = try await start([])
        let gone = root.appendingPathComponent("gone").path
        store.addListed(gone)
        store.presentClone()
        try await wait("the news") { store.toastAction != nil }
        XCTAssertNotNil(store.dialog?.secondInput, "the one being answered")
        store.answerDialog(confirmed: false)
        store.toastAction?.handler()
        XCTAssertEqual(store.dialog?.input?.text, gone)
    }
}
