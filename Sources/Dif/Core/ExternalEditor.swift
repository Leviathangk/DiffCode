import Foundation

/// An editor or IDE that DiffCode opens a file in, at a line (F4): a name for the menus and a command to run.
struct ExternalEditor: Equatable, Hashable {
    var name: String
    /// The program and its arguments, with `{file}`, `{line}` and `{column}` where the place to open goes.
    var command: String
}

enum EditorCommand {
    /// Splits `template` into words as a POSIX shell would: whitespace between words, '…' and "…" quote, and a
    /// backslash escapes the next character outside single quotes. Then fills `{file}`, `{line}` and `{column}` into
    /// each word, so a path with spaces stays one argument. Nil when a quote is left open or there is no program.
    static func arguments(_ template: String, file: String, line: Int, column: Int) -> [String]? {
        guard let words = split(template), let program = words.first, !program.isEmpty else { return nil }
        return words.map {
            $0.replacingOccurrences(of: "{file}", with: file)
                .replacingOccurrences(of: "{line}", with: String(line))
                .replacingOccurrences(of: "{column}", with: String(column))
        }
    }

    /// `arguments` for a whole folder, to open a project rather than a file at a line: `{file}` becomes the folder,
    /// and the place goes, with whatever asks for it. A word that is only `{line}` or `{column}` goes with the option
    /// before it ("--line {line}"); one with more in it ("+{line}", "--line={line}") goes alone; the word with the
    /// file keeps the file ("{file}:{line}:{column}"), and loses VS Code's "--goto" (or "-g") in front of it.
    static func folderArguments(_ template: String, folder: String) -> [String]? {
        guard let words = split(template), let program = words.first, !program.isEmpty else { return nil }
        var result = [program]
        for word in words.dropFirst() {
            if word.contains("{file}") {
                if result.count > 1, result.last == "--goto" || result.last == "-g" { result.removeLast() }
                result.append(withoutPlace(word).replacingOccurrences(of: "{file}", with: folder))
            } else if word == "{line}" || word == "{column}" {
                if result.count > 1, result.last?.hasPrefix("-") == true { result.removeLast() }
            } else if !word.contains("{line}"), !word.contains("{column}") {
                result.append(word)
            }
        }
        return result
    }

    /// `word` without `{line}` and `{column}`, and without the mark before each (":" in "{file}:{line}:{column}").
    private static func withoutPlace(_ word: String) -> String {
        var text = word
        for placeholder in ["{line}", "{column}"] {
            while let range = text.range(of: placeholder) {
                var start = range.lowerBound
                if start > text.startIndex, ":+#,".contains(text[text.index(before: start)]) {
                    start = text.index(before: start)
                }
                text.removeSubrange(start..<range.upperBound)
            }
        }
        return text
    }

    static func split(_ text: String) -> [String]? {
        var words: [String] = []
        var word = ""
        var inWord = false
        var quote: Character?
        var escaped = false
        for c in text {
            if escaped {
                word.append(c)
                escaped = false
            } else if quote == "'" {
                if c == "'" { quote = nil } else { word.append(c) }
            } else if c == "\\" {
                escaped = true
                inWord = true
            } else if quote == "\"" {
                if c == "\"" { quote = nil } else { word.append(c) }
            } else if c == "'" || c == "\"" {
                quote = c
                inWord = true
            } else if c.isWhitespace {
                if inWord { words.append(word) }
                word = ""
                inWord = false
            } else {
                word.append(c)
                inWord = true
            }
        }
        guard quote == nil, !escaped else { return nil }
        if inWord { words.append(word) }
        return words
    }

    /// Quotes `text` as one word of a command, the way `split` reads it back.
    static func quote(_ text: String) -> String {
        let plain = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_./-+@:,%={}")
        if !text.isEmpty, text.unicodeScalars.allSatisfy(plain.contains) { return text }
        return "'" + text.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    /// Why `template` cannot be used, for the field that edits it; nil when it can.
    static func problem(_ template: String) -> String? {
        let text = template.trimmingCharacters(in: .whitespaces)
        if text.isEmpty { return L("Type a command", "请输入命令") }
        guard let words = split(text), !words.isEmpty else { return L("A quote is not closed", "有引号没有闭合") }
        guard text.contains("{file}") else { return L("Put {file} where the file goes", "在放文件路径的位置写上 {file}") }
        return nil
    }

    /// A name for an editor the user typed the command of: the app it opens, or else the program it runs.
    static func name(of command: String) -> String {
        guard let words = split(command), let program = words.first else { return command }
        if let app = words.first(where: { $0.hasSuffix(".app") }) {
            return ((app as NSString).lastPathComponent as NSString).deletingPathExtension
        }
        return (program as NSString).lastPathComponent
    }

    /// Where the editor a command runs is installed, to tell editors apart in a list: its app, or its program.
    static func location(of command: String) -> String {
        guard let words = split(command), let program = words.first else { return "" }
        if let app = words.first(where: { $0.hasSuffix(".app") }) { return app }
        if let range = program.range(of: ".app/") { return String(program[..<range.lowerBound]) + ".app" }
        return program
    }

    /// What a command looks like, for the field's placeholder.
    static let example = "goland --line {line} --column {column} {file}"
}

/// Editors installed on this Mac, found by what their app bundles hold rather than by their names, so every JetBrains
/// IDE and every editor built from VS Code is found, under the name it gives itself.
enum EditorDetection {
    static var searchFolders: [URL] {
        let home = FileManager.default.homeDirectoryForCurrentUser
        return [
            URL(fileURLWithPath: "/Applications"),
            home.appendingPathComponent("Applications"),
            // Where the JetBrains Toolbox App kept its IDEs before version 2.
            home.appendingPathComponent("Library/Application Support/JetBrains/Toolbox/apps"),
        ]
    }

