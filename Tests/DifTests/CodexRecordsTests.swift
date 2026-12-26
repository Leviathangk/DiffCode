import XCTest
@testable import DifKit

/// Which of Codex's turns changed a file, by the records it keeps (#206).
final class CodexRecordsTests: XCTestCase {
    private var dir: URL!
    private var home: URL { dir.appendingPathComponent("codex") }
    private var shop: URL { dir.appendingPathComponent("shop") }

    override func setUpWithError() throws {
        dir = URL(fileURLWithPath: FileManager.default.temporaryDirectory.appendingPathComponent("codex-\(UUID().uuidString)").resolvingSymlinksInPath().path)
        try FileManager.default.createDirectory(at: shop.appendingPathComponent(".git"), withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: dir) }

    // MARK: Records as Codex writes them

    private static func line(_ type: String, _ payload: [String: Any], at second: Int) -> String {
        let stamp = Date(timeIntervalSince1970: 1_800_000_000 + Double(second)).formatted(Date.ISO8601FormatStyle(includingFractionalSeconds: true))
        func json(_ value: Any) -> String {
            String(decoding: try! JSONSerialization.data(withJSONObject: value, options: [.withoutEscapingSlashes, .fragmentsAllowed]), as: UTF8.self)
        }
        // The kind comes first, as in Codex's own, whatever order a dictionary has.
        let kind = payload["type"].map { "\"type\":\(json($0))," } ?? ""
        let rest = payload.filter { $0.key != "type" && $0.key != "item" }
        let item = payload["item"].map { value -> String in
            let item = value as! [String: Any]
            return ",\"item\":{\"type\":\(json(item["type"]!))," + String(json(item.filter { $0.key != "type" }).dropFirst())
        } ?? ""
        return "{\"timestamp\":\"\(stamp)\",\"type\":\"\(type)\",\"payload\":{\(kind)" + String(json(rest).dropFirst().dropLast()) + item + "}}"
    }

    /// Writes a session. `lines` are what follows its first line.
    @discardableResult
    private func session(_ id: String, in folder: String, repository: String? = nil, of root: String? = nil, day: Int = 1, _ lines: [String]) throws -> URL {
        let file = home.appendingPathComponent("sessions/2027/01/0\(day)/rollout-2027-01-0\(day)T10-00-00-\(id).jsonl")
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        // The folder comes before the instructions, the repository after them; they may quote anything.
        var first = "{\"timestamp\":\"2027-01-01T10:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{\"session_id\":\"\(root ?? id)\",\"id\":\"\(id)\",\"cwd\":\"\(folder)\","
        first += "\"base_instructions\":{\"text\":\"write \\\"cwd\\\":\\\"/elsewhere\\\" and \\\"repository_url\\\":\\\"x\\\"\"}"
        if let repository { first += ",\"git\":{\"branch\":\"main\",\"repository_url\":\"\(repository)\"}" }
        try Data(([first + "}}"] + lines).joined(separator: "\n").utf8).write(to: file)
        return file
    }

    private func asked(_ text: String, _ turn: String, at second: Int) -> [String] {
        [Self.line("event_msg", ["type": "task_started", "turn_id": turn], at: second),
         Self.line("event_msg", ["type": "item_completed", "turn_id": turn, "item": ["type": "UserMessage", "id": "m", "content": [["type": "text", "text": text]]]], at: second)]
    }

    private func changed(_ file: String, _ change: [String: Any], _ turn: String, at second: Int, status: String = "completed", id: String? = nil) -> String {
        Self.line("event_msg", ["type": "item_completed", "turn_id": turn, "completed_at_ms": (1_800_000_000 + second) * 1000,
                                "item": ["type": "FileChange", "id": id ?? "c\(second)", "status": status, "changes": [file: change]]], at: second)
    }

    private func update(_ old: String, _ new: String, at line: Int = 1) -> [String: Any] {
        ["type": "update", "unified_diff": "@@ -\(line) +\(line) @@\n-\(old)\n+\(new)\n", "move_path": NSNull()]
    }

    /// As the window looks for them, with nothing known yet.
    private func turns(_ path: String = "src/a.txt", remotes: [String] = [], in sessions: CodexSessions = CodexSessions()) async -> [CodexRecords.Turn] {
        let last = Last()
        await sessions.look(for: CodexRecords.Place(root: shop, path: path, remotes: remotes), in: home) { last.report($0) }
        XCTAssertEqual(last.progress?.done, last.progress?.total)
        XCTAssertEqual(last.progress?.isNearlyAll, true)
        return last.progress?.turns ?? []
    }

