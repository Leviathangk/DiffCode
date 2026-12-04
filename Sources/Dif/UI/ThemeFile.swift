import Foundation

// Colour schemes as files (#26): every colour DiffCode draws with, by name, for a light and a dark side. The built-in
// schemes are such files too (`themes/` at the top of the repository, the same ones the Windows and Linux builds
// read), and a file the user imports may give only some colours: the rest come from the scheme it names as its
// `base`, or DiffCode's own.
//
// The format is JSON, read leniently: comments, trailing commas and a byte order mark are allowed, unknown keys are
// skipped. Colours are `#RRGGBB` or `#RRGGBBAA` (also `#RGB` and `#RGBA`). What is read and written, and what a
// broken file is told, is the same as in `windows/crates/ui/src/theme_file.rs`.

/// One colour of a scheme, by the name theme files give it, in the order files list them.
enum ThemeSlot: String, CaseIterable, Sendable {
    case window = "ui.window"
    case sidebar = "ui.sidebar"
    case panel = "ui.panel"
    case elevated = "ui.elevated"
    case border = "ui.border"
    case hairline = "ui.hairline"
    case text = "ui.text"
    case textSecondary = "ui.textSecondary"
    case textTertiary = "ui.textTertiary"
    case accent = "ui.accent"
    case onAccent = "ui.onAccent"
    case hover = "ui.hover"
    case pressed = "ui.pressed"
    case selection = "ui.selection"
    case chip = "ui.chip"
    case warning = "ui.warning"
    case gitAdded = "git.added"
    case gitRemoved = "git.removed"
    case gitModified = "git.modified"
    case gitDeleted = "git.deleted"
    case gitRenamed = "git.renamed"
    case gitUntracked = "git.untracked"
    case gitConflicted = "git.conflicted"
    case gitIgnored = "git.ignored"
    case lane1 = "graph.lane1"
    case lane2 = "graph.lane2"
    case lane3 = "graph.lane3"
    case lane4 = "graph.lane4"
    case lane5 = "graph.lane5"
    case lane6 = "graph.lane6"
    case lane7 = "graph.lane7"
    case lane8 = "graph.lane8"
    case editorText = "editor.text"
    case lineNumber = "editor.lineNumber"
    case gutterIcon = "editor.gutterIcon"
    case editorSelection = "editor.selection"
    case searchMatch = "editor.searchMatch"
    case searchCurrent = "editor.searchCurrent"
    case currentLine = "editor.currentLine"
    case separator = "editor.separator"
    case rulerThumb = "editor.rulerThumb"
    case modifiedLine = "diff.modifiedLine"
    case modifiedWord = "diff.modifiedWord"
    case modifiedMark = "diff.modifiedMark"
    case addedLine = "diff.addedLine"
    case addedWord = "diff.addedWord"
    case addedMark = "diff.addedMark"
    case deletedLine = "diff.deletedLine"
    case deletedWord = "diff.deletedWord"
    case deletedMark = "diff.deletedMark"
    case removedLine = "diff.removedLine"
    case removedWord = "diff.removedWord"
    case removedMark = "diff.removedMark"
    case keyword = "syntax.keyword"
    case string = "syntax.string"
    case comment = "syntax.comment"
    case number = "syntax.number"
    case annotation = "syntax.annotation"
    case function = "syntax.function"
    case constant = "syntax.constant"
    case tag = "syntax.tag"
    case attribute = "syntax.attribute"
    case terminalBackground = "terminal.background"
    case terminalForeground = "terminal.foreground"
    case terminalCursor = "terminal.cursor"
    case terminalSelection = "terminal.selection"
    case ansiBlack = "terminal.ansiBlack"
    case ansiRed = "terminal.ansiRed"
    case ansiGreen = "terminal.ansiGreen"
    case ansiYellow = "terminal.ansiYellow"
    case ansiBlue = "terminal.ansiBlue"
    case ansiMagenta = "terminal.ansiMagenta"
    case ansiCyan = "terminal.ansiCyan"
    case ansiWhite = "terminal.ansiWhite"
    case ansiBrightBlack = "terminal.ansiBrightBlack"
    case ansiBrightRed = "terminal.ansiBrightRed"
    case ansiBrightGreen = "terminal.ansiBrightGreen"
    case ansiBrightYellow = "terminal.ansiBrightYellow"
    case ansiBrightBlue = "terminal.ansiBrightBlue"
    case ansiBrightMagenta = "terminal.ansiBrightMagenta"
    case ansiBrightCyan = "terminal.ansiBrightCyan"
    case ansiBrightWhite = "terminal.ansiBrightWhite"

