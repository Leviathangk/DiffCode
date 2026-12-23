import XCTest
@testable import DifKit

/// The AI command (#35): its prompts, what is kept of its answer, and how it is run.
final class AICommandTests: XCTestCase {
    func testTheMessagePromptFollowsTheRepositorysSubjectsOrTheAppsLanguage() {
        let styled = AICommand.messagePrompt(diff: "diff --git a/x b/x\n", recent: ["修复登录", " ", "Add search"], chinese: false)
        XCTAssertTrue(styled.contains("- 修复登录\n- Add search"))
        XCTAssertFalse(styled.contains("Write it in English"))
        XCTAssertTrue(styled.hasSuffix("The changes:\n\ndiff --git a/x b/x\n"))
        XCTAssertTrue(AICommand.messagePrompt(diff: "d", recent: [""], chinese: true).contains("Write it in Chinese."))
        XCTAssertTrue(AICommand.reviewPrompt(commit: "commit 1", chinese: false).hasSuffix("Reply in English.\n\ncommit 1"))
    }

    /// #123: the recent commits' style, Conventional Commits, or the user's own requirements.
    func testAMessageCanFollowConventionalCommitsOrTheUsersOwnRequirements() {
        let recent = ["修复登录", "Add search"]
        // Follow the recent commits: the prompt as it has always been.
        XCTAssertEqual(AICommand.messagePrompt(diff: "d\n", recent: recent, chinese: false), """
            Write a git commit message for the changes below.
            Reply with the commit message only: no introduction, no explanation, no code fences.
            Start with a summary line of at most 72 characters. If the change needs more explanation, add a blank line and a short body.
            Write it in the language and style of the repository's recent commit messages:
            - 修复登录
            - Add search

            The changes:

            d

            """)
        let conventional = AICommand.messagePrompt(diff: "d\n", recent: recent, chinese: false, format: .conventional)
        XCTAssertTrue(conventional.contains("\"type(scope): description\", at most 72 characters, with type one of feat, fix,"), conventional)
        // The recent commits give the language, not the format.
        XCTAssertTrue(conventional.contains("in the language of the repository's recent commit messages, but in the format above"))
        XCTAssertTrue(conventional.contains("- 修复登录\n- Add search\n\nThe changes:\n\nd\n"))
        XCTAssertFalse(conventional.contains("style of the repository"))
        XCTAssertTrue(AICommand.messagePrompt(diff: "d\n", recent: [], chinese: true, format: .conventional)
            .contains("Write the description and the body in Chinese."))
        let custom = AICommand.MessageFormat.custom(" 开头带任务号\nUse the past tense \n")
        let own = AICommand.messagePrompt(diff: "d\n", recent: recent, chinese: false, format: custom)
        XCTAssertTrue(own.contains("These requirements come before everything after them:\n开头带任务号\nUse the past tense\n\nWhere they say nothing else"), own)
        XCTAssertTrue(own.contains("- 修复登录"))
        XCTAssertTrue(AICommand.messagePrompt(diff: "d\n", recent: [], chinese: true, format: custom)
            .contains("Where they name no language, write it in Chinese."))
    }

    /// #54: a large diff can go only in part, and its size reads as more than the threshold.
    func testALargeDiffCanGoOnlyInPart() {
        let diff = String(repeating: "+line of the change\n", count: 3_000)
        let short = AICommand.messagePrompt(diff: diff, recent: [], chinese: false, limit: AICommand.askAbove)
        XCTAssertLessThan(short.utf8.count, AICommand.askAbove + 1_000)
        XCTAssertTrue(short.contains("more lines left out]"))
        XCTAssertTrue(AICommand.messagePrompt(diff: diff, recent: [], chinese: false).contains(diff))
        XCTAssertEqual(AICommand.kilobytes(30_001), "31 KB")
        XCTAssertEqual(AICommand.kilobytes(120_000), "120 KB")
    }

    func testALongDiffIsCutOnALineSayingHowMuchIsLeftOut() {
        let text = (1...10).map { "line \($0)" }.joined(separator: "\n") + "\n"
        XCTAssertEqual(AICommand.truncated(text, limit: 1000), text)
        let cut = AICommand.truncated(text, limit: 20)  // "line 1\nline 2\nline 3" is 20 bytes: back to the second break
        XCTAssertEqual(cut, "line 1\nline 2\n\n[… 9 more lines left out]\n")
        // A first line longer than the limit is cut inside it rather than dropped.
        XCTAssertTrue(AICommand.truncated(String(repeating: "x", count: 50), limit: 10).hasPrefix("xxxxxxxxxx\n[…"))
        // Never inside a character.
        let wide = AICommand.truncated(String(repeating: "提交", count: 20), limit: 10)
        XCTAssertFalse(wide.contains("\u{FFFD}"))
    }