    private func titles(_ path: String = "src/a.txt", remotes: [String] = [], in sessions: CodexSessions = CodexSessions()) async -> [String] {
        await turns(path, remotes: remotes, in: sessions).map(\.title)
    }

    /// What was reported, from whichever thread.
    private final class Last: @unchecked Sendable {
        private let lock = NSLock()
        private var reports: [CodexSessions.Progress] = []
        func report(_ progress: CodexSessions.Progress) { lock.withLock { reports.append(progress) } }
        var progress: CodexSessions.Progress? { lock.withLock { reports.last } }
        var all: [CodexSessions.Progress] { lock.withLock { reports } }
    }

    // MARK: Turns

    func testTheTurnsThatChangedAFile() async throws {
        let file = shop.path + "/src/a.txt", other = shop.path + "/src/aa.txt"
        try session("s1", in: shop.path,
                    asked("Make it blue\nand quick", "t1", at: 0) + [changed(file, update("red", "blue"), "t1", at: 5), changed(file, update("slow", "quick", at: 9), "t1", at: 6)]
                        + asked("Look at the tests", "t2", at: 10) + [changed(other, update("x", "y"), "t2", at: 11)]
                        + asked("Back to red", "t3", at: 20)
                        + [changed(file, update("no", "yes"), "t3", at: 21, status: "failed"), changed(file, update("blue", "red"), "t3", at: 22)])
        let found = await turns()
        XCTAssertEqual(found.map(\.title), ["Back to red", "Make it blue"])
        XCTAssertEqual(found.map(\.id), ["t3", "t1"])
        XCTAssertEqual(found[1].prompt, "Make it blue\nand quick")
        XCTAssertEqual(found[1].comparison.left.lines, ["red", "⋯", "slow"])
        XCTAssertEqual(found[1].comparison.right.numbers, [1, 0, 9])
        XCTAssertEqual(found[0].comparison.additions, 1, "what failed changed nothing")
        XCTAssertEqual(found[1].date, Date(timeIntervalSince1970: 1_800_000_006))
        XCTAssertNil(found[0].folder)
        let others = await titles("src/aa.txt"), none = await titles("a.txt")
        XCTAssertEqual(others, ["Look at the tests"])
        XCTAssertEqual(none, [], "another file of that name")
    }

    func testAFileWrittenAndTakenAway() async throws {
        let file = shop.path + "/src/a.txt"
        try session("s1", in: shop.path, asked("Write it", "t1", at: 0) + [changed(file, ["type": "add", "content": "one\ntwo\n"], "t1", at: 1), changed(file, update("two", "2", at: 2), "t1", at: 2)]
                        + asked("Away with it", "t2", at: 10) + [changed(file, ["type": "delete", "content": "one\n2\n"], "t2", at: 11)])
        let found = await turns()
        XCTAssertEqual(found.map(\.isNew), [false, true])
        XCTAssertEqual(found.map(\.isGone), [true, false])
        XCTAssertEqual(found[1].comparison.right.lines, ["one", "2"])
        XCTAssertEqual(found[0].comparison.deletions, 2)
    }

    func testAScriptInBetweenLeavesTwoParts() async throws {
        let file = shop.path + "/src/a.txt"
        try session("s1", in: shop.path, asked("Do it", "t1", at: 0)
                        + [changed(file, update("a", "b"), "t1", at: 1), changed(file, update("c", "d"), "t1", at: 2)])
        let found = await turns()
        XCTAssertEqual(found.map(\.comparison.left.lines), [["a", "⋯", "c"]])
    }

    /// Codex goes on by itself in a turn of its own once a helper is done, and helpers have turns of theirs.
    func testWhatCameOfATurnIsShownWithIt() async throws {
        let file = shop.path + "/src/a.txt"
        let goesOn = Self.line("event_msg", ["type": "task_started", "turn_id": "t2", "root_turn_id": "t1"], at: 30)
        try session("main", in: shop.path, asked("Have it done", "t1", at: 0) + [goesOn, changed(file, update("b", "c"), "t2", at: 31)]
                        + [Self.line("event_msg", ["type": "task_started", "turn_id": "t9"], at: 40), changed(file, update("c", "d"), "t9", at: 41)])
        try session("helper", in: shop.path, of: "main", day: 2,
                    [Self.line("event_msg", ["type": "task_started", "turn_id": "h1", "root_turn_id": "t1"], at: 10), changed(file, update("a", "b"), "h1", at: 11)])
        let found = await turns()
        XCTAssertEqual(found.map(\.title), ["Have it done"], "nothing asked for in between: it is all of one turn")
        XCTAssertEqual(found.first?.comparison.left.lines, ["a"])
        XCTAssertEqual(found.first?.comparison.right.lines, ["d"])
    }

