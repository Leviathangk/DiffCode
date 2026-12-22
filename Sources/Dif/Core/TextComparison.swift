import Foundation

/// Two texts typed, pasted or read in, compared with each other (#135). Neither is in a file or a repository, and
/// nothing of them is written anywhere but the scratch files git compares, as for any other comparison.
enum TextComparison {
    /// Two empty texts, each with the one line the caret stands on.
    static func document() -> DiffDocument {
        DiffDocument(left: TextBuffer(lines: [""]), right: TextBuffer(lines: [""]), hunks: [], language: .plain)
    }

    /// What a side is called until a file is read into it.
    static func defaultTitle(_ side: Side) -> String {
        side == .left ? L("Original", "原文") : L("Changed", "修改后")
    }

    /// The differences between two texts, and what to say when there are none; nil when git could not compare them.
    /// Lines are compared as they show: a line break at the end of one text alone is the empty line it makes there.
    /// With one of them empty there is nothing to compare yet.
    static func compare(left: [String], right: [String], ignoreWhitespace: Bool) async -> (hunks: [Hunk], note: String?)? {
        func isBlank(_ lines: [String]) -> Bool { lines.count <= 1 && lines.first?.isEmpty != false }
        if isBlank(left) || isBlank(right) { return ([], nil) }
        let old = bytes(left), new = bytes(right)
        guard var hunks = await DiffLoader.computeHunks(old: old, new: new, ignoreWhitespace: ignoreWhitespace) else { return nil }
        DiffLoader.addInlineHighlights(&hunks, left: left, right: right, ignoreWhitespace: ignoreWhitespace)
        return (hunks, DiffLoader.note(hunks: hunks, old: old, new: new, ignoreWhitespace: ignoreWhitespace))
    }

    /// The lines, every one of them ended: git would take a last line that is not for one that differs.
    private static func bytes(_ lines: [String]) -> Data {
        var data = Data(capacity: lines.reduce(0) { $0 + $1.utf8.count + 1 })
        for line in lines {
            data.append(contentsOf: line.utf8)
            data.append(10)
        }
        return data
    }

    /// A text file read to be put on a side.
    struct FileText: Sendable {
        let name: String
        let text: String
        let language: LanguageSpec
    }

    /// Why a file can't be compared here, as the window says it.
    struct Refusal: Error, Equatable {
        let reason: String
    }

    /// Reads a file dropped on a side.
    static func read(_ url: URL) -> Result<FileText, Refusal> {
        let name = url.lastPathComponent
        func refused(_ reason: String) -> Result<FileText, Refusal> { .failure(Refusal(reason: reason)) }
        let unreadable = refused(L("“\(name)” could not be read", "“\(name)”无法读取"))
        guard let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .fileSizeKey]) else { return unreadable }
        if values.isDirectory == true {
            return refused(L("Drop a text file here, not a folder", "这里请拖入文本文件，不能是文件夹"))
        }
        if let size = values.fileSize, size > TextEditing.maxEditableBytes {
            return refused(L("“\(name)” is larger than 4 MB, too large to compare here", "“\(name)”超过 4 MB，太大了，无法在这里比较"))
        }
        guard let data = try? Data(contentsOf: url) else { return unreadable }
        if TextCodec.looksBinary(data) {
            return refused(L("“\(name)” is not a text file", "“\(name)”不是文本文件"))
        }
        let text = TextCodec.decode(data).replacingOccurrences(of: "\r\n", with: "\n")
        return .success(FileText(name: name, text: text, language: LanguageSpec.detect(path: name)))
    }
}