    func testTheAnswerLosesFencesColoursAndAHeading() {
        XCTAssertEqual(AICommand.message(from: "\n```\nFix the parser\n\nIt dropped the last line.\n```\n"),
                       "Fix the parser\n\nIt dropped the last line.")
        XCTAssertEqual(AICommand.message(from: "```text\r\nAdd search\r\n```"), "Add search")
        XCTAssertEqual(AICommand.message(from: "\u{1B}[1mCommit message:\u{1B}[0m Add search"), "Add search")
        XCTAssertEqual(AICommand.message(from: "提交说明：修复登录"), "修复登录")
        XCTAssertNil(AICommand.message(from: " \n ```\n```\n"))
    }

    func testASingleProgramTakesTheShellsPlaceAndALineWithOperatorsRunsAsItIs() {
        XCTAssertEqual(AICommand.shellLine(" claude -p "), "exec claude -p")
        XCTAssertEqual(AICommand.shellLine("cat - | llm -m x"), "cat - | llm -m x")
        XCTAssertEqual(AICommand.shellLine("FOO=$HOME llm"), "FOO=$HOME llm")
        XCTAssertEqual(AICommand.reviewLine("llm # note", file: "/r/.git/DIFFCODE_REVIEW.md", then: ["/bin/zsh", "-l"]),
                       "trap : INT; {\nllm # note\n} < /r/.git/DIFFCODE_REVIEW.md; trap - INT; exec /bin/zsh -l")
        XCTAssertTrue(AICommand.reviewLine("llm", file: "/a b/x", then: ["/bin/zsh", "-l"]).contains("} < '/a b/x';"))
        XCTAssertEqual(AICommand.name(of: "/opt/homebrew/bin/codex exec -"), "codex")
    }

    func testKnownToolsAreFoundOnThePath() throws {
        let fm = FileManager.default
        let folder = fm.temporaryDirectory.appendingPathComponent("dif-ai-path-\(UUID().uuidString)")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: folder) }
        for (name, mode) in [("llm", 0o755), ("claude", 0o755), ("codex", 0o644), ("dsh", 0o755)] {
            let file = folder.appendingPathComponent(name)
            try Data("#!/bin/sh\n".utf8).write(to: file)
            try fm.setAttributes([.posixPermissions: mode], ofItemAtPath: file.path)
        }
        // In the order they are listed; a file that cannot run is not a tool.
        XCTAssertEqual(AICommand.installed(searching: "/nonexistent:" + folder.path), ["claude -p", "dsh headless -", "llm"])
    }

    func testTheCommandReadsThePromptAndItsFailureIsTold() async throws {
        let directory = FileManager.default.temporaryDirectory
        let echoed = try await AICommand.run("cat", input: Data("Add search\n".utf8), in: directory)
        XCTAssertEqual(echoed, "Add search\n")
        // A long prompt, read only after the command has printed something, does not deadlock.
        let long = String(repeating: "x", count: 300_000)
        let counted = try await AICommand.run("echo start; wc -c", input: Data(long.utf8), in: directory)
        XCTAssertEqual(counted.split(separator: "\n").last.map { $0.trimmingCharacters(in: .whitespaces) }, "300000")
        do {
            _ = try await AICommand.run("echo bad key >&2; exit 3", input: Data(), in: directory)
            XCTFail("should fail")
        } catch let failure as AICommand.Failure {
            XCTAssertTrue(failure.message.contains("3"))
            XCTAssertEqual(failure.output, "bad key")
        }
        do {
            _ = try await AICommand.run("dif-no-such-tool-xyz -p", input: Data(), in: directory)
            XCTFail("should fail")
        } catch let failure as AICommand.Failure {
            XCTAssertTrue(failure.message.contains("dif-no-such-tool-xyz"))
        }
    }

    /// What the commit box shows while a tool works (#169). The same cases as in `ai.rs`.
    func testTheNewestLineIsTheLastOneWithSomethingToRead() {
        func newest(_ pieces: Data...) -> String? {
            var finder = AICommand.NewestLine(), found: String?
            for piece in pieces { found = finder.after(piece) ?? found }
            return found
        }
        func line(_ text: String) -> String? { newest(Data(text.utf8)) }
        XCTAssertEqual(line("one\ntwo\n"), "two")
        XCTAssertEqual(line("one\r\ntwo\r\n\r\n"), "two")
        XCTAssertEqual(line("Reading 10%\rReading 60%"), "Reading 60%", "written over itself")
        XCTAssertEqual(line("model: small-1\n--------\n"), "model: small-1", "a rule says nothing")
        XCTAssertEqual(line("\u{1B}[1m**Reading the diff**\u{1B}[0m\n"), "Reading the diff")
        XCTAssertEqual(line("## 正在\t分析 ##"), "正在 分析")
        XCTAssertNil(line("\n --- \n"))
        XCTAssertNil(line(""))
        // In pieces: a line that goes on, a character and a colour cut in the middle.
        XCTAssertEqual(newest(Data("Look".utf8), Data("ing at it".utf8)), "Looking at it")
        let text = Data("分析改动".utf8)
        XCTAssertEqual(newest(text.prefix(4)), "分")
        XCTAssertEqual(newest(text.prefix(4), text.dropFirst(4)), "分析改动")
        XCTAssertEqual(newest(Data("done \u{1B}[3".utf8)), "done")
        XCTAssertEqual(newest(Data("done \u{1B}[3".utf8), Data("2mwell".utf8)), "done well")
        XCTAssertEqual(newest(Data("one\n".utf8), Data([0xFF, 0xFE, 0, 0x61, 0x0A])), "one", "no text")
        XCTAssertEqual(line(String(repeating: "x", count: 300_000))?.count, AICommand.NewestLine.shown)
    }

    func testACommandTellsWhatItDoesWhileItRuns() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-progress-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let progress = AICommand.Progress()
        let task = Task {
            try await AICommand.run("cat > /dev/null; echo Reading >&2; until [ -e go ]; do sleep 0.02; done; echo Done",
                                    input: Data("prompt".utf8), in: folder, progress: progress)
        }
        for _ in 0..<1000 where progress.line == nil { try await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertEqual(progress.line, "Reading")
        FileManager.default.createFile(atPath: folder.appendingPathComponent("go").path, contents: nil)
        let printed = try await task.value
        XCTAssertEqual(printed, "Done\n")
        XCTAssertEqual(progress.line, "Done")
    }

    func testStoppingTheCommandReturnsAtOnce() async throws {
        let started = Date()
        let task = Task { try await AICommand.run("sleep 20", input: Data(), in: FileManager.default.temporaryDirectory) }
        try await Task.sleep(nanoseconds: 300_000_000)
        task.cancel()
        do {
            _ = try await task.value
            XCTFail("should be cancelled")
        } catch is CancellationError {}
        XCTAssertLessThan(Date().timeIntervalSince(started), 5)
    }
}

