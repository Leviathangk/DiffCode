import Foundation

/// A list of folders, one to a line, as another program keeps it or a file manager copies it (#227).
enum PathList {
    /// One line of the list.
    struct Line: Equatable {
        /// As it was written, without the spaces around it.
        var text: String
        /// What it names; nil when that is no whole path of this Mac.
        var url: URL?
    }

    /// The lines of `text` that hold something, each place once.
    static func parse(_ text: String) -> [Line] {
        var lines: [Line] = []
        var seen = Set<String>()
        for line in text.split(whereSeparator: \.isNewline) {
            let text = line.trimmingCharacters(in: .whitespaces.union(CharacterSet(charactersIn: "\u{feff}")))
            guard !text.isEmpty else { continue }
            let url = ComparedFiles.parse(text).flatMap { $0.isFileURL ? $0 : nil }
            if seen.insert(url?.path ?? text).inserted { lines.append(Line(text: text, url: url)) }
        }
        return lines
    }
}