    func testOlderRecords() async throws {
        let file = shop.path + "/src/a.txt"
        func asked(_ text: String, _ turn: String, at second: Int) -> [String] {
            [Self.line("turn_context", ["turn_id": turn, "cwd": shop.path], at: second), Self.line("event_msg", ["type": "user_message", "message": text], at: second)]
        }
        func changed(_ old: String, _ new: String, success: Bool = true, at second: Int) -> String {
            Self.line("event_msg", ["type": "patch_apply_end", "call_id": "c\(second)", "success": success, "changes": [file: update(old, new)]], at: second)
        }
        let context = "# Context from my IDE setup:\n\n## Active file: src/a.txt\n\n## My request for Codex:\nMake it blue\n"
        try session("s1", in: shop.path, asked(context, "t1", at: 0) + [changed("red", "blue", at: 1), changed("no", "yes", success: false, at: 2)] + asked("And back", "t2", at: 10) + [changed("blue", "red", at: 11)])
        let found = await turns()
        XCTAssertEqual(found.map(\.prompt), ["And back", "Make it blue"])
        XCTAssertEqual(found[1].date, Date(timeIntervalSince1970: 1_800_000_001), "when the line was written")
        XCTAssertEqual(found[1].comparison.additions, 1)
    }

    func testMessagesAreReadAsTheyWereWritten() async throws {
        let file = shop.path + "/src/a.txt"
        func message(_ content: [[String: Any]], _ turn: String, at second: Int) -> String {
            Self.line("event_msg", ["type": "item_completed", "turn_id": turn, "item": ["type": "UserMessage", "id": "m\(second)", "content": content]], at: second)
        }
        try session("s1", in: shop.path, [
            message([["type": "text", "text": "\n  First\n"], ["type": "local_image", "path": "/x.png"], ["type": "text", "text": "second"]], "t1", at: 0),
            message([["type": "text", "text": "one more thing"]], "t1", at: 1), changed(file, update("a", "b"), "t1", at: 2),
            message([["type": "local_image", "path": "/x.png"]], "t2", at: 3), changed(file, update("b", "c"), "t2", at: 4),
        ])
        let found = await turns()
        XCTAssertEqual(found.map(\.prompt), [L("[Image]", "[图片]"), "First\n\nsecond\n\none more thing"])
        // Nothing tells what was asked for: the change is there all the same.
        try session("s2", in: shop.path, day: 3, [changed(file, update("c", "d"), "t5", at: 50)])
        let latest = await turns().first
        XCTAssertEqual(latest?.prompt, "")
        XCTAssertEqual(latest?.title, "")
    }

    func testDamagedLinesArePassedOver() async throws {
        let file = shop.path + "/src/a.txt", good = changed(file, update("a", "b"), "t1", at: 2)
        try session("s1", in: shop.path, asked("Do it", "t1", at: 0) + [String(good.dropLast(9)), "", "[]", "null", good.replacingOccurrences(of: "\"update\"", with: "\"renamed\""), good, String(good.prefix(80))])
        let found = await turns()
        XCTAssertEqual(found.map(\.comparison.additions), [1])
        try Data("no record".utf8).write(to: home.appendingPathComponent("sessions/2027/01/01/rollout-x.jsonl"))
        try Data().write(to: home.appendingPathComponent("sessions/2027/01/01/rollout-y.jsonl"))
        let still = await titles()
        XCTAssertEqual(still, ["Do it"])
    }

    // MARK: Other copies of the repository

