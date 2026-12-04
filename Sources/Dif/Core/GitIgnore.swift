import Foundation

/// Lines for `.gitignore` or `.git/info/exclude`, written when files git does not track are added to one of them from
/// a right-click.
enum GitIgnore {
    /// The line that leaves out exactly `path` (relative to the repository's folder): anchored with a leading slash, so
    /// a file of the same name in another folder stays; a folder ends in a slash; the characters patterns treat as
    /// wildcards, and trailing spaces, are escaped.
    static func pattern(for path: String, isDirectory: Bool) -> String {
        var escaped = ""
        for character in path {
            if "\\*?[".contains(character) { escaped.append("\\") }
            escaped.append(character)
        }
        // git drops spaces at the end of a line unless each is escaped.
        let spaces = escaped.reversed().prefix { $0 == " " }.count
        if spaces > 0 { escaped = String(escaped.dropLast(spaces)) + String(repeating: "\\ ", count: spaces) }
        return "/" + escaped + (isDirectory ? "/" : "")
    }

    /// `data` with each of `patterns` it does not have yet on a line of its own at the end, in the file's own line
    /// endings; its bytes before that are left as they were. nil when it already has every one of them.
    static func appending(_ patterns: [String], to data: Data) -> Data? {
        let text = String(decoding: data, as: UTF8.self)
        var seen = Set(text.components(separatedBy: .newlines))
        let missing = patterns.filter { seen.insert($0).inserted }
        guard !missing.isEmpty else { return nil }
        let newline = text.contains("\r\n") ? "\r\n" : "\n"
        var result = data
        if let last = data.last, last != 0x0A { result.append(contentsOf: newline.utf8) }
        for pattern in missing { result.append(contentsOf: (pattern + newline).utf8) }
        return result
    }
}
