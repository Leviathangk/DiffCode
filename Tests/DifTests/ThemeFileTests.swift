import XCTest
@testable import DifKit

/// Theme files (#26), read and written as the Windows and Linux builds do (`windows/crates/ui/src/theme_file.rs`).
final class ThemeFileTests: XCTestCase {
    private static let repository = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    func testColorsAreWrittenAsWebColors() {
        XCTAssertEqual(ThemeFile.parseColor("#1E1F22"), 0x1E1F22FF)
        XCTAssertEqual(ThemeFile.parseColor("#3574f033"), 0x3574F033)
        XCTAssertEqual(ThemeFile.parseColor("#fff"), 0xFFFFFFFF)
        XCTAssertEqual(ThemeFile.parseColor("#0008"), 0x00000088)
        XCTAssertEqual(ThemeFile.parseColor(" #ABCDEF "), 0xABCDEFFF)
        for bad in ["1E1F22", "#1E1F2", "#GGGGGG", "", "#", "#+1E1F2", "#１２３", "#1E1F22FF00"] {
            XCTAssertNil(ThemeFile.parseColor(bad), bad)
        }
        XCTAssertEqual(ThemeFile.formatColor(0x1E1F22FF), "#1E1F22")
        XCTAssertEqual(ThemeFile.formatColor(0x3574F033), "#3574F033")
    }

    func testTheBuiltInSchemesGiveEveryColor() throws {
        XCTAssertEqual(BuiltinThemes.keys, ["default", "solarized", "dracula"])
        for key in BuiltinThemes.keys {
            let spec = try XCTUnwrap(BuiltinThemes.spec(key))
            XCTAssertFalse(spec.name.isEmpty)
            XCTAssertNotEqual(spec.light, spec.dark, "\(key) has two sides")
        }
        XCTAssertEqual(BuiltinThemes.standard.dark[.window], 0x1E1F22FF)
        let dracula = try XCTUnwrap(BuiltinThemes.spec("dracula"))
        XCTAssertEqual(dracula.dark[.window], 0x282A36FF, "Dracula's background")
        XCTAssertEqual(dracula.light[.window], 0xFFFBEBFF, "Alucard's background")
        XCTAssertEqual(dracula.dark[.keyword], 0xFF79C6FF, "keywords are pink")
        XCTAssertNil(BuiltinThemes.spec("dracula "))
    }

    /// The Mac app carries the files in its code; `Scripts/embed-themes.sh` makes that code from `themes/`.
    func testTheBuiltInFilesAreTheOnesInTheRepository() throws {
        let folder = Self.repository.appendingPathComponent("themes")
        for (key, text) in BuiltinThemeFiles.all {
            let file = try String(contentsOf: folder.appendingPathComponent("\(key).json"), encoding: .utf8)
            XCTAssertEqual(file, text, "run Scripts/embed-themes.sh after changing themes/\(key).json")
        }
        let files = try FileManager.default.contentsOfDirectory(atPath: folder.path).filter { $0.hasSuffix(".json") }.sorted()
        XCTAssertEqual(files, BuiltinThemes.keys.map { "\($0).json" }.sorted(), "every file in themes/ is built in")
    }

    func testExportingABuiltInSchemeGivesItsFile() throws {
        for (key, text) in BuiltinThemeFiles.all {
            XCTAssertEqual(ThemeFile.write(try XCTUnwrap(BuiltinThemes.spec(key))), text, key)
        }
    }

    /// Both builds list the colours in one order under the same names, so they read each other's files and their exports
    /// are the same file.
    func testTheColorsAreTheOnesTheWindowsAndLinuxBuildsKnow() throws {
        let source = try String(contentsOf: Self.repository.appendingPathComponent("windows/crates/ui/src/theme_file.rs"), encoding: .utf8)
        let start = try XCTUnwrap(source.range(of: "slots! {\n"))
        let end = try XCTUnwrap(source.range(of: "\n}", range: start.upperBound..<source.endIndex))
        let keys = source[start.upperBound..<end.lowerBound].split(separator: "\n").compactMap { line -> String? in
            guard let open = line.firstIndex(of: "\""), let close = line.lastIndex(of: "\""), open < close else { return nil }
            return String(line[line.index(after: open)..<close])
        }
        XCTAssertEqual(keys, ThemeSlot.allCases.map(\.rawValue))
        XCTAssertEqual(Set(keys).count, 82)
    }