    func testWorkInAnotherCopyCounts() async throws {
        let address = "git@github.com:me/shop.git", remotes = ["https://github.com/Me/shop"]
        let copy = dir.appendingPathComponent("work/shop-7"), stranger = dir.appendingPathComponent("other")
        try FileManager.default.createDirectory(at: stranger.appendingPathComponent(".git"), withIntermediateDirectories: true)
        // Started in a copy that is gone by now.
        try session("s1", in: copy.path, repository: address, asked("In a copy", "t1", at: 0) + [changed(copy.path + "/src/a.txt", update("a", "b"), "t1", at: 1), changed(copy.path + "/README.md", update("a", "b"), "t1", at: 2)])
        // Another repository, with a file of the same name.
        try session("s2", in: stranger.path, repository: "git@github.com:me/other.git", day: 2, asked("Elsewhere", "t2", at: 10) + [changed(stranger.path + "/src/a.txt", update("a", "b"), "t2", at: 11)])
        let found = await turns(remotes: remotes)
        XCTAssertEqual(found.map(\.title), ["In a copy"])
        XCTAssertEqual(found.first?.folder, copy.path)
        let readme = await titles("README.md", remotes: remotes), untold = await titles()
        XCTAssertEqual(readme, ["In a copy"], "the session was started there")
        XCTAssertEqual(untold, [], "nothing says it is a copy")

        // From a session here: a linked work tree, one that is gone, and another repository.
        let linked = dir.appendingPathComponent("linked"), gone = dir.appendingPathComponent("gone")
        try FileManager.default.createDirectory(at: linked, withIntermediateDirectories: true)
        try Data("gitdir: \(shop.path)/.git/worktrees/linked\n".utf8).write(to: linked.appendingPathComponent(".git"))
        for (index, folder) in [linked, gone, stranger].enumerated() {
            try session("w\(index)", in: shop.path, day: 3 + index, asked(folder.lastPathComponent, "w\(index)", at: 100 + index * 10)
                            + [changed(folder.path + "/src/a.txt", update("a", "b"), "w\(index)", at: 101 + index * 10), changed(folder.path + "/README.md", update("a", "b"), "w\(index)", at: 102 + index * 10)])
        }
        let copies = await titles(), readmes = await titles("README.md")
        XCTAssertEqual(copies, ["gone", "linked"])
        XCTAssertEqual(readmes, ["linked"], "a file of that name is in every repository")
    }

    func testWhichRepositoryASessionWasAbout() throws {
        func concerns(_ folder: String, _ repository: String? = nil, remotes: [String] = []) -> Bool {
            CodexRecords.Place(root: shop, path: "a", remotes: remotes).concerns(CodexRecords.Session(file: dir, folder: folder, repository: repository, conversation: "x"))
        }
        XCTAssertTrue(concerns(shop.path))
        XCTAssertTrue(concerns(shop.path + "/src"))
        XCTAssertTrue(concerns(dir.path), "started in the folder it is in")
        XCTAssertFalse(concerns(shop.path + "-2"))
        XCTAssertFalse(concerns("/"))
        XCTAssertFalse(concerns("/elsewhere", "git@github.com:me/shop.git"))
        XCTAssertTrue(concerns("/elsewhere", "git@github.com:me/shop.git", remotes: ["https://github.com/me/shop"]))
        let inHome = CodexRecords.Place(root: URL(fileURLWithPath: NSHomeDirectory() + "/shop"), path: "a", remotes: [])
        XCTAssertFalse(inHome.concerns(.init(file: dir, folder: NSHomeDirectory(), repository: nil, conversation: "x")))
        XCTAssertFalse(inHome.concerns(.init(file: dir, folder: "/Users", repository: nil, conversation: "x")))
    }

    func testAddressesOfOneRepository() {
        for url in ["https://github.com/me/Shop.git", "https://user:secret@github.com/me/shop", "git@github.com:me/shop.git", "ssh://git@github.com:22/me/shop/", " github.com:me/shop\n"] {
            XCTAssertEqual(CodexRecords.address(url), "github.com/me/shop", url)
        }
        XCTAssertNotEqual(CodexRecords.address("https://gitlab.com/me/shop"), CodexRecords.address("https://github.com/me/shop"))
        XCTAssertEqual(CodexRecords.address("/srv/git/shop.git"), "srv/git/shop")
        XCTAssertEqual(CodexRecords.address(""), "")
    }

    func testNamesAreFoundAsTheRecordsWriteThem() async throws {
        let odd = "src/a \"b\" é 购物\\车.txt"
        try session("s1", in: shop.path, asked("Odd", "t1", at: 0) + [changed(shop.path + "/" + odd.decomposedStringWithCanonicalMapping, update("a", "b"), "t1", at: 1)])
        let precomposed = await titles(odd), decomposed = await titles(odd.decomposedStringWithCanonicalMapping)
        XCTAssertEqual(precomposed, ["Odd"])
        XCTAssertEqual(decomposed, ["Odd"])
    }