    /// The commit graph's lanes, in order.
    static let lanes: [ThemeSlot] = [.lane1, .lane2, .lane3, .lane4, .lane5, .lane6, .lane7, .lane8]
    /// The 16 terminal colours: black, red, green, yellow, blue, magenta, cyan, white, then their bright versions.
    static let ansi: [ThemeSlot] = [.ansiBlack, .ansiRed, .ansiGreen, .ansiYellow, .ansiBlue, .ansiMagenta, .ansiCyan, .ansiWhite,
                                    .ansiBrightBlack, .ansiBrightRed, .ansiBrightGreen, .ansiBrightYellow, .ansiBrightBlue,
                                    .ansiBrightMagenta, .ansiBrightCyan, .ansiBrightWhite]
}

/// The colours of one side of a scheme, each `0xRRGGBBAA`.
struct ThemeColors: Equatable, Sendable {
    fileprivate var values: [ThemeSlot: UInt32] = [:]

    subscript(slot: ThemeSlot) -> UInt32 {
        get { values[slot] ?? 0x000000FF }
        set { values[slot] = newValue }
    }
}

/// A whole scheme: its name and both sides.
struct ThemeSpec: Equatable, Sendable {
    var name: String
    var light: ThemeColors
    var dark: ThemeColors

    func side(dark: Bool) -> ThemeColors { dark ? self.dark : light }
}

/// What a broken theme file is told, for the person who wrote it.
struct ThemeFileError: LocalizedError, Equatable {
    let message: String
    var errorDescription: String? { message }
}

// MARK: - Built-in schemes

enum BuiltinThemes {
    /// The schemes DiffCode comes with, as Settings keeps them.
    static let keys: [String] = BuiltinThemeFiles.all.map(\.key)

    /// What Settings calls a built-in scheme.
    static func title(_ key: String) -> String {
        switch key {
        case "solarized": return "Solarized"
        case "dracula": return "Dracula"
        default: return L("Default", "默认")
        }
    }

    private static let specs: [String: ThemeSpec] = {
        var specs: [String: ThemeSpec] = [:]
        for (key, text) in BuiltinThemeFiles.all {
            let file = try! ThemeFile.read(text)
            precondition(file.light.count == ThemeSlot.allCases.count && file.dark.count == ThemeSlot.allCases.count,
                         "the built-in theme \(key) gives every colour")
            specs[key] = ThemeSpec(name: file.name ?? key, light: ThemeColors(values: file.light), dark: ThemeColors(values: file.dark))
        }
        return specs
    }()

    /// A built-in scheme by its key; nil for any other key.
    static func spec(_ key: String) -> ThemeSpec? { specs[key] }

    /// DiffCode's own scheme, what anything unknown falls back to.
    static var standard: ThemeSpec { specs["default"]! }
}

// MARK: - Reading

/// What a theme file says, before the colours it leaves out are filled in.
struct ThemeFile: Equatable {
    var name: String?
    /// The built-in scheme the colours it leaves out come from.
    var base: String?
    var light: [ThemeSlot: UInt32] = [:]
    var dark: [ThemeSlot: UInt32] = [:]

