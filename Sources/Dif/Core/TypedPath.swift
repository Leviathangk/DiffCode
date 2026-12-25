import Foundation

/// What is typed or pasted into Find File… as a path (an idea of losca-lin's, PR #204): a whole one, one from the
/// project's folder, or a folder's name, with the line a compiler or a stack trace puts behind it.
struct TypedPath: Equatable {
    /// Without the line, quotes, a "./" in front and a "/" at the end; with the home folder's path for "~".
    var text: String
    var line: Int?
    /// It starts at the computer's root rather than at the project's folder.
    var isWhole = false
    /// It ends with a slash: only a folder can be meant.
    var wantsFolder = false

    init(_ raw: String, home: String = NSHomeDirectory()) {
        var text = raw.trimmingCharacters(in: .whitespaces)
        for quote in ["\"", "'", "`"] where text.count > 1 && text.hasPrefix(quote) && text.hasSuffix(quote) {
            text = String(text.dropFirst().dropLast())
        }
        (text, line) = Self.withoutLine(text)
        if text == "~" || text.hasPrefix("~/") { text = home + text.dropFirst() }
        while text.hasPrefix("./") { text = String(text.dropFirst(2)) }
        isWhole = text.hasPrefix("/")
        while text.count > 1, text.hasSuffix("/") {
            wantsFolder = true
            text.removeLast()
        }
        self.text = text
    }

    /// Splits ":42" off, and ":42:7", whose second number is the column.
    static func withoutLine(_ text: String) -> (text: String, line: Int?) {
        func split(_ text: String) -> (String, Int)? {
            guard let colon = text.lastIndex(of: ":"), let number = Int(text[text.index(after: colon)...]), number > 0 else { return nil }
            return (String(text[..<colon]), number)
        }
        guard let (rest, number) = split(text) else { return (text, nil) }
        guard let (path, line) = split(rest) else { return (rest, number) }
        return (path, line)
    }

    /// `path` without "." and "..", from the computer's root (or a drive's, on a Windows computer reached over SSH).
    static func plain(_ path: String) -> String {
        var parts: [Substring] = []
        for part in path.split(separator: "/") where part != "." {
            if part == ".." { _ = parts.popLast() } else { parts.append(part) }
        }
        return (path.hasPrefix("/") ? "/" : "") + parts.joined(separator: "/")
    }

    /// The path below `root` ("" for the root itself); nil for one that is not in it.
    static func below(_ root: String, _ path: String) -> String? {
        if path == root { return "" }
        let start = root.hasSuffix("/") ? root : root + "/"
        return path.hasPrefix(start) ? String(path.dropFirst(start.count)) : nil
    }

    // MARK: What is found

    /// Something found in a project that Find File… lists.
    struct Place: Equatable, Sendable {
        /// From the project's folder, "" for that itself.
        var path: String
        var isFolder = false
        /// Left out by `.gitignore`.
        var isIgnored = false
        /// The bytes of `path` that were typed.
        var positions: [Int] = []
    }

    /// Every folder that holds one of the files, however deep.
    static func folders(of files: [String]) -> [String] {
        var seen = Set<String>(), result: [String] = [], last: Substring = ""
        for file in files {
            guard let slash = file.lastIndex(of: "/") else { continue }
            var folder = file[..<slash]
            // Files of a folder come together.
            if folder == last { continue }
            last = folder
            while seen.insert(String(folder)).inserted {
                result.append(String(folder))
                guard let slash = folder.lastIndex(of: "/") else { break }
                folder = folder[..<slash]
            }
        }
        return result
    }

    /// Whether `path` is one of the ignored entries (`Git.listIgnored`) or in an ignored folder.
    static func isIgnored(_ path: String, by ignored: [String]) -> Bool {
        ignored.contains { $0.hasSuffix("/") ? (path + "/").hasPrefix($0) : $0 == path }
    }

    /// Finds `text` among a project's files, its folders and what git ignores in it, best first. ↩ opens what it always
    /// did, the best file, unless a path was typed or a folder's whole name.
    ///
    /// - Parameter onDisk: what is at the typed path though git lists nothing there.
    static func find(_ text: String, wantsFolder: Bool = false, isWhole: Bool = false, files: [String], folders: [String], ignored: [String] = [],
                     onDisk: Place? = nil, limit: Int = 80, isCancelled: () -> Bool = { false }) -> [Place] {
        guard !text.isEmpty else { return [Place(path: "", isFolder: true)] }
        let typed = text.lowercased(), isPath = text.contains("/") || isWhole || wantsFolder
        func name(_ path: String) -> Substring { path.lastIndex(of: "/").map { path[path.index(after: $0)...] } ?? path[...] }
        func isNamed(_ match: Fuzzy.Ranked) -> Bool {
            (match.positions.first ?? 0) >= match.path.utf8.count - name(match.path).utf8.count
        }
        let ranked = Fuzzy.rank(query: text, in: files, limit: limit, isCancelled: isCancelled)
        var found = ranked.map { Place(path: $0.path, positions: $0.positions) }
        let named = ranked.prefix(while: isNamed).count
        // A file whose name begins with what was typed stays before a folder of that very name.
        let begins = ranked.first.map { name($0.path).lowercased().hasPrefix(typed) } ?? false

        // Folders and ignored files go by their names, or by a piece of their path when one is typed.
        func others(_ paths: [String], isFolder: Bool, isIgnored: Bool, _ limit: Int) -> (whole: [Place], part: [Place]) {
            let hits = Fuzzy.rank(query: text, in: paths, limit: 200, isCancelled: isCancelled)
                .filter { text.contains("/") ? $0.path.lowercased().contains(typed) : isNamed($0) }
                .map { Place(path: $0.path, isFolder: isFolder, isIgnored: isIgnored, positions: $0.positions) }
            let isWhole = { (place: Place) in ("/" + place.path.lowercased()).hasSuffix("/" + typed) }
            return (Array(hits.filter(isWhole).prefix(limit)), Array(hits.filter { !isWhole($0) }.prefix(limit)))
        }
        let ignoredFolders = ignored.filter { $0.hasSuffix("/") }.map { String($0.dropLast()) }
        let most = wantsFolder ? 20 : 5
        let listed = others(folders, isFolder: true, isIgnored: false, most), hidden = others(ignoredFolders, isFolder: true, isIgnored: true, most)
        let hiddenFiles = others(ignored.filter { !$0.hasSuffix("/") }, isFolder: false, isIgnored: true, most)
        found += hiddenFiles.part
        found.insert(contentsOf: listed.part + hidden.part, at: wantsFolder ? 0 : min(max(named, 1), 8, found.count))
        found.insert(contentsOf: hiddenFiles.whole + listed.whole + hidden.whole, at: begins && !wantsFolder ? 1 : 0)

        // The very path that was typed is what is meant.
        let exact: Place? = if !wantsFolder, files.contains(text) { Place(path: text, positions: Array(0..<text.utf8.count)) }
            else if isPath, folders.contains(text) { Place(path: text, isFolder: true, positions: Array(0..<text.utf8.count)) }
            else if isPath, ignored.contains(text + "/") { Place(path: text, isFolder: true, isIgnored: true, positions: Array(0..<text.utf8.count)) }
            else if !wantsFolder, ignored.contains(text) { Place(path: text, isIgnored: true, positions: Array(0..<text.utf8.count)) }
            else { onDisk }
        if let exact { found.insert(exact, at: 0) }
        var seen = Set<String>()
        return found.filter { seen.insert($0.path).inserted }
    }
}
