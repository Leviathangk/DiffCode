import XCTest
@testable import DifKit

/// Programs in a terminal out of sight that call for the user (#190). The same cases as in `terminal_calls.rs`.
final class TerminalCallsTests: XCTestCase {
    private func messages(_ pieces: String...) -> [String] {
        var reader = TerminalMessages()
        return pieces.flatMap { reader.read(Array($0.utf8)[...]) }
    }

    func testWhatProgramsSay() {
        XCTAssertEqual(messages("\u{1b}]777;notify;Pi (shop);Ready for input\u{7}"), ["Pi (shop): Ready for input"])
        XCTAssertEqual(messages("a\u{1b}]9;Claude is waiting; answer it\u{1b}\\b\u{1b}]9;再来\u{7}"), ["Claude is waiting; answer it", "再来"])
        XCTAssertEqual(messages("\u{1b}]777;notify;;Done\u{7}\u{1b}]777;notify;Done\u{7}"), ["Done", "Done"])
        XCTAssertEqual(messages("\u{1b}", "]9", ";Do", "ne\u{1b}", "\\"), ["Done"], "in pieces")
        XCTAssertEqual(messages("\u{1b}]9; one\ttwo\nthree \u{7}"), ["one two three"])
        let long = messages("\u{1b}]9;" + String(repeating: "很", count: 900) + "\u{7}\u{1b}]9;next\u{7}")
        XCTAssertEqual(long, [String(repeating: "很", count: 199) + "…", "next"])
    }

    func testWhatIsNoMessage() {
        // The progress pi reports, a folder, a title, a link, text for the clipboard, and commands that never end.
        XCTAssertEqual(messages("\u{1b}]9;4;3\u{7}\u{1b}]9;4;0\u{7}\u{1b}]9;9;C:\\\u{7}\u{1b}]9;12\u{7}\u{1b}]0;9;Done\u{7}\u{1b}]8;;https://example.com\u{1b}\\"), [])
        XCTAssertEqual(messages("\u{1b}]52;c;OTtEb25l\u{7}\u{1b}]99;i=1:d=0;Pi\u{1b}\\\u{1b}]777;precmd\u{7}\u{1b}]9;\u{7}\u{1b}]777;notify;;\u{7}"), [])
        XCTAssertEqual(messages("\u{1b}]9;cut\u{18}\u{7}\u{1b}]9;short\u{1b}[1mbold\u{7}"), [])
        XCTAssertEqual(messages("\u{1b}]9;cut\u{1b}]9;whole\u{7}"), ["whole"])
        XCTAssertEqual(messages("\u{1b}]9;120 tests passed\u{7}\u{1b}]9;404;gone\u{7}"), ["120 tests passed", "404;gone"])
    }

    /// Output from `start` to `end`, ten times a second.
    private func work(_ watch: inout CallWatch, _ start: TimeInterval, _ end: TimeInterval) {
        for tick in 0...Int(((end - start) * 10).rounded()) { watch.printed(at: start + Double(tick) / 10) }
    }

    func testAnAgentThatStopsIsToldOnce() {
        var watch = CallWatch()
        XCTAssertNil(watch.hasStopped(waits: true, at: 100), "nothing yet")
        work(&watch, 100, 130)
        XCTAssertNil(watch.hasStopped(waits: true, at: 133), "it may go on")
        XCTAssertEqual(try XCTUnwrap(watch.hasStopped(waits: true, at: 136)), 30, accuracy: 0.01)
        XCTAssertFalse(watch.isOpen)
        XCTAssertNil(watch.hasStopped(waits: true, at: 139))
        XCTAssertFalse(watch.called(), "that it waits is told")
        // It goes on by itself, and stops again.
        work(&watch, 200, 212)
        XCTAssertNotNil(watch.hasStopped(waits: true, at: 218))
        // Too short to be worth it, and a build that is silent for a while.
        work(&watch, 300, 309)
        XCTAssertNil(watch.hasStopped(waits: true, at: 315))
        work(&watch, 400, 430)
        XCTAssertNil(watch.hasStopped(waits: false, at: 436))
        XCTAssertNil(watch.hasStopped(waits: true, at: 440))
        // Over before it stopped: that is told as a command's end.
        work(&watch, 500, 530)
        watch.forget()
        XCTAssertNil(watch.hasStopped(waits: true, at: 540))
    }

    func testWhatTheUserSawIsNot() {
        var watch = CallWatch()
        work(&watch, 0, 30)
        watch.saw(at: 33)
        XCTAssertNil(watch.hasStopped(waits: true, at: 36), "it had stopped by then")
        work(&watch, 100, 120)
        watch.saw(at: 121)
        work(&watch, 121, 125)
        XCTAssertNotNil(watch.hasStopped(waits: true, at: 131), "it went on")
    }

    func testABellIsToldOnceUntilTheUserHasLooked() {
        var watch = CallWatch()
        XCTAssertTrue(watch.called(), "from the start")
        XCTAssertFalse(watch.called())
        watch.saw(at: 10)
        work(&watch, 11, 40)
        XCTAssertTrue(watch.called())
        watch.printed(at: 40.1)
        XCTAssertNil(watch.hasStopped(waits: true, at: 50), "one for the bell and the silence after it")
        XCTAssertFalse(watch.called(), "asked again a while later")
        work(&watch, 60, 75)
        XCTAssertTrue(watch.called(), "after more work")
    }