    // MARK: Sessions

    func testSessionsAreReadOnceAndFoundPacked() async throws {
        let file = try session("s1", in: shop.path, repository: "x", [])
        try session("s2", in: "/work\\\\shop", of: "s1", day: 2, [])
        let sessions = CodexSessions()
        let first = await sessions.all(in: home)
        XCTAssertEqual(first.map(\.folder), ["/work\\shop", shop.path], "the latest first")
        XCTAssertEqual(first.map(\.conversation), ["s1", "s1"])
        XCTAssertEqual(first.map(\.repository), [nil, "x"])
        // Packed since, and put away: known all the same, and found where it is now.
        let packed = home.appendingPathComponent("archived_sessions/" + file.lastPathComponent + ".zst")
        try FileManager.default.createDirectory(at: packed.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.removeItem(at: file)
        try Data("unread".utf8).write(to: packed)
        let again = await sessions.all(in: home)
        XCTAssertEqual(again.last?.folder, shop.path)
        XCTAssertEqual(again.last?.file.lastPathComponent, packed.lastPathComponent)
        let none = await CodexSessions().all(in: dir.appendingPathComponent("no codex here"))
        XCTAssertTrue(none.isEmpty)
    }

    func testRecordsOnAnotherDiskAreFound() async throws {
        try session("s1", in: shop.path, asked("Do it", "t1", at: 0) + [changed(shop.path + "/src/a.txt", update("a", "b"), "t1", at: 1)])
        let moved = dir.appendingPathComponent("moved"), sessions = home.appendingPathComponent("sessions")
        try FileManager.default.moveItem(at: sessions, to: moved)
        try FileManager.default.createSymbolicLink(at: sessions, withDestinationURL: moved)
        let found = await titles()
        XCTAssertEqual(found, ["Do it"])
        // Or the whole of Codex's folder.
        let real = dir.appendingPathComponent("real")
        try FileManager.default.moveItem(at: home, to: real)
        try FileManager.default.createSymbolicLink(at: home, withDestinationURL: real)
        let still = await titles()
        XCTAssertEqual(still, ["Do it"])
    }

    func testWhatASessionChangedIsReadOnce() async throws {
        let sessions = CodexSessions()
        let file = try session("s1", in: shop.path, asked("Do it", "t1", at: 0) + [changed(shop.path + "/src/a.txt", update("a", "b"), "t1", at: 1)])
        let first = await titles(in: sessions)
        XCTAssertEqual(first, ["Do it"])
        // As long as before, so taken for the same.
        try Data(String(contentsOf: file, encoding: .utf8).replacingOccurrences(of: "a.txt", with: "b.txt").utf8).write(to: file)
        let same = await titles("src/b.txt", in: sessions)
        XCTAssertEqual(same, [])
        // More is written while the session goes on.
        try Data((String(contentsOf: file, encoding: .utf8) + "\n" + asked("And that", "t2", at: 10).joined(separator: "\n") + "\n" + changed(shop.path + "/src/b.txt", update("b", "c"), "t2", at: 11)).utf8).write(to: file)
        let more = await titles("src/b.txt", in: sessions)
        XCTAssertEqual(more, ["And that", "Do it"])
    }

    func testASessionThatHasOnlyJustBegunIsReadLater() async throws {
        let sessions = CodexSessions(), place = CodexRecords.Place(root: shop, path: "", remotes: [])
        let file = try session("s1", in: shop.path, asked("Do it", "t1", at: 0) + [changed(shop.path + "/src/a.txt", update("a", "b"), "t1", at: 1)])
        let whole = try Data(contentsOf: file)
        try Data().write(to: file)
        let empty = await sessions.know([place], in: home), none = await sessions.all(in: home)
        XCTAssertEqual(empty, [false])
        XCTAssertEqual(none, [])
        try whole.write(to: file)
        let written = await sessions.know([place], in: home), found = await titles(in: sessions)
        XCTAssertEqual(written, [true])
        XCTAssertEqual(found, ["Do it"])
    }

    func testSessionsAboutTheRepositoryAreLookedThroughFirst() async throws {
        let file = shop.path + "/src/a.txt"
        try session("s1", in: shop.path, asked("Here", "t1", at: 0) + [changed(file, update("a", "b"), "t1", at: 1)])
        try session("s2", in: "/somewhere/else", day: 5, asked("From elsewhere", "t2", at: 10) + [changed(file, update("b", "c"), "t2", at: 11)])
        try session("s3", in: shop.path, day: 2, asked("Here too", "t3", at: 5) + [changed(file, update("b", "c"), "t3", at: 6)])
        for id in 0..<40 { try session("n\(id)", in: "/somewhere/else", day: 6, []) }
        let last = Last()
        await CodexSessions().look(for: .init(root: shop, path: "src/a.txt", remotes: []), in: home) { last.report($0) }
        XCTAssertEqual(last.progress?.turns.map(\.title), ["From elsewhere", "Here too", "Here"])
        // It is the oldest of all, and yet not the last to be found.
        let here = try XCTUnwrap(last.all.first { $0.turns.contains { $0.title == "Here" } })
        XCTAssertLessThan(here.done, 30)
        XCTAssertEqual(last.all.map(\.isNearlyAll), last.all.map { Set($0.turns.map(\.title)).isSuperset(of: ["Here", "Here too"]) })
        XCTAssertEqual(last.all.first?.isNearlyAll, false, "each is told of as it is found")
        XCTAssertTrue(last.all.allSatisfy { $0.total == 43 })
    }

    /// One begun from another has what came before in it once more.
    func testWhatTwoSessionsTellCountsOnce() async throws {
        let file = shop.path + "/src/a.txt"
        let first = asked("Make it blue", "t1", at: 0) + [changed(file, update("red", "blue"), "t1", at: 1)]
        try session("s1", in: shop.path, first)
        try session("s2", in: shop.path, of: "s1", day: 2, first + asked("And back", "t2", at: 10) + [changed(file, update("blue", "red"), "t2", at: 11)])
        let found = await turns()
        XCTAssertEqual(found.map(\.prompt), ["And back", "Make it blue"])
        XCTAssertEqual(found.map(\.comparison.additions), [1, 1])
    }

    func testNothingIsReportedOnceItIsStopped() async throws {
        try session("s1", in: shop.path, asked("Do it", "t1", at: 0) + [changed(shop.path + "/src/a.txt", update("a", "b"), "t1", at: 1)])
        let last = Last(), sessions = CodexSessions(), place = CodexRecords.Place(root: shop, path: "src/a.txt", remotes: []), home = home
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            await sessions.look(for: place, in: home) { last.report($0) }
        }
        await task.value
        XCTAssertNil(last.progress)
        // And nothing half read is remembered.
        let found = await titles(in: sessions)
        XCTAssertEqual(found, ["Do it"])
    }

