import XCTest
@testable import DifKit

final class ExternalEditorTests: XCTestCase {
    func testCommandsSplitAsAShellWouldAndFillEachWord() {
        let args = EditorCommand.arguments("goland --line {line} --column {column} {file}",
                                           file: "/Users/me/My Project/main.go", line: 42, column: 7)
        XCTAssertEqual(args, ["goland", "--line", "42", "--column", "7", "/Users/me/My Project/main.go"])

        // A path in quotes stays one word; a placeholder inside a word is filled in place.
        XCTAssertEqual(EditorCommand.arguments(#"'/Applications/Visual Studio Code.app/bin/code' --goto "{file}:{line}:{column}""#,
                                               file: "/tmp/a b.swift", line: 3, column: 1),
                       ["/Applications/Visual Studio Code.app/bin/code", "--goto", "/tmp/a b.swift:3:1"])
        XCTAssertEqual(EditorCommand.split(#"a\ b "c \"d\"" 'e\f' '' x"#), ["a b", #"c "d""#, #"e\f"#, "", "x"])
        XCTAssertNil(EditorCommand.split("code 'open"))
        XCTAssertNil(EditorCommand.arguments("   ", file: "f", line: 1, column: 1))
    }

    /// A project opens as its folder: the place goes from each kind of command, with whatever asks for it.
    func testAFolderOpensWithoutTheLineAndColumn() {
        let folder = "/Users/me/My Project"
        func open(_ template: String) -> [String]? { EditorCommand.folderArguments(template, folder: folder) }
        // A JetBrains IDE, as found installed and as typed.
        XCTAssertEqual(open("/usr/bin/open -na '/Applications/GoLand.app' --args --line {line} --column {column} {file}"),
                       ["/usr/bin/open", "-na", "/Applications/GoLand.app", "--args", folder])
        XCTAssertEqual(open("goland --line {line} --column {column} {file}"), ["goland", folder])
        // VS Code and its kin ask for the place with --goto; Zed and Sublime Text after the file.
        XCTAssertEqual(open("'/Applications/Cursor.app/Contents/Resources/app/bin/cursor' --goto {file}:{line}:{column}"),
                       ["/Applications/Cursor.app/Contents/Resources/app/bin/cursor", folder])
        XCTAssertEqual(open("code -r -g \"{file}:{line}\""), ["code", "-r", folder])
        XCTAssertEqual(open("/Applications/Zed.app/Contents/MacOS/cli {file}:{line}:{column}"),
                       ["/Applications/Zed.app/Contents/MacOS/cli", folder])
        XCTAssertEqual(open("/usr/bin/xed --line {line} {file}"), ["/usr/bin/xed", folder])
        // A word that holds the place and more goes alone, and the option before it stays.
        XCTAssertEqual(open("emacsclient -n +{line}:{column} {file}"), ["emacsclient", "-n", folder])
        XCTAssertEqual(open("mate --line={line} {file}"), ["mate", folder])
        // The program itself is never taken for an option.
        XCTAssertEqual(open("edit {line} {file}"), ["edit", folder])
        XCTAssertNil(open("code 'open"))
    }

    func testQuotedWordsReadBackAsThemselves() {
        for word in ["/Applications/GoLand.app", "/Applications/My Editor.app", "it's", "{file}", ""] {
            XCTAssertEqual(EditorCommand.split(EditorCommand.quote(word)), [word])
        }
    }

    func testATypedCommandMustSayWhereTheFileGoes() {
        XCTAssertNil(EditorCommand.problem("subl {file}:{line}"))
        XCTAssertNotNil(EditorCommand.problem(""))
        XCTAssertNotNil(EditorCommand.problem("subl --wait"))
        XCTAssertNotNil(EditorCommand.problem("subl '{file}"))
    }

    func testEditorsAreNamedAfterTheAppOrProgramTheyRun() {
        XCTAssertEqual(EditorCommand.name(of: "/usr/bin/open -na '/Applications/GoLand.app' --args --line {line} {file}"), "GoLand")
        XCTAssertEqual(EditorCommand.name(of: "~/bin/goland --line {line} {file}"), "goland")
        XCTAssertEqual(EditorCommand.location(of: "/usr/bin/open -na '/Applications/GoLand.app' --args {file}"), "/Applications/GoLand.app")
        XCTAssertEqual(EditorCommand.location(of: "'/Applications/Cursor.app/Contents/Resources/app/bin/cursor' --goto {file}"),
                       "/Applications/Cursor.app")
        XCTAssertEqual(EditorCommand.location(of: "subl {file}"), "subl")
    }

    func testInstalledEditorsAreFoundByWhatTheirBundlesHold() throws {
        // The real path, as listing the folder gives it (the temporary folder is behind the /var symlink).
        let temp = try XCTUnwrap(realpath(FileManager.default.temporaryDirectory.path, nil))
        defer { free(temp) }
        let root = URL(fileURLWithPath: String(cString: temp)).appendingPathComponent("editors-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        func make(_ path: String, _ files: [String: String], executable: [String] = []) throws {
            for (file, text) in files {
                let url = root.appendingPathComponent(path).appendingPathComponent(file)
                try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
                try text.write(to: url, atomically: true, encoding: .utf8)
                if executable.contains(file) {
                    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
                }
            }
        }
        // A JetBrains IDE, named by its product info, and two copies of one in Toolbox folders.
        try make("My IDE.app", ["Contents/Resources/product-info.json": #"{"name": "GoLand", "launch": []}"#])
        try make("Toolbox/a/Two.app", ["Contents/Resources/product-info.json": #"{"name": "Twin"}"#])
        try make("Toolbox/b/Two.app", ["Contents/Resources/product-info.json": #"{"name": "Twin"}"#])
        // An editor built from VS Code, with its command-line tool.
        try make("Cursor.app", ["Contents/Resources/app/product.json": #"{"applicationName": "cursor", "nameLong": "Cursor"}"#,
                                "Contents/Resources/app/bin/cursor": "#!/bin/sh\n"], executable: ["Contents/Resources/app/bin/cursor"])
        // A VS Code build whose tool is missing, and an app that is no editor.
        try make("Broken.app", ["Contents/Resources/app/product.json": #"{"applicationName": "broken"}"#])
        try make("Notes.app", ["Contents/Info.plist": "<plist/>"])

        let editors = EditorDetection.installed(in: [root])
        XCTAssertEqual(editors.map(\.name), ["Cursor", "GoLand",
                                             "Twin (\(root.path)/Toolbox/a)", "Twin (\(root.path)/Toolbox/b)"])
        let goland = try XCTUnwrap(editors.first { $0.name == "GoLand" })
        XCTAssertEqual(EditorCommand.arguments(goland.command, file: "/f.go", line: 9, column: 2),
                       ["/usr/bin/open", "-na", root.appendingPathComponent("My IDE.app").path, "--args",
                        "--line", "9", "--column", "2", "/f.go"])
        let cursor = try XCTUnwrap(editors.first { $0.name == "Cursor" })
        XCTAssertEqual(EditorCommand.arguments(cursor.command, file: "/f.go", line: 9, column: 2),
                       [root.appendingPathComponent("Cursor.app/Contents/Resources/app/bin/cursor").path, "--goto", "/f.go:9:2"])
    }

    func testProgramsAreLookedUpOnThePathAndWhereEditorsPutTheirTools() throws {
        XCTAssertEqual(EditorLauncher.locate("sh", environment: ["PATH": "/nowhere:/bin"]), "/bin/sh")
        XCTAssertEqual(EditorLauncher.locate("/bin/sh", environment: [:]), "/bin/sh")
        XCTAssertNil(EditorLauncher.locate("/bin/no-such-editor", environment: [:]))
        XCTAssertNil(EditorLauncher.locate("no-such-editor-\(UUID().uuidString)", environment: ["PATH": "/bin"]))
    }
}