/// What "Generate commit message" describes: exactly what Commit would put in.
final class PendingDiffTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default

    override func setUp() async throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-pending-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
    }

    private func write(_ path: String, _ text: String) throws {
        try Data(text.utf8).write(to: root.appendingPathComponent(path))
    }

    private func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    private func changes() async throws -> [String: FileChange] {
        Dictionary(uniqueKeysWithValues: try await Git.status(in: root).changes.map { ($0.path, $0) })
    }

    func testOnlyTheTickedFilesAndPickedLinesAreDescribedAndNothingIsStaged() async throws {
        try write("a.txt", "one\ntwo\nthree\n")
        try write("b.txt", "b\n")
        try git("add", "-A")
        try git("commit", "-q", "-m", "Initial import")
        try write("a.txt", "ONE\ntwo\nTHREE\n")
        try write("b.txt", "b changed\n")
        try write("new.txt", "brand new\n")
        let now = try await changes()
        let a = try XCTUnwrap(now["a.txt"]), new = try XCTUnwrap(now["new.txt"])

        let diff = try await WorkingTree.pendingDiff(
            whole: [new],
            partial: [WorkingTree.PartialFile(change: a, excluded: [ChangeLine(removed: true, line: 2, text: "three"),
                                                                    ChangeLine(removed: false, line: 2, text: "THREE")])],
            amend: false, in: root)
        XCTAssertTrue(diff.contains("+brand new"))
        XCTAssertTrue(diff.contains("+ONE"))
        XCTAssertFalse(diff.contains("THREE"), "a line left out")
        XCTAssertFalse(diff.contains("b changed"), "a file not ticked")
        XCTAssertTrue(diff.contains("2 files changed"), "the summary comes first")
        // Nothing was staged on the way.
        let staged = try await Git.runString(["diff", "--cached", "--name-only"], in: root)
        XCTAssertEqual(staged, "")
    }

    func testAnAmendDescribesTheWholeCommitAndAFirstCommitEverything() async throws {
        try write("a.txt", "a\n")
        let first = try await changes()
        let unborn = try await WorkingTree.pendingDiff(whole: Array(first.values), partial: [], amend: false, in: root)
        XCTAssertTrue(unborn.contains("+a"))
        try git("add", "-A")
        try git("commit", "-q", "-m", "Add a")
        try write("b.txt", "b\n")
        try git("add", "-A")
        try git("commit", "-q", "-m", "Add b")
        try write("c.txt", "c\n")
        let now = try await changes()
        let amended = try await WorkingTree.pendingDiff(whole: Array(now.values), partial: [], amend: true, in: root)
        XCTAssertTrue(amended.contains("+b") && amended.contains("+c"))
        XCTAssertFalse(amended.contains("+a"), "only what the amended commit brings")
        // Amending with nothing ticked: the last commit's own changes.
        let message = try await WorkingTree.pendingDiff(whole: [], partial: [], amend: true, in: root)
        XCTAssertTrue(message.contains("+b"))
        XCTAssertFalse(message.contains("+c"))
    }
}