    /// Reads a theme file. The error says what is wrong, for the person who wrote it.
    static func read(_ text: String) throws -> ThemeFile {
        var scalars = Array(text.unicodeScalars)
        if scalars.first == "\u{FEFF}" { scalars.removeFirst() }
        var reader = JSONReader(scalars)
        guard case .object(let top) = try reader.document() else { throw notATheme }
        var file = ThemeFile()
        for (key, value) in top {
            switch (key, value) {
            case ("name", .string(let name)):
                let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
                file.name = name.isEmpty ? nil : name
            case ("base", .string(let base)):
                guard BuiltinThemes.keys.contains(base) else {
                    throw ThemeFileError(message: L("\"base\" is \"\(base)\": it can be \"default\", \"solarized\" or \"dracula\".",
                                                    "“base”是“\(base)”：只能是 \"default\"、\"solarized\" 或 \"dracula\"。"))
                }
                file.base = base
            case ("light", .object(let entries)), ("dark", .object(let entries)):
                for (name, value) in entries {
                    guard let slot = ThemeSlot(rawValue: name) else { continue }
                    guard case .string(let text) = value, let rgba = parseColor(text) else {
                        throw ThemeFileError(message: L("\"\(key)\" › \"\(name)\" isn't a color: write it as #RRGGBB or #RRGGBBAA.",
                                                        "“\(key)”中的“\(name)”不是颜色：请写成 #RRGGBB 或 #RRGGBBAA。"))
                    }
                    if key == "light" { file.light[slot] = rgba } else { file.dark[slot] = rgba }
                }
            case ("light", _), ("dark", _):
                throw ThemeFileError(message: L("\"\(key)\" should be an object of colors.", "“\(key)”应该是一组颜色（一个对象）。"))
            default:
                break
            }
        }
        if file.light.isEmpty && file.dark.isEmpty { throw notATheme }
        return file
    }

    /// The whole scheme: the colours the file gives, and its base's for the rest. Named after the file when the file
    /// has no name of its own.
    func resolve(fallbackName: String) -> ThemeSpec {
        var spec = base.flatMap(BuiltinThemes.spec) ?? BuiltinThemes.standard
        spec.name = name ?? fallbackName
        for (slot, rgba) in light { spec.light[slot] = rgba }
        for (slot, rgba) in dark { spec.dark[slot] = rgba }
        return spec
    }

    private static var notATheme: ThemeFileError {
        ThemeFileError(message: L("This isn't a DiffCode theme: it has no \"light\" or \"dark\" colors DiffCode knows.",
                                  "这不是 DiffCode 的主题文件：里面没有 DiffCode 认识的 “light” 或 “dark” 颜色。"))
    }

    /// `#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA`, as `0xRRGGBBAA`.
    static func parseColor(_ text: String) -> UInt32? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("#") else { return nil }
        let hex = trimmed.dropFirst()
        guard !hex.isEmpty, hex.allSatisfy(\.isHexDigit), hex.allSatisfy(\.isASCII), let value = UInt32(hex, radix: 16) else { return nil }
        func double(_ v: UInt32) -> UInt32 { v * 0x11 }
        switch hex.count {
        case 3: return double(value >> 8) << 24 | double((value >> 4) & 0xF) << 16 | double(value & 0xF) << 8 | 0xFF
        case 4: return double(value >> 12) << 24 | double((value >> 8) & 0xF) << 16 | double((value >> 4) & 0xF) << 8 | double(value & 0xF)
        case 6: return value << 8 | 0xFF
        case 8: return value
        default: return nil
        }
    }

    /// `#RRGGBB`, or `#RRGGBBAA` when it is not opaque.
    static func formatColor(_ rgba: UInt32) -> String {
        rgba & 0xFF == 0xFF ? String(format: "#%06X", rgba >> 8) : String(format: "#%08X", rgba)
    }

    // MARK: Writing

    /// The whole scheme as a theme file: every colour, both sides, in `ThemeSlot` order (the built-in files are written
    /// this way too, so exporting one gives that very file).
    static func write(_ spec: ThemeSpec) -> String {
        var out = "{\n  \"name\": \(jsonString(spec.name)),\n"
        let slots = ThemeSlot.allCases
        for (title, colors, last) in [("light", spec.light, false), ("dark", spec.dark, true)] {
            out += "  \"\(title)\": {\n"
            for (i, slot) in slots.enumerated() {
                out += "    \"\(slot.rawValue)\": \"\(formatColor(colors[slot]))\"\(i + 1 < slots.count ? "," : "")\n"
            }
            out += last ? "  }\n" : "  },\n"
        }
        return out + "}\n"
    }

    static func jsonString(_ text: String) -> String {
        var out = "\""
        for scalar in text.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            case _ where scalar.value < 0x20: out += String(format: "\\u%04x", scalar.value)
            default: out.unicodeScalars.append(scalar)
            }
        }
        return out + "\""
    }

    /// A file name for a scheme called `name`: without the characters Windows refuses, never empty.
    static func fileStem(_ name: String) -> String {
        let refused = Set("<>:\"/\\|?*".unicodeScalars)
        var cleaned = String.UnicodeScalarView()
        for scalar in name.unicodeScalars {
            cleaned.append(scalar.properties.generalCategory == .control || refused.contains(scalar) ? "-" : scalar)
        }
        let trimmed = String(cleaned).trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "."))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let stem = String(String.UnicodeScalarView(trimmed.unicodeScalars.prefix(64)))
        return stem.isEmpty ? "Theme" : stem
    }
}

