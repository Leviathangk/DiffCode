import XCTest
@testable import DifKit

/// A notification when a command that ran for a while finishes in the background (#134).
final class CommandNotifierTests: XCTestCase {
    /// Reads `readings` (the program in front, or nil for the shell; DiffCode in front) three seconds apart.
    private func watch(_ readings: [(String?, Bool)], every step: TimeInterval = 3) -> [CommandWatch.Finished] {
        var watch = CommandWatch()
        return readings.enumerated().compactMap { watch.read(running: $1.0, inFront: $1.1, at: 100 + Double($0) * step) }
    }

    func testACommandThatRanForAWhileIsToldOnce() {
        let build: [(String?, Bool)] = [(nil, true), ("make", true)] + Array(repeating: ("make", false), count: 4)
        XCTAssertEqual(watch(build + [(nil, false), (nil, false), (nil, false), (nil, false)]),
                       [.init(name: "make", startedAt: 103, seconds: 15)])
        XCTAssertEqual(watch(build), [], "still running")
        XCTAssertEqual(watch(build + [(nil, false)]), [], "the shell has only just come back")
        XCTAssertEqual(watch([(nil, false), ("make", false), ("make", false), ("make", false), (nil, false), (nil, false)]), [], "nine seconds")
        // Two commands, two notifications.
        XCTAssertEqual(watch(build + [(nil, false), (nil, false)] + build.dropFirst() + [(nil, false), (nil, false)]).map(\.seconds), [15, 15])
    }

    func testOneThatFinishedInFrontOfTheUserIsNot() {
        let build: [(String?, Bool)] = Array(repeating: ("make", false), count: 6)
        XCTAssertEqual(watch(build + [(nil, true), (nil, false), (nil, false)]), [], "seen, and then DiffCode went to the background")
        XCTAssertEqual(watch(build + [(nil, false), (nil, true), (nil, false)]), [], "the user is back")
        XCTAssertEqual(watch([(nil, false), (nil, false), (nil, true)]), [], "a shell at its prompt")
    }

    func testTheCommandsOfOneLineAreOne() {
        // `npm ci && npm run build`: the shell may be seen between the two.
        var watch = CommandWatch()
        XCTAssertNil(watch.read(running: "npm", inFront: false, at: 0))
        XCTAssertNil(watch.read(running: nil, inFront: false, at: 4))
        XCTAssertNil(watch.read(running: nil, inFront: false, at: 4.5), "too soon to tell")
        XCTAssertNil(watch.read(running: "node", inFront: false, at: 5))
        XCTAssertTrue(watch.isOpen)
        XCTAssertNil(watch.read(running: nil, inFront: false, at: 60))
        XCTAssertEqual(watch.read(running: nil, inFront: false, at: 63), .init(name: "node", startedAt: 0, seconds: 60), "it ran the longest")
        XCTAssertFalse(watch.isOpen)
    }

    func testATerminalThatEndsWithItsCommandTellsAtOnce() {
        var watch = CommandWatch()
        XCTAssertNil(watch.ended(inFront: false, at: 5), "nothing ran")
        _ = watch.read(running: "make", inFront: false, at: 10)
        var other = watch
        XCTAssertEqual(watch.ended(inFront: false, at: 40), .init(name: "make", startedAt: 10, seconds: 30))
        XCTAssertNil(watch.ended(inFront: false, at: 41))
        XCTAssertNil(other.ended(inFront: true, at: 40))
    }

    func testDurations() {
        XCTAssertEqual([12.4, 60, 133, 3600, 3725, 7320].map(CommandWatch.duration), ["12 s", "1 min", "2 min 13 s", "1 h", "1 h 2 min", "2 h 2 min"])
    }

    @MainActor func testTheSwitchIsOffAndIsKept() throws {
        let name = "notify-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let settings = Settings(defaults: defaults)
        XCTAssertFalse(settings.notifyCommandEnd)
        settings.notifyCommandEnd = true
        settings.save()
        XCTAssertTrue(Settings(defaults: defaults).notifyCommandEnd)
    }

