import AppKit
import XCTest
@testable import DifKit

/// The columns and rows of a table in the rendered view (#42).
@MainActor
final class MarkdownTableLayoutTests: XCTestCase {
    private typealias Cell = MarkdownTableLayout.Cell
    private let body = NSFont.systemFont(ofSize: 15), code = NSFont.monospacedSystemFont(ofSize: 13, weight: .regular)

    private func text(_ string: String, _ font: NSFont? = nil) -> Cell {
        Cell(text: NSAttributedString(string: string, attributes: [.font: font ?? body]), picture: nil)
    }

    private func table(_ rows: [[Cell]], _ alignments: [MarkdownDocument.Alignment]) -> MarkdownTableLayout {
        MarkdownTableLayout(cells: rows, alignments: alignments, images: MarkdownImages())
    }

    /// How tall the rows are when every cell is measured in its column.
    private func measured(_ table: MarkdownTableLayout) -> [CGFloat] {
        table.cells.enumerated().map { index, row in
            var height: CGFloat = 0
            for (column, cell) in row.enumerated() {
                let room = NSSize(width: table.columns[column] - MarkdownTableLayout.paddingX * 2, height: .greatestFiniteMagnitude)
                if let picture = cell.picture {
                    height = max(height, (picture.size.height * min(1, room.width / picture.size.width)).rounded())
                } else if cell.text.length > 0 {
                    height = max(height, ceil(cell.text.boundingRect(with: room, options: [.usesLineFragmentOrigin, .usesFontLeading]).height))
                }
            }
            return max(height, 16) + MarkdownTableLayout.paddingY * 2
        }
    }

    func testRowsAreAsTallAsTheirTextAtEveryWidthInTurn() {
        let long = "A sentence with more words than a narrow column has room for, so that it goes on below"
        let picture = Cell(text: NSAttributedString(), picture: MarkdownTableLayout.Picture(url: URL(fileURLWithPath: "/a.png"), size: NSSize(width: 300, height: 90)))
        let rows = [
            [text("Name"), text("说明"), text("Count"), text("Picture")],
            [text("short"), text(long), text("1"), text("")],
            [text("a_long_identifier_without_a_break", code), text("中文说明比较长，窄的时候要折成好几行才放得下，宽的时候只有一行"), text("12,345"), picture],
            [text("two\nlines"), text("🎉 مرحبا ไทย"), text(""), text("x")],
            [text(long), text(long + long), text(long), text(long)],
        ]
        for alignments: [MarkdownDocument.Alignment] in [[.none, .left, .right, .center], [.center, .right, .none, .left]] {
            let layout = table(rows, alignments)
            // Narrower, wider and back: what was measured for one width is not taken for another.
            for width: CGFloat in [544, 300, 5000, 300, 1200, 544, 256, 90, 800, 5000] {
                layout.layout(width: width)
                XCTAssertEqual(layout.rows, measured(layout), "\(width) points")
                XCTAssertEqual(layout.size.height, layout.rows.reduce(0, +))
                XCTAssertEqual(layout.size.width, layout.columns.reduce(0, +))
                XCTAssertLessThanOrEqual(layout.size.width, max(width, 4 * 64))
                // The same as a table that never had another width.
                let fresh = table(rows, alignments)
                fresh.layout(width: width)
                XCTAssertEqual(layout.columns, fresh.columns)
                XCTAssertEqual(layout.rows, fresh.rows)
            }
        }
    }

    func testAColumnIsAsWideAsItsLongestCellWhileThereIsRoom() {
        let layout = table([[text("a"), text("b")], [text("longer than its header"), text("c")]], [.left, .right])
        layout.layout(width: 2000)
        let longest = ceil(text("longer than its header").text.size().width) + 1
        XCTAssertEqual(layout.columns, [longest + 24, 24 + 24])
        XCTAssertEqual(layout.rows.count, 2)
        XCTAssertEqual(layout.rows[0], layout.rows[1], "one line each")
    }

    /// What shows of a long table is a small part of it, and only that part is drawn.
    func testATableDrawnInPartsLooksAsDrawnWhole() throws {
        let long = "A sentence with more words than a narrow column has room for, so that it goes on below"
        let rows = (0..<40).map { row -> [Cell] in
            [text(row % 7 == 3 ? long : "row \(row)"), text(row % 5 == 0 ? "" : "说明 ไทย ý \(row)"), text("\(row * 37)", code)]
        }
        for header in [rows[0], [text(""), text(""), text("")]] {
            let layout = table([header] + rows, [.left, .center, .right])
            layout.layout(width: 420)
            let size = layout.size, height = Int(size.height) + 20, width = Int(size.width) + 20
            func drawn(_ parts: [NSRect]) throws -> [UInt8] {
                let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                                                      space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
                context.translateBy(x: 0, y: CGFloat(height))
                context.scaleBy(x: 1, y: -1)
                NSGraphicsContext.saveGraphicsState()
                defer { NSGraphicsContext.restoreGraphicsState() }
                NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: true)
                for part in parts {
                    context.saveGState()
                    context.clip(to: part)
                    layout.draw(at: NSPoint(x: 10, y: 10), theme: MarkdownTheme(dark: true))
                    context.restoreGState()
                }
                let bytes = try XCTUnwrap(context.data).bindMemory(to: UInt8.self, capacity: width * height * 4)
                return Array(UnsafeBufferPointer(start: bytes, count: width * height * 4))
            }
            let whole = try drawn([NSRect(x: 0, y: 0, width: width, height: height)])
            XCTAssertGreaterThan(Set(whole).count, 50, "something is drawn")
            for step in [37, 64, 500] {
                let parts = stride(from: 0, to: height, by: step).map { NSRect(x: 0, y: $0, width: width, height: min(step, height - $0)) }
                let now = try drawn(parts)
                if now == whole { continue }
                // Where a part begins, the edge of the frame may be rounded the other way: one step of 255.
                XCTAssertEqual(zip(now, whole).filter { abs(Int($0) - Int($1)) > 1 }.count, 0, "\(step) points at a time")
            }
        }
    }

    /// A window being resized gives a page a new width many times a second.
    func testALongTableTakesANewWidthWithoutMeasuringItAllAgain() throws {
        let rows = (0..<8000).map { [text("row \($0)"), text("a cell with a few words"), text("\($0 * 7)")] }
        let clock = ContinuousClock()
        var layout: MarkdownTableLayout!
        let made = clock.measure { layout = table(rows, [.left, .none, .right]); layout.layout(width: 544) }
        let changed = clock.measure { for width in stride(from: CGFloat(545), to: 565, by: 1) { layout.layout(width: width) } }
        XCTAssertLessThan(changed / 20, made / 5, "\(made) to make it, \(changed) for 20 widths")

        // Nor is all of it drawn where a page's height of it shows.
        let context = try XCTUnwrap(CGContext(data: nil, width: 600, height: 800, bitsPerComponent: 8, bytesPerRow: 2400,
                                              space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: true)
        let drawn = clock.measure { layout.draw(at: NSPoint(x: 0, y: -90_000), theme: MarkdownTheme(dark: true)) }
        XCTAssertLessThan(drawn, made / 5, "\(made) to make it, \(drawn) to draw what shows of it")
    }
}