// MARK: - JSON

/// A JSON value. Objects keep their keys in order.
enum JSONValue: Equatable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([(String, JSONValue)])

    static func == (a: JSONValue, b: JSONValue) -> Bool {
        switch (a, b) {
        case (.null, .null): return true
        case let (.bool(x), .bool(y)): return x == y
        case let (.number(x), .number(y)): return x == y
        case let (.string(x), .string(y)): return x == y
        case let (.array(x), .array(y)): return x == y
        case let (.object(x), .object(y)): return x.count == y.count && zip(x, y).allSatisfy { $0.0 == $1.0 && $0.1 == $1.1 }
        default: return false
        }
    }
}

/// A small JSON reader that also takes `//` and `/* */` comments and trailing commas, as hand-edited files have them.
/// It reads Unicode scalars, so a column counts characters the way the Windows and Linux reader does.
struct JSONReader {
    private let text: [Unicode.Scalar]
    private var at = 0

    init(_ text: [Unicode.Scalar]) { self.text = text }
    init(_ text: String) { self.init(Array(text.unicodeScalars)) }

    mutating func document() throws -> JSONValue {
        let value = try self.value(depth: 0)
        try space()
        if at < text.count { throw error(L("more text after the end", "结尾后还有多余的内容")) }
        return value
    }

    private func error(_ what: String) -> ThemeFileError {
        let before = text[..<min(at, text.count)]
        let line = before.filter { $0 == "\n" }.count + 1
        let column = before.count - ((before.lastIndex(of: "\n")).map { $0 + 1 } ?? 0) + 1
        return ThemeFileError(message: L("Not valid JSON (line \(line), column \(column)): \(what).",
                                         "不是有效的 JSON（第 \(line) 行第 \(column) 列）：\(what)。"))
    }

    private func peek(_ offset: Int = 0) -> Unicode.Scalar? { at + offset < text.count ? text[at + offset] : nil }

    private func starts(with word: String) -> Bool {
        let scalars = Array(word.unicodeScalars)
        return at + scalars.count <= text.count && Array(text[at..<at + scalars.count]) == scalars
    }

    /// Skips white space and comments.
    private mutating func space() throws {
        while let c = peek() {
            switch c {
            case " ", "\t", "\n", "\r":
                at += 1
            case "/" where peek(1) == "/":
                while let c = peek(), c != "\n" { at += 1 }
            case "/" where peek(1) == "*":
                guard let end = (at + 2..<max(at + 2, text.count - 1)).first(where: { text[$0] == "*" && text[$0 + 1] == "/" }) else {
                    throw error(L("a comment that never ends", "注释没有结束"))
                }
                at = end + 2
            default:
                return
            }
        }
    }