    /// The terminals of a store, asked now and then as the timer does.
    @MainActor func testTheNoteNamesTheProjectAndTheScriptOrTheProgram() throws {
        let folder = FileManager.default.temporaryDirectory
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let shop = Project(url: folder.appendingPathComponent("shop"))
        shop.displayName = "Our shop"
        store.projects = [shop]
        let terminals = store.terminals, before = store.settings.notifyCommandEnd
        var notes: [CommandNotifier.Note] = []
        CommandNotifier.shared.deliver = { notes.append($0) }
        defer {
            store.settings.notifyCommandEnd = before
            CommandNotifier.shared.deliver = nil
            terminals.terminateAll()
        }
        let plain = try XCTUnwrap(terminals.open(in: shop, takeFocus: false))
        let script = try XCTUnwrap(terminals.open(in: shop, start: TerminalStart(line: "", banner: "", name: "Dev server"), takeFocus: false))
        let home = try XCTUnwrap(terminals.openHome(takeFocus: false))
        func run(_ session: TerminalSession, _ program: String, from start: TimeInterval, for seconds: TimeInterval) {
            (session.isBusy, session.processName) = (true, program)
            for time in stride(from: start, to: start + seconds, by: 3) { terminals.readCommands(inFront: false, at: time) }
            (session.isBusy, session.processName) = (false, "zsh")
            for time in [start + seconds, start + seconds + 3, start + seconds + 6] { terminals.readCommands(inFront: false, at: time) }
        }
        terminals.isVisible = false
        store.settings.notifyCommandEnd = false
        run(plain, "make", from: 0, for: 60)
        XCTAssertEqual(notes, [], "off, as it starts")
        XCTAssertNil(terminals.pollInterval(at: 0, inFront: true), "and nothing is asked while the panel is out of sight")

        store.settings.notifyCommandEnd = true
        run(plain, "make", from: 100, for: 60)
        // The first thing a script's tab runs is the script; what is typed there later goes by its program.
        run(script, "zsh", from: 1, for: 30)
        run(script, "npm", from: 300, for: 30)
        run(home, "brew", from: 400, for: 90)
        XCTAssertEqual(notes.map(\.title), ["Our shop", "Our shop", "Our shop", "Home"])
        XCTAssertEqual(notes.map(\.body), ["make finished after 1 min", "Dev server finished after 30 s", "npm finished after 30 s",
                                           "brew finished after 1 min 30 s"])
        XCTAssertEqual(notes.map(\.session), [plain.id, script.id, script.id, home.id])
        XCTAssertEqual(notes.map(\.project), [shop.id, shop.id, shop.id, nil])

        // Asked for less often out of sight, and in the background only while something runs.
        XCTAssertEqual(terminals.pollInterval(at: 1000, inFront: true), 3)
        XCTAssertNil(terminals.pollInterval(at: 1000, inFront: false))
        plain.isBusy = true
        terminals.readCommands(inFront: false, at: 1000)
        XCTAssertEqual(terminals.pollInterval(at: 1003, inFront: false), 3)
        // Turned off meanwhile, a command is forgotten.
        store.settings.notifyCommandEnd = false
        terminals.readCommands(inFront: false, at: 1030)
        XCTAssertFalse(plain.watch.isOpen)

        // A click shows the terminal; with that gone, its project.
        terminals.isVisible = false
        XCTAssertTrue(terminals.reveal(session: plain.id, project: shop.id))
        XCTAssertTrue(terminals.isVisible)
        XCTAssertEqual(terminals.selectedID, terminals.tab(of: plain)?.id)
        XCTAssertTrue(terminals.reveal(session: UUID(), project: shop.id))
        XCTAssertFalse(terminals.reveal(session: UUID(), project: UUID()))
    }

    /// A real shell and a real command: what the foreground is said to be.
    @MainActor func testARealCommandIsSeenToFinish() throws {
        let store = AppStore(single: SingleRepository(folder: FileManager.default.temporaryDirectory, roots: [], inRepository: false))
        let terminals = store.terminals, before = store.settings.notifyCommandEnd
        var notes: [CommandNotifier.Note] = []
        CommandNotifier.shared.deliver = { notes.append($0) }
        store.settings.notifyCommandEnd = true
        defer {
            store.settings.notifyCommandEnd = before
            CommandNotifier.shared.deliver = nil
            terminals.terminateAll()
        }
        let line = ScriptCommand.localLine(command: "/bin/sleep 1", shell: Shell.Launch(executable: "/bin/sh", arguments: [], login: false))
        let session = try XCTUnwrap(terminals.open(in: Project(url: FileManager.default.temporaryDirectory),
                                                   start: TerminalStart(line: line, banner: "", name: "Nap"), takeFocus: false))
        session.startIfNeeded()
        // The time passes ten times as fast for the watch.
        var time = 0.0, busy = 0
        while notes.isEmpty, time < 100 {
            RunLoop.main.run(until: Date().addingTimeInterval(0.1))
            time += 1.5
            session.pollForeground()
            busy += session.isBusy ? 1 : 0
            terminals.readCommands(inFront: false, at: time)
        }
        XCTAssertGreaterThan(busy, 4)
        XCTAssertEqual(notes.count, 1)
        XCTAssertFalse(session.hasEnded)
    }
}
