import Foundation

/// Two texts typed, pasted or read in, compared with each other (#135), or two files (#174). Nothing of them is written
/// anywhere but the scratch files git compares, as for any other comparison: a file read in stays as it is.
enum TextComparison {
    /// Two empty texts, each with the one line the caret stands on.
    static func document() -> DiffDocument {
        DiffDocument(left: TextBuffer(lines: [""]), right: TextBuffer(lines: [""]), hunks: [], language: .plain)
    }

    /// What a side is called until a file is read into it.
    static func defaultTitle(_ side: Side) -> String {
        side == .left ? L("Original", "原文") : L("Changed", "修改后")
    }

    /// What the two files are called over the sides: each by its name, or, where both have the same (the settings of two
    /// projects, #174), from the first folder that tells them apart.
    static func titles(_ files: [URL?]) -> [String?] {
        // On two computers (#197), the one it is on tells a file there from the other: the paths are often the same.
        if files.contains(where: { $0?.isSSH == true }), files.count == 2, files[0]?.sshTarget != files[1]?.sshTarget {
            return files.map { file in file.map { $0.isSSH ? ComparedFiles.label($0) : $0.lastPathComponent } }
        }
        guard files.count == 2, let left = files[0], let right = files[1], left != right,
              left.lastPathComponent == right.lastPathComponent else { return files.map { $0?.lastPathComponent } }
        let parts = [left.pathComponents, right.pathComponents]
        let same = zip(parts[0], parts[1]).prefix { $0 == $1 }.count
        // One is right in the folder both are in: that folder is named too.
        let from = same + 1 >= min(parts[0].count, parts[1].count) ? max(0, same - 1) : same
        return parts.map { NSString.path(withComponents: Array($0[from...])) }
    }

    /// The differences between two texts, and what to say when there are none; nil when git could not compare them.
    /// Lines are compared as they show: a line break at the end of one text alone is the empty line it makes there.
    /// With one of them empty there is nothing to compare yet, unless both are files: an empty file is one.
    static func compare(left: [String], right: [String], ignoreWhitespace: Bool, bothFiles: Bool = false) async -> (hunks: [Hunk], note: String?)? {
        func isBlank(_ lines: [String]) -> Bool { lines.count <= 1 && lines.first?.isEmpty != false }
        if !bothFiles, isBlank(left) || isBlank(right) { return ([], nil) }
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
        let url: URL
        let text: String
        let language: LanguageSpec
        /// How the file was on disk just before it was read.
        let state: FileState?
        /// How its lines end, which the text does not show.
        let file: SideFile
        /// Of its bytes: two files whose text is the same can still differ in them.
        let bytes: Int
    }

    /// Enough of a file's state on disk to tell whether it was written since.
    enum FileState: Equatable, Sendable {
        case here(size: Int64, seconds: Int, nanoseconds: Int)
        /// On another computer: what `cksum` says of it.
        case there(String)

        init?(_ url: URL) {
            var info = stat()
            guard stat(url.path, &info) == 0 else { return nil }
            self = .here(size: info.st_size, seconds: info.st_mtimespec.tv_sec, nanoseconds: info.st_mtimespec.tv_nsec)
        }
    }

    /// Of all the bytes: a `Data`'s own hash looks at the first few only.
    private static func hash(_ data: Data) -> Int {
        var hasher = Hasher()
        data.withUnsafeBytes { hasher.combine(bytes: $0) }
        return hasher.finalize()
    }

    /// Why a file can't be compared here, as the window says it.
    struct Refusal: Error, Equatable {
        let reason: String
        /// The computer it is on could not be reached.
        var unreachable: SSHTarget?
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
        let state = FileState(url)
        guard let data = try? Data(contentsOf: url) else { return unreadable }
        return text(of: url, data, state: state)
    }

    private static func text(of url: URL, _ data: Data, state: FileState?) -> Result<FileText, Refusal> {
        let name = url.lastPathComponent
        if TextCodec.looksBinary(data) {
            return .failure(Refusal(reason: L("“\(name)” is not a text file", "“\(name)”不是文本文件")))
        }
        let text = TextCodec.decode(data).replacingOccurrences(of: "\r\n", with: "\n")
        return .success(FileText(url: url, text: text, language: LanguageSpec.detect(path: name), state: state, file: SideFile(data), bytes: hash(data)))
    }

    /// `read`, for a file on this Mac or on another computer (#197).
    static func fetch(_ url: URL) async -> Result<FileText, Refusal> {
        guard let place = SSHLocation(url) else { return read(url) }
        return await fetch(url, at: place, unless: nil) ?? .failure(Refusal(reason: L("The file could not be read.", "无法读取这个文件。")))
    }

    /// The file as it is now, if it was written since `state`; nil when it was not, or cannot be read any more.
    static func fetchIfWritten(_ url: URL, since state: FileState?) async -> FileText? {
        if let place = SSHLocation(url) {
            guard case .there(let sum)? = state else { return nil }
            return try? await fetch(url, at: place, unless: sum)?.get()
        }
        guard let now = FileState(url), now != state else { return nil }
        return try? read(url).get()
    }

    /// One command there: what `cksum` says of the file, then the file. nil when that is `sum` still.
    private static func fetch(_ url: URL, at place: SSHLocation, unless sum: String?) async -> Result<FileText, Refusal>? {
        let name = url.lastPathComponent, computer = place.target.label
        func refused(_ reason: String) -> Result<FileText, Refusal> { .failure(Refusal(reason: reason)) }
        // What cannot be seen is told from what is not there: the nearest folder in sight lets nobody in.
        let script = """
        f=\(place.shellWord)
        if [ ! -e "$f" ]; then
          d=$f; while d=$(dirname -- "$d"); [ ! -d "$d" ] && [ "$d" != / ] && [ "$d" != . ]; do :; done
          [ -x "$d" ] || exit 5
          exit 3
        fi
        [ -d "$f" ] && exit 4
        [ -f "$f" ] || exit 7
        [ -r "$f" ] || exit 5
        [ "$(wc -c <"$f" | tr -d ' ')" -le \(TextEditing.maxEditableBytes) ] || exit 6
        c=$(cksum <"$f") || exit 5
        [ "$c" = \(SSH.quote(sum ?? "")) ] && exit 9
        printf '%s\\n' "$c"
        cat -- "$f"
        """
        let reply: SSHReply
        do { reply = try await SSH.run(script, on: place.target) } catch {
            return .failure(Refusal(reason: error.localizedDescription, unreachable: place.target))
        }
        switch reply.status {
        case 0: break
        case 9: return nil
        case 3: return refused(L("There is no such file on \(computer).", "\(computer) 上没有这个文件。"))
        case 4: return refused(L("It is a folder. Folders can only be compared on this computer.", "这是文件夹。只有本机上的文件夹能比较。"))
        case 5: return refused(L("No permission to read it on \(computer).", "在 \(computer) 上没有权限读取这个文件。"))
        case 6: return refused(L("“\(name)” is larger than 4 MB, too large to compare here", "“\(name)”超过 4 MB，太大了，无法在这里比较"))
        case 7: return refused(L("“\(name)” is not a text file", "“\(name)”不是文本文件"))
        default: return refused(reply.errorText.isEmpty ? L("The file could not be read.", "无法读取这个文件。") : reply.errorText)
        }
        guard let end = reply.output.firstIndex(of: 10) else { return refused(L("The file could not be read.", "无法读取这个文件。")) }
        let said = String(decoding: reply.output[..<end], as: UTF8.self)
        return text(of: url, Data(reply.output[reply.output.index(after: end)...]), state: .there(said))
    }
}