    static func installed(in folders: [URL] = searchFolders) -> [ExternalEditor] {
        var found: [ExternalEditor] = []
        for app in folders.flatMap({ apps(in: $0, depth: 4) }) {
            if let editor = editor(for: app), !found.contains(where: { $0.command == editor.command }) {
                found.append(editor)
            }
        }
        // Several versions of one IDE side by side keep the folder they are in, so they can be told apart.
        let names = Dictionary(grouping: found, by: \.name)
        return found.map { editor in
            guard names[editor.name, default: []].count > 1,
                  let app = EditorCommand.split(editor.command)?.first(where: { $0.hasSuffix(".app") }) else { return editor }
            return ExternalEditor(name: "\(editor.name) (\((app as NSString).deletingLastPathComponent))", command: editor.command)
        }
        .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// App bundles in `folder`, and in the folders inside it that are not apps, `depth` levels down.
    private static func apps(in folder: URL, depth: Int) -> [URL] {
        guard depth > 0, let items = try? FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.isDirectoryKey], options: [.skipsHiddenFiles]) else { return [] }
        return items.flatMap { item -> [URL] in
            if item.pathExtension == "app" { return [item] }
            guard (try? item.resourceValues(forKeys: [.isDirectoryKey]))?.isDirectory == true else { return [] }
            return apps(in: item, depth: depth - 1)
        }
    }

    /// How to open a file at a line in `app`, if it is an editor DiffCode knows how to drive.
    static func editor(for app: URL) -> ExternalEditor? {
        let fm = FileManager.default
        let contents = app.appendingPathComponent("Contents")
        let name = app.deletingPathExtension().lastPathComponent
        let q = EditorCommand.quote
        // A JetBrains IDE: its launcher hands `--line` and `--column` to the IDE that is already running.
        let productInfo = contents.appendingPathComponent("Resources/product-info.json")
        if fm.fileExists(atPath: productInfo.path) {
            let title = jsonString(productInfo, "name") ?? name
            return ExternalEditor(name: title, command: "/usr/bin/open -na \(q(app.path)) --args --line {line} --column {column} {file}")
        }
        // VS Code and the editors built from it carry its command-line tool, named after the application.
        let product = contents.appendingPathComponent("Resources/app/product.json")
        if let tool = jsonString(product, "applicationName") {
            let cli = contents.appendingPathComponent("Resources/app/bin/\(tool)")
            if fm.isExecutableFile(atPath: cli.path) {
                let title = jsonString(product, "nameLong") ?? name
                return ExternalEditor(name: title, command: "\(q(cli.path)) --goto {file}:{line}:{column}")
            }
        }
        let bundleID = Bundle(url: app)?.bundleIdentifier ?? ""
        if bundleID.hasPrefix("dev.zed.Zed") {
            let cli = contents.appendingPathComponent("MacOS/cli")
            if fm.isExecutableFile(atPath: cli.path) {
                return ExternalEditor(name: name, command: "\(q(cli.path)) {file}:{line}:{column}")
            }
        }
        let subl = contents.appendingPathComponent("SharedSupport/bin/subl")
        if fm.isExecutableFile(atPath: subl.path) {
            return ExternalEditor(name: name, command: "\(q(subl.path)) {file}:{line}:{column}")
        }
        if bundleID == "com.apple.dt.Xcode", fm.isExecutableFile(atPath: "/usr/bin/xed") {
            return ExternalEditor(name: name, command: "/usr/bin/xed --line {line} {file}")
        }
        return nil
    }

    private static func jsonString(_ file: URL, _ key: String) -> String? {
        guard let data = try? Data(contentsOf: file),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let value = object[key] as? String, !value.isEmpty else { return nil }
        return value
    }
}
