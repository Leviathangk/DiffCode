import XCTest
@testable import DifKit

/// Find Action's search. In a Chinese interface commands go by their English names too: people know git's words.
@MainActor
final class FindActionTests: XCTestCase {
    private var folder: URL!
    private var store: AppStore!
    private var scripts: [ProjectScript] = []

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("FindActionTests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let project = Project(url: folder)
        store.projects = [project]
        store.selectedProjectID = project.id
        scripts = store.settings.globalScripts
        store.settings.globalScripts = [ProjectScript(name: "dev", command: "npm run dev")]
    }

    override func tearDown() async throws {
        store.settings.globalScripts = scripts
        store = nil
        try? FileManager.default.removeItem(at: folder)
    }

    /// A name on screen, and the English one shown beside it where it was found by that.
    private struct Found: Equatable, CustomStringConvertible {
        var title: String
        var english = ""
        var description: String { english.isEmpty ? title : "\(title) [\(english)]" }
    }

    /// What Find Action lists for what was typed.
    private func found(_ typed: String, chinese: Bool = true) -> [Found] {
        Localization.speaking(chinese: chinese) {
            store.quickOpen.prepare(scope: .actions)
            store.quickOpen.query = typed
            store.quickOpen.update()
            return store.quickOpen.items.compactMap { item in
                guard case .action(let command, let english) = item else { return nil }
                return Found(title: command.title, english: english ?? "")
            }
        }
    }

    private func titles(chinese: Bool) -> [String] {
        Localization.speaking(chinese: chinese) { store.offeredCommands.map(\.title) }
    }

    func testCommandsAreFoundByTheirEnglishNamesInAChineseInterface() {
        XCTAssertEqual(found("Push"), [Found(title: "推送…", english: "Push…"), Found(title: "提交并推送…", english: "Commit and Push…")])
        XCTAssertEqual(found("fetch").first, Found(title: "获取远程更新", english: "Fetch"))
        XCTAssertEqual(found("start feature"), [Found(title: "Git Flow：开始功能…", english: "Git Flow: Start Feature…")])
        XCTAssertEqual(found("run script"), [Found(title: "运行脚本：dev", english: "Run Script: dev")])
    }

    /// The first is the one ↩ runs: "push" is not to commit first, nor "tag" to turn the staging area on.
    func testTheNameThatBeginsWithItComesFirstThenAWordThatDoes() {
        XCTAssertEqual(found("push", chinese: false).map(\.title), ["Push…", "Commit and Push…"])
        let tag = found("tag")
        XCTAssertEqual(tag.first, Found(title: "新建标签 (Tag)…"), "what is on screen needs no English name beside it")
        XCTAssertTrue(tag.dropFirst().contains(Found(title: "使用暂存区（开 / 关）", english: "Use the Staging Area (On/Off)")), "\(tag)")
        XCTAssertEqual(found("tag", chinese: false).first, Found(title: "New Tag…"))

        XCTAssertEqual(AppCommand.place(of: "tag", in: "Tag…"), 0)
        XCTAssertEqual(AppCommand.place(of: "tag", in: "Staging a Tag"), 1, "the best of its places")
        XCTAssertEqual(AppCommand.place(of: "tag", in: "Staging"), 2)
        XCTAssertEqual(AppCommand.place(of: "tag", in: "标签Tag"), 1)
        XCTAssertEqual(AppCommand.place(of: "推送", in: "提交并推送…"), 1, "Chinese sets no words apart")
        XCTAssertNil(AppCommand.place(of: "tag", in: "Push…"))
    }

    func testTypedInChineseOnlyWhatIsOnScreenCounts() {
        XCTAssertEqual(found("推送"), [Found(title: "推送…"), Found(title: "提交并推送…")])
        let terminals = titles(chinese: true).filter { $0.contains("终端") }
        XCTAssertEqual(found("终端"), (terminals.filter { $0.hasPrefix("终端") } + terminals.filter { !$0.hasPrefix("终端") }).map { Found(title: $0) },
                       "those alike as the menus have them")
        XCTAssertEqual(found("推送", chinese: false), [])
    }

    /// Each command, whatever its name is put together from.
    func testEveryCommandHasBothNames() {
        let shown = titles(chinese: true), english = titles(chinese: false)
        XCTAssertEqual(shown.count, english.count)
        for (title, name) in zip(shown, english) {
            XCTAssertNil(name.range(of: "\\p{Han}", options: .regularExpression), name)
            XCTAssertTrue(found(name).contains { $0.title == title }, "\(name): \(found(name))")
        }
        XCTAssertEqual(found("").map(\.title), shown, "all of them for nothing typed")
    }

    func testALanguageAskedForIsForWhatRunsThereOnly() async {
        let before = Localization.isChinese
        XCTAssertEqual(Localization.speaking(chinese: true) { L("Push", "推送") }, "推送")
        XCTAssertEqual(Localization.speaking(chinese: false) { L("Push", "推送") }, "Push")
        let elsewhere = Localization.speaking(chinese: !before) { Task.detached { Localization.isChinese } }
        let other = await elsewhere.value
        XCTAssertEqual(other, before)
        XCTAssertEqual(Localization.isChinese, before)
    }
}
