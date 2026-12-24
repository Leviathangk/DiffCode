import XCTest
@testable import DifKit

/// ✨ in several projects at the same time (#161): each commit box has a run of its own.
@MainActor
final class MessageGenerationTests: XCTestCase {
    private var folder: URL!
    private var store: AppStore!
    private var projects: [Project] = []
    private var command: String?
    private var saved: [String: Any]?

    /// Repositories "shop" and "blog", each with one file changed, and an AI command that says it has started, waits to
    /// be told to go on, and answers with the repository's name.
    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("MessageGenerationTests-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try """
            cat > /dev/null
            name=$(basename "$PWD")
            printf 'thinking\\n**Reading %s**\\n' "$name" >&2
            echo $$ > "../$name.started"
            for i in $(seq 400); do [ -e "../$name.go" ] && break; sleep 0.05; done
            [ -e "../$name.fails" ] && { echo "no answer for $name" >&2; exit 3; }
            echo "Message for $name"
            """.write(to: folder.appendingPathComponent("write.sh"), atomically: true, encoding: .utf8)
        // The shared settings are written to the test runner's defaults: put back as they were.
        saved = UserDefaults.standard.persistentDomain(forName: Settings.domain)
        store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        command = store.settings.aiCommand
        store.settings.aiCommand = "/bin/sh '\(folder.path)/write.sh'"
        projects = []
        for name in ["shop", "blog"] {
            let root = folder.appendingPathComponent(name)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            for arguments in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                              ["config", "commit.gpgsign", "false"]] { _ = try await Git.run(arguments, in: root) }
            try "one\n".write(to: root.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)
            _ = try await Git.run(["add", "-A"], in: root)
            _ = try await Git.run(["commit", "-q", "-m", "Start"], in: root)
            try "two\n".write(to: root.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)
            let project = Project(url: root)
            store.addInstalled(project)
            projects.append(project)
            store.select(project)
            try await waitUntil { project.hasLoaded && !project.isRefreshing && !project.includedChanges.isEmpty }
        }
    }

    override func tearDown() async throws {
        for name in ["shop", "blog"] { goOn(name) }
        projects.forEach { $0.stopWatching() }
        store.settings.aiCommand = command
        if let saved { UserDefaults.standard.setPersistentDomain(saved, forName: Settings.domain) }
        else { UserDefaults.standard.removePersistentDomain(forName: Settings.domain) }
        store = nil
        try? FileManager.default.removeItem(at: folder)
    }

    private func hasStarted(_ name: String) -> Bool {
        FileManager.default.fileExists(atPath: folder.appendingPathComponent("\(name).started").path)
    }

    private func goOn(_ name: String, failing: Bool = false) {
        if failing { FileManager.default.createFile(atPath: folder.appendingPathComponent("\(name).fails").path, contents: nil) }
        FileManager.default.createFile(atPath: folder.appendingPathComponent("\(name).go").path, contents: nil)
    }

    /// Whether the command for `name` still runs: it leaves its process number behind.
    private func isAlive(_ name: String) -> Bool {
        let text = (try? String(contentsOf: folder.appendingPathComponent("\(name).started"), encoding: .utf8)) ?? ""
        return Int32(text.trimmingCharacters(in: .whitespacesAndNewlines)).map { kill($0, 0) == 0 } ?? false
    }

    /// More changes than are sent without asking, in both projects.
    private func makeChangesLarge() async throws {
        for project in projects {
            let lines = (0..<2000).map { "line \($0) of \(project.name)\n" }.joined()
            try lines.write(to: project.url.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)
        }
    }

    private func isGenerating(_ project: Project) -> Bool { store.isGeneratingMessage(for: .project(project.id)) }

    func testEachProjectHasARunOfItsOwn() async throws {
        let shop = projects[0], blog = projects[1]
        store.select(shop)
        store.generateCommitMessage()
        try await waitUntil { hasStarted("shop") }
        store.select(blog)
        XCTAssertTrue(isGenerating(shop), "stopped by going to another project")
        XCTAssertFalse(isGenerating(blog))
        store.generateCommitMessage()
        try await waitUntil { hasStarted("blog") }
        XCTAssertTrue(isGenerating(shop), "stopped by ✨ in another project")
        XCTAssertTrue(isGenerating(blog))
        // Each says what it does, and for how long (#169).
        for (project, line) in [(shop, "Reading shop"), (blog, "Reading blog")] {
            // The line may come a moment after the command has said that it runs.
            try await waitUntil { store.messageGenerations[.project(project.id)]?.progress.line != nil }
            let running = try XCTUnwrap(store.messageGenerations[.project(project.id)])
            XCTAssertEqual(running.progress.line, line)
            let since = try XCTUnwrap(running.writingSince)
            XCTAssertEqual(running.status(at: since.addingTimeInterval(23.9)), L("sh is writing · 23 s", "sh 正在写 · 23 秒"))
        }

        // They end in any order, each in its own box.
        goOn("blog")
        try await waitUntil { !isGenerating(blog) }
        XCTAssertEqual([shop.commitMessage, blog.commitMessage], ["", "Message for blog"])
        XCTAssertEqual(store.toast, L("Commit message written by sh", "sh 写好了提交说明"))
        XCTAssertTrue(isGenerating(shop))
        goOn("shop")
        try await waitUntil { !isGenerating(shop) }
        XCTAssertEqual([shop.commitMessage, blog.commitMessage], ["Message for shop", "Message for blog"])
        XCTAssertEqual(store.toast, L("Commit message for shop written by sh", "sh 写好了 shop 的提交说明"), "the one not on screen is named")
    }

    /// Starts the AI in both projects, "blog" left on screen.
    private func startBoth() async throws {
        for project in projects {
            store.select(project)
            store.generateCommitMessage()
        }
        try await waitUntil { hasStarted("shop") && hasStarted("blog") }
    }

    func testASecondPressStopsThatProjectsRunAlone() async throws {
        let shop = projects[0], blog = projects[1]
        try await startBoth()
        store.generateCommitMessage()
        XCTAssertFalse(isGenerating(blog))
        XCTAssertTrue(isGenerating(shop))
        try await waitUntil { !isAlive("blog") }
        XCTAssertTrue(isAlive("shop"))
        // A project taken out of the list: nobody could stop its run any more.
        store.remove(shop)
        XCTAssertFalse(isGenerating(shop))
        try await waitUntil { !isAlive("shop") }
        XCTAssertEqual([shop.commitMessage, blog.commitMessage], ["", ""])
        XCTAssertNil(store.dialog)
    }

    /// A folder's window that closes ends what was being written for it, a failure still to be told among it.
    func testAClosingWindowStopsThemAll() async throws {
        try await startBoth()
        store.present(.keymap)
        goOn("shop", failing: true)
        try await waitUntil { !isAlive("shop") }
        XCTAssertTrue(isAlive("blog"))
        store.closeDown()
        XCTAssertTrue(store.messageGenerations.isEmpty)
        try await waitUntil { !isAlive("blog") }
        store.dismissPopup()
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertNil(store.dialog)
    }

    /// Both have more to send than goes without asking: each is asked about, one after the other, and an answer is for
    /// that one alone.
    func testQuestionsWaitForOneAnother() async throws {
        let shop = projects[0], blog = projects[1]
        try await makeChangesLarge()
        store.select(shop)
        store.generateCommitMessage()
        store.select(blog)
        store.generateCommitMessage()
        // A popup the user has open is not taken away either.
        store.present(.keymap)
        try await Task.sleep(nanoseconds: 700_000_000)
        XCTAssertEqual(store.popup, .keymap)
        store.dismissPopup()
        try await waitUntil { store.dialog != nil }
        let first = try XCTUnwrap(store.dialog?.title)
        try await Task.sleep(nanoseconds: 400_000_000)
        XCTAssertEqual(store.dialog?.title, first, "the other question took its place")
        XCTAssertTrue(isGenerating(shop) && isGenerating(blog))
        // Whichever came first: the one for the project that is not on screen says which it is.
        let shopAsks = first.contains("shop")
        XCTAssertFalse(first.contains("blog"), first)
        store.answerDialog(confirmed: false)
        XCTAssertNil(store.dialog)
        try await waitUntil { store.dialog != nil }
        XCTAssertEqual(store.dialog?.title.contains("shop"), !shopAsks)
        XCTAssertEqual([isGenerating(shop), isGenerating(blog)], [!shopAsks, shopAsks], "Cancel is for the one that asked")
        store.answerDialog(confirmed: true)
        let other = shopAsks ? "blog" : "shop"
        try await waitUntil { hasStarted(other) }
        goOn(other)
        try await waitUntil { !isGenerating(shop) && !isGenerating(blog) }
        XCTAssertEqual([shop.commitMessage, blog.commitMessage], shopAsks ? ["", "Message for blog"] : ["Message for shop", ""])
    }

    /// A failure says whose it is, waits until a question on screen is answered, and leaves the other run alone.
    func testAFailureIsNamedAndWaitsItsTurn() async throws {
        let shop = projects[0], blog = projects[1]
        try await startBoth()
        var answered = false
        var question = DialogRequest(style: .info, symbol: "sparkles", title: "Something else?", confirmTitle: "Yes")
        question.onCancel = { XCTFail("taken away") }
        question.onConfirm = { answered = true }
        store.ask(question)
        goOn("shop", failing: true)
        try await waitUntil { !isAlive("shop") }
        try await Task.sleep(nanoseconds: 400_000_000)
        XCTAssertEqual(store.dialog?.title, "Something else?")
        store.answerDialog(confirmed: true)
        XCTAssertTrue(answered)
        try await waitUntil { store.dialog != nil }
        XCTAssertFalse(isGenerating(shop))
        XCTAssertEqual(store.dialog?.title, L("sh could not write a commit message for shop", "sh 没能写出 shop 的提交说明"))
        XCTAssertEqual(store.dialog?.output, "thinking\n**Reading shop**\nno answer for shop")
        XCTAssertTrue(isGenerating(blog))
        store.answerDialog(confirmed: false)
        goOn("blog")
        try await waitUntil { !isGenerating(blog) }
        XCTAssertEqual([shop.commitMessage, blog.commitMessage], ["", "Message for blog"])
    }

    /// While the changes are read, and while the user is asked how much of them to send, nothing is being written yet.
    func testTheStatusSaysWhatIsGoingOn() async throws {
        let blog = projects[1]
        try await makeChangesLarge()
        store.select(blog)
        store.generateCommitMessage()
        let reading = L("Reading the changes…", "正在读取改动…")
        XCTAssertEqual(store.messageGenerations[.project(blog.id)]?.status(at: Date()), reading)
        try await waitUntil { store.dialog != nil }
        XCTAssertEqual(store.messageGenerations[.project(blog.id)]?.status(at: Date()), reading)
        store.answerDialog(confirmed: true)
        try await waitUntil { hasStarted("blog") }
        XCTAssertNotNil(store.messageGenerations[.project(blog.id)]?.writingSince)
        XCTAssertTrue(store.stopGeneratingMessage(for: .project(blog.id)))
        try await waitUntil { !isAlive("blog") }
        XCTAssertEqual([0, 59, 60, 65, 754].map(MessageGeneration.duration),
                       Localization.isChinese ? ["0 秒", "59 秒", "1 分 0 秒", "1 分 5 秒", "12 分 34 秒"] : ["0 s", "59 s", "1 min 0 s", "1 min 5 s", "12 min 34 s"])
    }

    private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<600 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTFail("timed out", file: file, line: line)
        throw CancellationError()
    }
}