    private mutating func value(depth: Int) throws -> JSONValue {
        if depth > 64 { throw error(L("nested too deeply", "嵌套太深")) }
        try space()
        guard let c = peek() else { throw error(L("unexpected end", "意外结束")) }
        switch c {
        case "{": return try object(depth: depth)
        case "[": return try array(depth: depth)
        case "\"": return .string(try string())
        case "t" where starts(with: "true"):
            at += 4
            return .bool(true)
        case "f" where starts(with: "false"):
            at += 5
            return .bool(false)
        case "n" where starts(with: "null"):
            at += 4
            return .null
        case "-", "0"..."9": return try number()
        default: throw error(L("unexpected character", "意外的字符"))
        }
    }

    private mutating func object(depth: Int) throws -> JSONValue {
        at += 1
        var entries: [(String, JSONValue)] = []
        while true {
            try space()
            switch peek() {
            case "}":
                at += 1
                return .object(entries)
            case "\"":
                break
            default:
                throw error(L("expected a quoted key or }", "这里应该是带引号的键或 }"))
            }
            let key = try string()
            try space()
            guard peek() == ":" else { throw error(L("expected :", "这里应该是 :")) }
            at += 1
            entries.append((key, try value(depth: depth + 1)))
            try space()
            switch peek() {
            case ",": at += 1
            case "}": break
            default: throw error(L("expected , or }", "这里应该是 , 或 }"))
            }
        }
    }

    private mutating func array(depth: Int) throws -> JSONValue {
        at += 1
        var items: [JSONValue] = []
        while true {
            try space()
            if peek() == "]" {
                at += 1
                return .array(items)
            }
            items.append(try value(depth: depth + 1))
            try space()
            switch peek() {
            case ",": at += 1
            case "]": break
            default: throw error(L("expected , or ]", "这里应该是 , 或 ]"))
            }
        }
    }

    private mutating func string() throws -> String {
        at += 1
        var out = String.UnicodeScalarView()
        while true {
            guard let c = peek() else { throw error(L("a string that never ends", "字符串没有结束")) }
            at += 1
            switch c {
            case "\"":
                return String(out)
            case "\\":
                guard let e = peek() else { throw error(L("a string that never ends", "字符串没有结束")) }
                at += 1
                switch e {
                case "\"": out.append("\"")
                case "\\": out.append("\\")
                case "/": out.append("/")
                case "b": out.append("\u{8}")
                case "f": out.append("\u{C}")
                case "n": out.append("\n")
                case "r": out.append("\r")
                case "t": out.append("\t")
                case "u":
                    let high = try hex4()
                    var code = high
                    if (0xD800..<0xDC00).contains(high) && peek() == "\\" && peek(1) == "u" {
                        at += 2
                        let low = try hex4()
                        code = 0x10000 + ((high - 0xD800) << 10) + ((low &- 0xDC00) & 0x3FF)
                    }
                    out.append(Unicode.Scalar(code) ?? "\u{FFFD}")
                default:
                    throw error(L("an unknown escape", "未知的转义"))
                }
            case _ where c.value < 0x20:
                throw error(L("a line break inside a string", "字符串里有换行"))
            default:
                out.append(c)
            }
        }
    }

    private mutating func hex4() throws -> UInt32 {
        guard at + 4 <= text.count, text[at..<at + 4].allSatisfy({ $0.properties.isASCIIHexDigit }),
              let value = UInt32(String(String.UnicodeScalarView(text[at..<at + 4])), radix: 16) else {
            throw error(L("expected four hex digits", "这里应该是四位十六进制数"))
        }
        at += 4
        return value
    }

    private mutating func number() throws -> JSONValue {
        let start = at
        while let c = peek(), "-+.eE0123456789".unicodeScalars.contains(c) { at += 1 }
        guard let value = Double(String(String.UnicodeScalarView(text[start..<at]))) else { throw error(L("not a number", "不是数字")) }
        return .number(value)
    }
}
