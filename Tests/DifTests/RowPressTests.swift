import SwiftUI
import XCTest
@testable import DifKit

/// A press on a row is a click though it slips, and a drag of the row's files only once it is held or goes farther. None begins here,
/// whatever comes: it would go on with the real mouse.
@MainActor
final class RowPressTests: XCTestCase {
    private struct File: Identifiable {
        var id: String
    }

    private final class Told {
        /// The events that reached the rows, each with how far from the press it was. SwiftUI takes a click of up to 4 points for one.
        var seen: [(type: NSEvent.EventType, way: CGFloat)] = []
        /// The files a drag would have begun with.
        var dragged: [String] = []
        /// The rows whose files were asked for, to be dragged.
        var asked: [String] = []
        /// The rows clicked, as SwiftUI sees it.
        var clicked: [String] = []

        var farthest: CGFloat { seen.map(\.way).max() ?? 0 }
    }

    private final class Window: NSWindow {
        var onEvent: ((NSEvent) -> Void)?

        override func sendEvent(_ event: NSEvent) {
            onEvent?(event)
            super.sendEvent(event)
        }
    }

    /// Clicks count in a window that is not in front.
    private struct TakesClicks: ViewModifier {
        func body(content: Content) -> some View {
            if #available(macOS 15.0, *) { content.allowsWindowActivationEvents(true) } else { content }
        }
    }

    func testWhatAPressIs() {
        XCTAssertEqual([0, 2.9].map { RowPress.held($0, for: 2) }, [.click, .click])
        XCTAssertEqual([3, 12, 60].map { RowPress.held($0, for: 0.14) }, [.slip, .slip, .slip])
        XCTAssertEqual([3, 5, 20, 20.1, 60].map { RowPress.held($0, for: 0.15) }, [.slip, .slip, .slip, .drag, .drag])
        XCTAssertEqual([3, 20].map { RowPress.held($0, for: 0.29) }, [.slip, .slip])
        XCTAssertEqual([3, 4.9, 5, 20].map { RowPress.held($0, for: 0.3) }, [.slip, .slip, .drag, .drag])
        XCTAssertEqual([0, 2.9, 3, 20, 20.1].map { RowPress.isSlip($0) }, [false, false, true, true, false])
    }

    private enum Files {
        /// The list's rows can be dragged.
        case all
        /// They can in this list, but not the one pressed, as a file that was deleted.
        case notThisRow
        /// The list has nothing to drag, as the files of a commit.
        case none
    }