    func testAFileMayGiveOnlySomeColors() throws {
        let text = """
            // My own: Solarized with a red accent.
            {
              "name": "Red Solarized",
              "base": "solarized",
              "dark": { "ui.accent": "#DC322F", "something.new": 42, },
              /* nothing for light */
            }
            """
        let spec = try ThemeFile.read(text).resolve(fallbackName: "red")
        let solarized = try XCTUnwrap(BuiltinThemes.spec("solarized"))
        XCTAssertEqual(spec.name, "Red Solarized")
        XCTAssertEqual(spec.dark[.accent], 0xDC322FFF)
        XCTAssertEqual(spec.dark[.window], solarized.dark[.window])
        XCTAssertEqual(spec.light, solarized.light)
        // No base, no name: DiffCode's own colours, named after the file.
        let mine = try ThemeFile.read("\u{FEFF}{\"light\": {\"ui.window\": \"#EEEEEE\"}}").resolve(fallbackName: "Mine")
        XCTAssertEqual(mine.name, "Mine")
        XCTAssertEqual(mine.light[.window], 0xEEEEEEFF)
        XCTAssertEqual(mine.dark, BuiltinThemes.standard.dark)
        // Windows line ends.
        XCTAssertEqual(try ThemeFile.read("{\r\n  \"dark\": {\r\n    \"ui.window\": \"#000\"\r\n  }\r\n}\r\n").dark[.window], 0x000000FF)
    }

    func testWhatIsWrongWithAFileIsSaid() {
        func error(_ text: String) -> String {
            do {
                _ = try ThemeFile.read(text)
                return "read without an error"
            } catch {
                return error.localizedDescription
            }
        }
        XCTAssertTrue(error("{\"dark\": {\"ui.window\": \"red\"}}").contains("ui.window"))
        XCTAssertTrue(error("{\"dark\": {\"ui.window\": 12}}").contains("ui.window"))
        XCTAssertTrue(error("{\"base\": \"monokai\", \"dark\": {\"ui.window\": \"#000\"}}").contains("monokai"))
        XCTAssertTrue(error("{\"dark\": [\"#000\"]}").contains("dark"))
        // A VS Code theme: JSON, but none of DiffCode's colours.
        XCTAssertTrue(error("{\"colors\": {\"editor.background\": \"#282A36\"}}").contains("DiffCode"))
        XCTAssertTrue(error("[1, 2]").contains("DiffCode"))
        let syntax = error("{\n  \"dark\": {\n    \"ui.window\" \"#000\"\n  }\n}")
        XCTAssertTrue(syntax.contains(L("line 3, column 17", "第 3 行第 17 列")), syntax)
        XCTAssertTrue(error("{\"dark\": {\"ui.window\": \"#000\"}} x").contains("JSON"))
        XCTAssertTrue(error("").contains("JSON"))
        XCTAssertTrue(error("{\"a\": \"no end").contains("JSON"))
        XCTAssertTrue(error("/* open").contains("JSON"))
        XCTAssertTrue(error("{\"a\": 1 /* open").contains("JSON"))
    }

    func testStringsWithEscapesAndNamesRoundTrip() throws {
        var spec = BuiltinThemes.standard
        spec.name = "My \"Quoted\" \\ theme ☾ \u{1}"
        let back = try ThemeFile.read(ThemeFile.write(spec)).resolve(fallbackName: "x")
        XCTAssertEqual(back.name, spec.name)
        XCTAssertEqual(back, spec)
        var reader = JSONReader(#"["🌙", "é", "🌙é", -1.5e3, true, false, null, {}]"#)
        XCTAssertEqual(try reader.document(), .array([.string("🌙"), .string("é"), .string("🌙é"), .number(-1500), .bool(true),
                                                      .bool(false), .null, .object([])]))
    }

    func testFileNamesAreSafeEverywhere() {
        XCTAssertEqual(ThemeFile.fileStem("Dracula"), "Dracula")
        XCTAssertEqual(ThemeFile.fileStem("a/b:c*?"), "a-b-c--")
        XCTAssertEqual(ThemeFile.fileStem("  ..  "), "Theme")
        XCTAssertEqual(ThemeFile.fileStem(""), "Theme")
        XCTAssertEqual(ThemeFile.fileStem(String(repeating: "x", count: 100)).count, 64)
        XCTAssertEqual(ThemeFile.fileStem("夜\tOwl"), "夜-Owl")
    }
}