    @MainActor private func harness(_ body: @MainActor (AppStore, Project, Project, () -> [CommandNotifier.Note]) throws -> Void) rethrows {
        let folder = FileManager.default.temporaryDirectory
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let projects = ["shop", "blog"].map { Project(url: folder.appendingPathComponent($0)) }
        store.projects = projects
        let before = store.settings.notifyCommandEnd
        var notes: [CommandNotifier.Note] = []
        CommandNotifier.shared.deliver = { notes.append($0) }
        store.settings.notifyCommandEnd = true
        defer {
            store.settings.notifyCommandEnd = before
            CommandNotifier.shared.deliver = nil
            store.terminals.terminateAll()
        }
        try body(store, projects[0], projects[1]) { notes }
    }

    @MainActor func testTheNotesOfAnAgent() throws {
        try harness { store, shop, _, notes in
            let terminals = store.terminals
            let session = try XCTUnwrap(terminals.open(in: shop, takeFocus: false))
            (session.isBusy, session.processName) = (true, "node")
            @MainActor func turn(from start: TimeInterval) {
                for second in 0...130 { session.calls.printed(at: start + Double(second)) }
                for time in stride(from: start + 131, to: start + 145, by: 3) { terminals.readCommands(inFront: false, at: time) }
            }
            session.receive("\u{1b}]0;π - shop\u{7}")
            turn(from: 1000)
            XCTAssertEqual(notes().count, 0, "it takes no text: no agent")
            session.receive("\u{1b}[?2004h")
            XCTAssertTrue(session.takesText)
            turn(from: 2000)
            XCTAssertEqual(notes(), [.init(title: "shop", body: "π - shop worked for 2 min 10 s and is waiting for you", session: session.id, project: shop.id)])
            XCTAssertTrue(session.needsAttention)
            session.calls.saw(at: 3000)
            session.receive("\u{7}")
            session.receive("\u{1b}]777;notify;Pi;Ready for input\u{7}")
            XCTAssertEqual(notes().dropFirst().map(\.body), ["π - shop rang the bell"], "one of the two")
            session.calls.saw(at: 3100)
            session.receive("\u{1b}]777;notify;Pi;Ready for input\u{7}")
            XCTAssertEqual(notes().last?.body, "Pi: Ready for input")
            // Off, nothing is told, and nothing is waited for.
            session.calls.printed(at: 4000)
            XCTAssertTrue(session.isWatched)
            store.settings.notifyCommandEnd = false
            terminals.readCommands(inFront: false, at: 4001)
            XCTAssertFalse(session.isWatched)
            session.needsAttention = false
            session.receive("\u{1b}]9;Done\u{7}")
            XCTAssertEqual(notes().count, 3)
            XCTAssertTrue(session.needsAttention, "the tab is marked all the same")
        }
    }

    /// With DiffCode in front, only the terminal on screen is looked at.
    @MainActor func testInFrontTheTerminalOnScreenIsSeen() throws {
        try harness { store, shop, blog, notes in
            let terminals = store.terminals
            let mine = try XCTUnwrap(terminals.open(in: shop, takeFocus: false)), other = try XCTUnwrap(terminals.open(in: blog, takeFocus: false))
            store.select(shop)
            terminals.isVisible = true
            XCTAssertTrue(terminals.isInView(mine))
            XCTAssertFalse(terminals.isInView(other))
            for session in [mine, other] {
                (session.isBusy, session.processName) = (true, "agent")
                session.receive("\u{1b}[?2004h")
                for second in 0...20 { session.calls.printed(at: Double(second)) }
            }
            for time in stride(from: 21.0, to: 40, by: 3) { terminals.readCommands(inFront: true, at: time) }
            XCTAssertEqual(notes().map(\.session), [other.id])
            XCTAssertTrue(other.hasNote)
            store.select(blog)
            terminals.readCommands(inFront: true, at: 41)
            XCTAssertFalse(other.hasNote, "looked at")
            terminals.isVisible = false
            XCTAssertFalse(terminals.isInView(other))
            // A command's end goes by the same rule.
            for session in [mine, other] {
                session.calls.printed(at: 43)
                session.isBusy = false
            }
            for time in [44.0, 47, 50] { terminals.readCommands(inFront: true, at: time) }
            XCTAssertEqual(notes().dropFirst().map(\.body), ["agent finished after 23 s", "agent finished after 23 s"])
            XCTAssertFalse(mine.isWatched || other.isWatched, "a program that is over is not waited for")
        }
    }

    /// A real shell and a program that behaves as an agent does.
    @MainActor func testARealProgramIsFollowed() throws {
        try harness { store, shop, _, notes in
            let work = "printf '\\033[?2004h'; i=0; while [ $i -lt 15 ]; do printf .; sleep 0.1; i=$((i+1)); done; sleep 30"
            let line = ScriptCommand.localLine(command: "/bin/sh -c " + Shell.quote(work), shell: Shell.Launch(executable: "/bin/sh", arguments: [], login: false))
            let session = try XCTUnwrap(store.terminals.open(in: shop, start: TerminalStart(line: line, banner: "", name: "Agent"), takeFocus: false))
            session.startIfNeeded()
            let start = ProcessInfo.processInfo.systemUptime
            while !(session.isBusy && session.calls.isOpen), ProcessInfo.processInfo.systemUptime - start < 10 {
                RunLoop.main.run(until: Date().addingTimeInterval(0.05))
                session.pollForeground()
            }
            RunLoop.main.run(until: Date().addingTimeInterval(2))
            XCTAssertTrue(session.takesText)
            let now = ProcessInfo.processInfo.systemUptime
            XCTAssertNil(session.calls.hasStopped(waits: true, at: now), "not for long")
            XCTAssertNil(session.calls.hasStopped(waits: true, at: now + 6), "a second and a half of work")
            XCTAssertEqual(notes(), [])
        }
    }
}