    /// Presses the third of five rows, moves by `dx` and `dy` within `time` and lets go, in a window behind all others and off the screen.
    private func press(_ dx: CGFloat, _ dy: CGFloat, within time: TimeInterval, dragging: Files = .all) -> Told {
        let told = Told(), files = (1...5).map { File(id: "file\($0).txt") }
        RowDrag.instead = { told.dragged += $0.map(\.lastPathComponent) }
        defer { RowDrag.instead = nil }
        let urls: (File) -> [URL] = { file in
            told.asked.append(file.id)
            return dragging == .all ? [URL(fileURLWithPath: "/nowhere/" + file.id)] : []
        }
        let list = KeyboardList(rows: files, selection: .constant(nil), focusToken: 0, onClick: { told.clicked.append($0.id) },
                                dragURLs: dragging == .none ? nil : urls) { file, _, _ in Text(file.id) }
        let window = Window(contentRect: NSRect(x: -20_000, y: -20_000, width: 300, height: 200), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: list.frame(width: 300, height: 200).modifier(TakesClicks()))
        window.contentView = host
        window.orderBack(nil)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.1))
        let start = NSPoint(x: 100, y: 200 - ListPlace.padding - UI.s(24) * 2.5), began = ProcessInfo.processInfo.systemUptime
        window.onEvent = { event in
            guard [.leftMouseDown, .leftMouseDragged, .leftMouseUp].contains(event.type) else { return }
            told.seen.append((event.type, hypot(event.locationInWindow.x - start.x, event.locationInWindow.y - start.y)))
        }
        func send(_ type: NSEvent.EventType, _ part: Double) {
            guard let event = NSEvent.mouseEvent(with: type, location: NSPoint(x: start.x + dx * part, y: start.y - dy * part), modifierFlags: [],
                                                 timestamp: began + time * part, windowNumber: window.windowNumber, context: nil, eventNumber: 7,
                                                 clickCount: 1, pressure: type == .leftMouseUp ? 0 : 1) else { return XCTFail("no event") }
            NSApplication.shared.sendEvent(event)
        }
        send(.leftMouseDown, 0)
        for step in 1...6 { send(.leftMouseDragged, Double(step) / 6) }
        send(.leftMouseUp, 1)
        RunLoop.main.run(until: Date().addingTimeInterval(0.1))
        window.contentView = nil
        window.close()
        return told
    }

    private func expectAClick(_ told: Told, _ what: String, line: UInt = #line) {
        XCTAssertEqual(told.dragged, [], what, line: line)
        XCTAssertEqual(told.seen.first?.type, .leftMouseDown, what, line: line)
        XCTAssertEqual(told.seen.last?.type, .leftMouseUp, what, line: line)
        XCTAssertLessThan(told.farthest, 3, what, line: line)
        if #available(macOS 15.0, *) { XCTAssertEqual(told.clicked, ["file3.txt"], what, line: line) }
    }

    func testAClickThatSlipsIsOne() {
        for (dx, dy, time) in [(1, 0, 0.08), (4, 0, 0.08), (5, 0, 0.08), (12, 4, 0.08), (-9, 9, 0.2), (0, 18, 0.28)] as [(CGFloat, CGFloat, TimeInterval)] {
            expectAClick(press(dx, dy, within: time), "slipped by \(dx), \(dy) in \(time) s")
        }
    }

    /// A row with nothing to drag, in a list whose rows can be dragged and in one whose rows cannot: near the row, however long it took.
    func testWithNothingToDragASlipMayTakeLonger() {
        for dragging in [Files.notThisRow, .none] {
            for (dx, dy, time) in [(5, 0, 0.08), (12, 4, 0.2), (0, -16, 0.5)] as [(CGFloat, CGFloat, TimeInterval)] {
                let told = press(dx, dy, within: time, dragging: dragging)
                expectAClick(told, "slipped by \(dx), \(dy) in \(time) s, \(dragging)")
                // Not for every step the pointer goes: it may mean looking for many files.
                XCTAssertLessThanOrEqual(told.asked.count, 1)
            }
            let told = press(60, 20, within: 0.4, dragging: dragging)
            XCTAssertEqual(told.dragged, [])
            XCTAssertEqual(told.farthest, hypot(60, 20), accuracy: 0.01, "the row hears that the pointer left, \(dragging)")
            XCTAssertEqual(told.clicked, [], "\(dragging)")
        }
    }

    func testAPressThatIsHeldAndMovesIsADrag() {
        for (dx, dy, time) in [(6, 0, 0.4), (12, 4, 0.4), (40, 0, 0.2), (150, 60, 0.4)] as [(CGFloat, CGFloat, TimeInterval)] {
            let told = press(dx, dy, within: time)
            XCTAssertEqual(told.dragged, ["file3.txt"], "moved by \(dx), \(dy) in \(time) s")
            // The row hears of it, or it would take the end of the drag for a click.
            XCTAssertEqual(told.farthest, hypot(dx, dy), accuracy: 0.01, "moved by \(dx), \(dy) in \(time) s")
            XCTAssertEqual(told.clicked, [], "moved by \(dx), \(dy) in \(time) s")
        }
    }

    /// Too far for a click, and over too soon for a drag.
    func testAFlickIsNeither() {
        for dragging in [Files.all, .none] {
            let told = press(90, 30, within: 0.1, dragging: dragging)
            XCTAssertEqual(told.dragged, [])
            XCTAssertEqual(told.seen.map(\.type), [.leftMouseDown, .leftMouseUp])
            XCTAssertEqual(told.farthest, hypot(90, 30), accuracy: 0.01)
            XCTAssertEqual(told.clicked, [])
        }
    }
}
