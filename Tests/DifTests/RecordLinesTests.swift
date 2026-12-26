import XCTest
@testable import DifKit

/// Files of records read line by line, packed ones too (#206).
final class RecordLinesTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("records-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: dir) }

    private func lines(_ data: Data, _ name: String = "a.jsonl", piece: Int = 1 << 20) throws -> (lines: [String], whole: Bool) {
        let file = dir.appendingPathComponent(name)
        try data.write(to: file)
        var lines: [String] = []
        let whole = RecordLines.forEach(in: file, piece: piece) { lines.append(String(decoding: $0, as: UTF8.self)); return true }
        return (lines, whole)
    }

    func testLinesComeWholeWhateverIsReadAtOnce() throws {
        let text = ["one", "", "three 三", String(repeating: "x", count: 300), "last"].joined(separator: "\n")
        for piece in [1, 7, 64, 1 << 20] {
            let read = try lines(Data(text.utf8), piece: piece)
            XCTAssertEqual(read.lines, text.components(separatedBy: "\n"), "\(piece) at once")
            XCTAssertTrue(read.whole)
        }
        XCTAssertEqual(try lines(Data("a\nb\n".utf8)).lines, ["a", "b"], "no line after the last line break")
        XCTAssertEqual(try lines(Data()).lines, [])
        XCTAssertFalse(RecordLines.forEach(in: dir.appendingPathComponent("none.jsonl")) { _ in true })
    }

    func testReadingStopsWhenToldTo() throws {
        let file = dir.appendingPathComponent("a.jsonl")
        try Data("a\nb\nc\n".utf8).write(to: file)
        var lines = 0
        XCTAssertTrue(RecordLines.forEach(in: file) { _ in lines += 1; return lines < 2 })
        XCTAssertEqual(lines, 2)
        XCTAssertTrue(RecordLines.forEach(in: file, stopped: { true }) { _ in lines += 1; return true })
        XCTAssertEqual(lines, 2)
    }

    /// What `zstd` makes of "one\ntwo\n".
    func testPackedFilesAreUnpacked() throws {
        let packed = Data(base64Encoded: "KLUv/QRoQQAAb25lCnR3bwrmpg5A")!
        XCTAssertEqual(try lines(packed, "a.jsonl.zst").lines, ["one", "two"])
        XCTAssertEqual(try lines(packed + packed, "b.jsonl.zst", piece: 3).lines, ["one", "two", "one", "two"], "one after the other")
        XCTAssertTrue(try lines(packed, "c.jsonl.zst").whole)
        XCTAssertFalse(try lines(packed.dropLast(3), "d.jsonl.zst").whole, "cut short")
        XCTAssertFalse(try lines(Data("no such thing".utf8), "e.jsonl.zst").whole)
    }

    /// The real tool's, where it is there: blocks, repeats and long lines, read in pieces of every size.
    func testLargePackedFilesAsTheToolMakesThem() throws {
        guard let zstd = ["/opt/homebrew/bin/zstd", "/usr/local/bin/zstd"].first(where: FileManager.default.isExecutableFile) else { throw XCTSkip("no zstd here") }
        var text = ""
        for index in 0..<60_000 { text += "{\"line\":\(index),\"text\":\"\(String(index &* 2_654_435_761 % 1_000_003, radix: 36))\"}\n" }
        text += String(repeating: "abc", count: 400_000) + "\nend\n"
        let plain = dir.appendingPathComponent("large.jsonl")
        try Data(text.utf8).write(to: plain)
        for level in ["-1", "-3", "-19"] {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: zstd)
            process.arguments = ["-q", "-f", level, plain.path, "-o", plain.path + ".zst"]
            try process.run()
            process.waitUntilExit()
            for piece in [1000, 1 << 16, 1 << 20] {
                var all = Data()
                let whole = RecordLines.forEach(in: URL(fileURLWithPath: plain.path + ".zst"), piece: piece) { all.append(contentsOf: $0); all.append(0x0A); return true }
                XCTAssertTrue(whole)
                XCTAssertEqual(all, Data(text.utf8), "\(level), \(piece) at once")
            }
        }
    }
}
