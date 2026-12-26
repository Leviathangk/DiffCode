import XCTest
@testable import DifKit

/// The files Finder's Open With lists DiffCode for, as `Scripts/build-app.sh` writes them into the app.
final class OpenWithTests: XCTestCase {
    /// What macOS itself knows as text; claiming text as a whole covers these.
    private let known = Set("""
        java swift js mjs py c h cc cpp cxx hpp hh hxx m mm inl rb php sh bash zsh command css json xml html htm xhtml svg \
        yaml yml md markdown txt text log csv tsv diff patch pl pm r s
        """.split(separator: " ").map(String.init))
    /// No text: Visio's drawings, which are compared as pictures of a sort, and a camera's videos.
    private let left: Set = ["vsdx", "mts"]

    /// A variable of the script, its lines joined as bash joins them.
    private func variable(_ name: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let script = try String(contentsOf: root.appendingPathComponent("Scripts/build-app.sh"), encoding: .utf8)
        let start = try XCTUnwrap(script.range(of: "\n\(name)=\""), "\(name) is no longer in the script").upperBound
        let end = try XCTUnwrap(script[start...].firstIndex(of: "\""))
        return script[start..<end].replacingOccurrences(of: "\\\n", with: "")
    }

    private func claimed() throws -> (byExtension: [String], described: [String]) {
        let described = try variable("DESCRIBED").split(separator: "\n").flatMap { line -> [String] in
            let parts = line.components(separatedBy: "|")
            XCTAssertEqual(parts.count, 4, String(line))
            return parts[3].split(separator: " ").map(String.init)
        }
        return (try variable("BY_EXTENSION").split(separator: " ").map(String.init), described)
    }

    func testEveryLanguageIsOffered() throws {
        let (byExtension, described) = try claimed()
        let offered = known.union(byExtension).union(described)
        XCTAssertEqual(Set(LanguageSpec.byExtension.keys).subtracting(offered).subtracting(left).sorted(), [])
        XCTAssertTrue(offered.isDisjoint(with: left))
    }

    func testWhatADoubleClickOpensStaysAsItIs() throws {
        // Claimed by extension, or described anew, what macOS knows as text would go to DiffCode instead of TextEdit.
        let (byExtension, described) = try claimed()
        XCTAssertEqual(known.intersection(byExtension).sorted(), [])
        XCTAssertEqual(known.intersection(described).sorted(), ["markdown", "md"], "known since a later macOS than the first DiffCode runs on")
        // One way each: what is described as text is TextEdit's by default, claimed by extension it would not be.
        let all = byExtension + described
        XCTAssertEqual(Dictionary(grouping: all, by: { $0 }).filter { $0.value.count > 1 }.keys.sorted(), [])
        XCTAssertEqual(all.filter { $0 != $0.lowercased() || $0.hasPrefix(".") }, [])
    }
}