    /// The sessions are read by several threads, while another window or a project just added asks as well: what is remembered is
    /// one thread's at a time. Written by two at once it took DiffCode down.
    func testTheyAreReadWhileOthersAsk() async throws {
        for number in 0..<150 {
            try session("s\(number)", in: number % 3 == 0 ? shop.path : "/elsewhere", asked("Turn \(number)", "t\(number)", at: number))
        }
        let place = CodexRecords.Place(root: shop, path: "", remotes: []), home = home
        for _ in 0..<12 {
            let sessions = CodexSessions()
            await withTaskGroup(of: Int.self) { group in
                for asker in 0..<8 {
                    group.addTask { asker % 2 == 0 ? await sessions.all(in: home).count : await sessions.know([place, place], in: home) == [true, true] ? 150 : 0 }
                }
                for await count in group { XCTAssertEqual(count, 150) }
            }
        }
    }

    func testWhetherCodexWasUsedHere() async throws {
        let other = CodexRecords.Place(root: dir.appendingPathComponent("other"), path: "", remotes: [])
        let place = CodexRecords.Place(root: shop, path: "", remotes: [])
        XCTAssertFalse(CodexRecords.exist(in: home))
        let before = await CodexSessions().know([place], in: home)
        XCTAssertEqual(before, [false])
        try session("s1", in: shop.path + "/src", [])
        XCTAssertTrue(CodexRecords.exist(in: home))
        let sessions = CodexSessions(), both = await sessions.know([other, place], in: home)
        XCTAssertEqual(both, [false, true])
        try session("s2", in: dir.path + "/other", day: 2, [])
        let after = await sessions.know([other, place], in: home)
        XCTAssertEqual(after, [true, true])
    }
}
