import XCTest
@testable import DifKit

/// Where the parts of the window go (#43), against `Tests/Layout/cases.txt`, which the Rust port is checked against
/// too: the two lay out the same windows alike, to the point.
final class WindowLayoutTests: XCTestCase {
    private static let casesFile = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Layout/cases.txt")

    private static func number(_ v: Double) -> String {
        v == v.rounded() ? String(Int(v)) : String(format: "%.2f", v)
    }

    private static func rect(_ r: CGRect) -> String {
        "\(number(r.minX)),\(number(r.minY)) \(number(r.width))x\(number(r.height))"
    }

    /// A solution in the words of the cases.
    static func describe(_ s: WindowLayout.Solution) -> String {
        var out = ""
        for (region, r) in s.rects { out += "\(region.rawValue) \(rect(r))\n" }
        for d in s.dividers {
            out += "| \(d.key.rawValue) \(rect(d.line)) \(d.sign > 0 ? "+" : "-") \(number(d.length)) \(number(d.least))...\(number(d.most))\n"
        }
        out += "host \(s.switchesHost?.rawValue ?? "none")\n"
        return out
    }

    /// `standard 1300x860 sidebar list viewer terminal`, then sizes that differ from the defaults (`terminalHeight=500`).
    static func run(_ input: String) -> String {
        var words = input.split(separator: " ").map(String.init)[...]
        let preset = WindowLayout.Preset(rawValue: words.removeFirst())!
        let size = words.removeFirst().split(separator: "x").map { Double($0)! }
        var shown = Set<WindowLayout.Region>()
        var sizes = WindowLayout.Sizes()
        for word in words {
            let pair = word.split(separator: "=")
            if pair.count == 2 {
                sizes[WindowLayout.SizeKey(rawValue: String(pair[0]))!] = Double(pair[1])!
            } else {
                shown.insert(WindowLayout.Region(rawValue: word)!)
            }
        }
        return describe(WindowLayout.solve(preset, shown: shown, in: CGRect(x: 0, y: 0, width: size[0], height: size[1]), sizes: sizes))
    }

    func testCases() throws {
        let whole = try String(contentsOf: Self.casesFile, encoding: .utf8)
        var count = 0
        for chunk in whole.components(separatedBy: "=== ").dropFirst() {
            let lines = chunk.components(separatedBy: "\n")
            let name = lines[0]
            let rest = lines.dropFirst().joined(separator: "\n").components(separatedBy: "--->\n")
            XCTAssertEqual(rest.count, 2, name)
            let actual = Self.run(rest[0].trimmingCharacters(in: .whitespacesAndNewlines))
            XCTAssertEqual(actual.trimmingCharacters(in: .whitespacesAndNewlines),
                           rest[1].trimmingCharacters(in: .whitespacesAndNewlines), name)
            count += 1
        }
        XCTAssertGreaterThan(count, 20)
    }

    func testEveryPlanCoversTheWindowWithWhatShows() {
        let bounds = CGRect(x: 0, y: 0, width: 1300, height: 860)
        for preset in WindowLayout.Preset.allCases {
            for hidden in [nil] + WindowLayout.Region.allCases.map(Optional.some) {
                let shown = Set(WindowLayout.Region.allCases.filter { $0 != hidden })
                let s = WindowLayout.solve(preset, shown: shown, in: bounds, sizes: .init())
                XCTAssertEqual(Set(s.rects.map(\.0)), shown, "\(preset)")
                let area = s.rects.map { $0.1.width * $0.1.height }.reduce(0, +) + s.dividers.map { $0.line.width * $0.line.height }.reduce(0, +)
                XCTAssertEqual(area, bounds.width * bounds.height, accuracy: 0.5, "\(preset) without \(String(describing: hidden))")
            }
        }
    }

    func testDraggingKeepsToTheRoomThereIs() {
        let s = WindowLayout.solve(.standard, shown: WindowLayout.Region.usual, in: CGRect(x: 0, y: 0, width: 1300, height: 860), sizes: .init())
        let terminal = s.dividers.first { $0.key == .terminalHeight }!
        // Up makes the terminals taller, as far as the viewer's least.
        XCTAssertEqual(terminal.dragged(from: 280, by: -100), 380)
        XCTAssertEqual(terminal.dragged(from: 280, by: -10_000), terminal.most)
        XCTAssertEqual(terminal.dragged(from: 280, by: 10_000), 120)
    }

    /// Dragged up, the terminals cover the viewer but for its header, however tall the interface makes it (#99);
    /// the sidebar and the list beside them stay as they are.
    func testTheTerminalsMayCoverTheViewerButForItsHeader() {
        let all = WindowLayout.Region.usual
        let bounds = CGRect(x: 0, y: 0, width: 1300, height: 860)
        let s = WindowLayout.solve(.standard, shown: all, in: bounds, sizes: .init(), header: 53)
        let terminal = s.dividers.first { $0.key == .terminalHeight }!
        XCTAssertEqual(terminal.dragged(from: 280, by: -10_000), 860 - 53 - 1)
        var sizes = WindowLayout.Sizes()
        sizes[.terminalHeight] = terminal.dragged(from: 280, by: -10_000)
        let covered = WindowLayout.solve(.standard, shown: all, in: bounds, sizes: sizes, header: 53)
        XCTAssertEqual(covered.rect(.viewer)?.height, 53)
        XCTAssertEqual(covered.rect(.sidebar)?.height, 860)
        XCTAssertEqual(covered.rect(.list)?.height, 860)
    }
}
