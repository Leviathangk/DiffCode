import AppKit
import XCTest
@testable import DifKit

/// The file in miniature beside the code (#126).
@MainActor
final class MinimapTests: XCTestCase {
    /// A diff of `lines` lines in a window that is never shown.
    @MainActor
    private final class Harness {
        let window: NSWindow
        let container: CodeScrollContainer
        var canvas: CodeCanvasView { container.canvas }

        init(lines: Int, mode: CodeCanvasView.Mode = .sideBySide, width: CGFloat = 1000, minimap: Bool = true) {
            container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: width, height: 400))
            window = NSWindow(contentRect: container.frame, styleMask: [.borderless], backing: .buffered, defer: true)
            window.isReleasedWhenClosed = false
            window.contentView = container
            container.layoutSubtreeIfNeeded()
            let left = TextBuffer(lines: (0..<lines).map { "old \($0)" })
            let right = TextBuffer(lines: (0..<lines).map { "\tnew.\($0)" })
            let doc = DiffDocument(left: left, right: right, hunks: [Hunk(leftStart: 4, leftCount: 1, rightStart: 4, rightCount: 1)],
                                   language: .detect(path: "a.txt"))
            container.canvas.showsMinimap = minimap
            container.show(doc, mode: mode, preserveScroll: false)
        }

        func mouse(_ type: NSEvent.EventType, y: CGFloat) -> NSEvent {
            let point = canvas.convert(CGPoint(x: canvas.bounds.width - canvas.rulerWidth - 40, y: y), to: nil)
            return NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber,
                                      context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        }

        var furthest: CGFloat {
            CGFloat(canvas.rowCount) * canvas.codeFont.lineHeight + canvas.bottomPadding - canvas.bounds.height
        }

        deinit { MainActor.assumeIsolated { window.close() } }
    }

    func testItIsOffByDefaultAndKept() throws {
        let name = "MinimapTests"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        defaults.removePersistentDomain(forName: name)
        let settings = Settings(defaults: defaults)
        XCTAssertFalse(settings.showMinimap)
        settings.showMinimap = true
        settings.save()
        XCTAssertTrue(Settings(defaults: defaults).showMinimap)
    }

    /// It takes its room from the code, beside the ruler; a narrow canvas keeps it for the code.
    func testItTakesRoomOnlyWhereThereIsSome() {
        XCTAssertNil(Harness(lines: 100, minimap: false).canvas.minimapRect)
        XCTAssertEqual(Harness(lines: 100).canvas.minimapRect, CGRect(x: 908, y: 0, width: 80, height: 400))
        XCTAssertNil(Harness(lines: 100, width: 500).canvas.minimapRect)
    }

    /// The block covers the rows in view, from the top of the minimap to its bottom over a long file.
    func testTheBlockCoversTheRowsInView() throws {
        for mode in [CodeCanvasView.Mode.sideBySide, .unified] {
            let harness = Harness(lines: 1000, mode: mode)
            let canvas = harness.canvas, lh = canvas.codeFont.lineHeight
            for y in [0, 3000, 9000, harness.furthest] {
                harness.container.scroll(toY: y, animated: false)
                let place = canvas.minimapPlace
                let block = try XCTUnwrap(place.slider)
                XCTAssertGreaterThanOrEqual(block.top, 0)
                XCTAssertLessThanOrEqual(block.top + block.height, 400.5)
                let scale = CGFloat(place.pitch) / 2
                let first = (CGFloat(place.start) / scale + block.top) / 2
                XCTAssertEqual(first, harness.container.scrollY / lh, accuracy: 1)
            }
            let last = try XCTUnwrap(canvas.minimapPlace.slider)
            XCTAssertEqual(last.top + last.height, 400, accuracy: 1)
        }
        // A file that fits whole scrolls nowhere, and has no block.
        XCTAssertNil(Harness(lines: 5).canvas.minimapPlace.slider)
    }

    /// A click brings the code there to the middle; the block is taken as it is, and goes from end to end.
    func testAClickGoesThereAndTheBlockIsDragged() throws {
        let harness = Harness(lines: 1000)
        let canvas = harness.canvas, lh = canvas.codeFont.lineHeight
        canvas.handleMouseDown(harness.mouse(.leftMouseDown, y: 300))
        canvas.handleMouseUp(harness.mouse(.leftMouseUp, y: 300))
        XCTAssertEqual((harness.container.scrollY + 200) / lh, 150, accuracy: 1.5)

        let before = harness.container.scrollY
        let block = try XCTUnwrap(canvas.minimapPlace.slider)
        canvas.handleMouseDown(harness.mouse(.leftMouseDown, y: block.top + 4))
        XCTAssertEqual(harness.container.scrollY, before, "taking the block moves nothing")
        canvas.handleMouseDragged(harness.mouse(.leftMouseDragged, y: 4000))
        XCTAssertEqual(harness.container.scrollY, harness.furthest, accuracy: 1)
        canvas.handleMouseDragged(harness.mouse(.leftMouseDragged, y: -4000))
        XCTAssertEqual(harness.container.scrollY, 0)
        canvas.handleMouseUp(harness.mouse(.leftMouseUp, y: 0))
        // Let go, a move no longer scrolls.
        canvas.handleMouseDragged(harness.mouse(.leftMouseDragged, y: 300))
        XCTAssertEqual(harness.container.scrollY, 0)
    }

    func testTextTabsAndChangesArePainted() {
        let colors = Minimap.Colors(CanvasTheme(BuiltinThemes.standard.light, dark: false, revision: 0))
        var rows = [Minimap.Row](repeating: Minimap.Row(text: "\tnew.1"), count: 30)
        rows[4].change = .modified
        rows[10] = Minimap.Row(fold: true)
        let place = Minimap.place(units: 33, lineHeight: 20, height: 400, top: 0, scale: 1)
        let pixels = Minimap.pixels(Minimap.Content(rows: rows, place: place, width: 80, height: 400, scale: 1, colors: colors))
        func at(_ x: Int, _ y: Int) -> UInt32 { pixels[y * 80 + x] }
        let background = at(79, 399)
        XCTAssertEqual(pixels.count, 80 * 400)
        // The text starts a tab in; the changed row is marked at the edge, the others are not.
        XCTAssertTrue((0..<8).allSatisfy { at($0, 0) == background })
        XCTAssertNotEqual(at(8, 0), background)
        XCTAssertNotEqual(at(0, 8), background)
        XCTAssertNotEqual(at(79, 8), background)
        XCTAssertNotEqual(at(40, 20), background, "the bar of folded code is a line")
        XCTAssertEqual(at(40, 21), background)
        XCTAssertTrue((60..<80).allSatisfy { at($0, 70) == background }, "nothing below the last line")
    }
}
