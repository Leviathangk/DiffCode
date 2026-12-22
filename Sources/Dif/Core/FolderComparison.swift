import Foundation

/// Two folders compared with each other, file by file (#146): what differs, and what only one of them has. Both are
/// only read.
enum FolderComparison {
    struct Outcome: Equatable, Sendable {
        /// `.modified` is in both and not the same, `.deleted` only on the left, `.added` only on the right.
        var changes: [FileChange] = []
        var same = 0
        /// Files and whole folders git leaves out, which were not compared.
        var ignored = 0
        /// Files and folders that could not be read: nothing is known of them.
        var unreadable: [String] = []
        /// There were more differences than are listed.
        var isCut = false
    }

    struct Options: Sendable {
        /// Files whose text differs in white space alone are the same.
        var ignoreWhitespace = false
        /// What git leaves out is compared too.
        var includeIgnored = false
        var limit = 50_000
    }

    /// Never compared: what version control and the system keep for themselves.
    static let neverCompared: Set<String> = [".git", ".svn", ".hg", ".DS_Store", "Thumbs.db"]

    /// - Parameter progress: how many of the files that have to be read have been, now and then, on any thread.
    /// - Returns: nil when it was cancelled.
    static func compare(left: URL, right: URL, options: Options = Options(),
                        progress: @escaping @Sendable (_ done: Int, _ total: Int) -> Void = { _, _ in }) async -> Outcome? {
        var outcome = Outcome()
        /// In both, and to be read to tell.
        var pairs: [Pair] = []
        let start = [left, right]
        var folders = [Folder(path: "", sides: [await Place(root: left, options), await Place(root: right, options)])]
        while let folder = folders.popLast() {
            guard !Task.isCancelled else { return nil }
            var places = folder.sides
            var listed: [[String: Entry]] = [[:], [:]]
            for side in 0..<2 {
                guard let place = places[side] else { continue }
                guard let entries = entries(of: start[side].path + slash(folder.path)) else {
                    outcome.unreadable.append(folder.path.isEmpty ? start[side].lastPathComponent : folder.path)
                    places[side] = nil
                    continue
                }
                listed[side] = entries
                // A repository inside: git answers for what is in it there.
                if !options.includeIgnored, !folder.path.isEmpty, !place.isIgnored, entries[".git"] != nil {
                    places[side]?.list = await IgnoreList(of: start[side].appendingPathComponent(folder.path), at: folder.path)
                }
            }
            // One that could not be read says nothing of what the other has.
            guard zip(places, folder.sides).allSatisfy({ ($0 == nil) == ($1 == nil) }) else { continue }
            for name in Set(listed[0].keys).union(listed[1].keys) where !neverCompared.contains(name) {
                let path = folder.path.isEmpty ? name : folder.path + "/" + name
                let found = [listed[0][name], listed[1][name]]
                let ignored = (0..<2).map { side in found[side].flatMap { places[side]?.ignores(path, isFolder: $0.kind == .folder) } }
                // Left out where git says so, unless the other side has it and git there does not.
                if ignored.contains(true), !ignored.contains(false) {
                    outcome.ignored += 1
                    continue
                }
                let inside = (0..<2).map { side -> Place? in
                    guard found[side]?.kind == .folder, let place = places[side] else { return nil }
                    return Place(list: place.list, isIgnored: ignored[side] == true)
                }
                if inside.contains(where: { $0 != nil }) { folders.append(Folder(path: path, sides: inside)) }
                let files = found.map { $0?.kind == .folder ? nil : $0 }
                switch (files[0], files[1]) {
                case (let a?, let b?):
                    if a.kind != b.kind {
                        outcome.changes.append(FileChange(path: path, kind: .modified))
                    } else if a.kind == .file, a.size == b.size || options.ignoreWhitespace {
                        pairs.append(Pair(path: path, sizes: (a.size, b.size)))
                    } else if a.kind == .link, a.target == b.target {
                        outcome.same += 1
                    } else {
                        outcome.changes.append(FileChange(path: path, kind: .modified))
                    }
                case (_?, nil): outcome.changes.append(FileChange(path: path, kind: .deleted))
                case (nil, _?): outcome.changes.append(FileChange(path: path, kind: .added))
                case (nil, nil): break
                }
            }
        }
        guard let read = await read(pairs, left: left.path, right: right.path, ignoreWhitespace: options.ignoreWhitespace, progress) else { return nil }
        for (pair, verdict) in zip(pairs, read) {
            switch verdict {
            case .same: outcome.same += 1
            case .different: outcome.changes.append(FileChange(path: pair.path, kind: .modified))
            case .unreadable: outcome.unreadable.append(pair.path)
            }
        }
        outcome.changes.sort { $0.path < $1.path }
        outcome.unreadable.sort()
        if outcome.changes.count > options.limit {
            outcome.changes.removeSubrange(options.limit...)
            outcome.isCut = true
        }
        return outcome
    }

    private static func slash(_ path: String) -> String { path.isEmpty ? "" : "/" + path }

    /// What to call the two where there is no room for their paths: their own names, with as many of the folders they
    /// are in as it takes to tell one from the other ("old/shop" and "new/shop").
    static func names(_ left: String, _ right: String) -> (String, String) {
        let a = left.split(separator: "/"), b = right.split(separator: "/")
        var count = 1
        while count < max(a.count, b.count), a.suffix(count).elementsEqual(b.suffix(count)) { count += 1 }
        return (a.suffix(count).joined(separator: "/"), b.suffix(count).joined(separator: "/"))
    }

    // MARK: What git leaves out

    /// A folder still to go through: its path in both, and each side that has it.
    private struct Folder {
        var path: String
        var sides: [Place?]
    }

    private struct Place {
        /// Nil outside any repository, where nothing is left out.
        var list: IgnoreList?
        var isIgnored = false

        init(list: IgnoreList?, isIgnored: Bool) { (self.list, self.isIgnored) = (list, isIgnored) }

        init(root: URL, _ options: Options) async { list = options.includeIgnored ? nil : await IgnoreList(of: root, at: "") }

        /// Nil when git has nothing to say here.
        func ignores(_ path: String, isFolder: Bool) -> Bool? {
            guard let list else { return nil }
            return isIgnored || list.holds(path, isFolder: isFolder)
        }
    }

    private struct IgnoreList {
        private var files = Set<String>(), folders = Set<String>()

        /// Asks git in `folder`, which is at `path` from the folder compared; nil when it is in no repository.
        init?(of folder: URL, at path: String) async {
            guard let data = try? await Git.run(["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"], in: folder) else { return nil }
            let before = path.isEmpty ? "" : path + "/"
            for entry in data.split(separator: 0) {
                let name = String(decoding: entry, as: UTF8.self)
                // The folder itself is one git leaves out: it was picked all the same, so everything in it counts.
                if name == "./" { return nil }
                if name.hasSuffix("/") { folders.insert(before + name.dropLast()) } else { files.insert(before + name) }
            }
        }

        func holds(_ path: String, isFolder: Bool) -> Bool { (isFolder ? folders : files).contains(path) }
    }

    // MARK: Reading

    private struct Entry {
        enum Kind { case file, folder, link }
        var kind: Kind
        var size: Int64
        /// Where a link leads.
        var target: String?
    }

    private struct Pair {
        var path: String
        var sizes: (Int64, Int64)
    }

    private enum Verdict { case same, different, unreadable }

    /// What is in a folder: files, folders and links (not followed); nothing else, as reading a pipe would wait
    /// for ever. Nil when it can't be read.
    private static func entries(of folder: String) -> [String: Entry]? {
        guard let directory = opendir(folder) else { return nil }
        defer { closedir(directory) }
        var out: [String: Entry] = [:]
        while let item = readdir(directory) {
            let name = withUnsafePointer(to: &item.pointee.d_name) {
                $0.withMemoryRebound(to: CChar.self, capacity: Int(item.pointee.d_namlen) + 1) { String(cString: $0) }
            }
            guard name != ".", name != ".." else { continue }
            var info = stat()
            guard fstatat(dirfd(directory), name, &info, AT_SYMLINK_NOFOLLOW) == 0 else { continue }
            switch info.st_mode & S_IFMT {
            case S_IFDIR: out[name] = Entry(kind: .folder, size: 0)
            case S_IFREG: out[name] = Entry(kind: .file, size: Int64(info.st_size))
            case S_IFLNK:
                out[name] = Entry(kind: .link, size: 0, target: try? FileManager.default.destinationOfSymbolicLink(atPath: folder + "/" + name))
            default: break
            }
        }
        return out
    }

    /// Reads the pairs, a few at a time; nil when it was cancelled.
    private static func read(_ pairs: [Pair], left: String, right: String, ignoreWhitespace: Bool,
                             _ progress: @escaping @Sendable (Int, Int) -> Void) async -> [Verdict]? {
        guard !pairs.isEmpty else { return [] }
        let step = 64
        var verdicts = [Verdict](repeating: .unreadable, count: pairs.count)
        progress(0, pairs.count)
        await withTaskGroup(of: (Int, [Verdict]).self) { group in
            var next = 0, done = 0
            func more() {
                guard next < pairs.count, !Task.isCancelled else { return }
                let start = next, some = Array(pairs[start..<min(start + step, pairs.count)])
                next += some.count
                group.addTask {
                    (start, some.map { pair in
                        guard !Task.isCancelled else { return .unreadable }
                        return compare(left + "/" + pair.path, right + "/" + pair.path, sizes: pair.sizes, ignoreWhitespace: ignoreWhitespace)
                    })
                }
            }
            for _ in 0..<min(4, max(2, ProcessInfo.processInfo.activeProcessorCount / 2)) { more() }
            while let (start, some) = await group.next() {
                verdicts.replaceSubrange(start..<(start + some.count), with: some)
                done += some.count
                progress(done, pairs.count)
                more()
            }
        }
        return Task.isCancelled ? nil : verdicts
    }

    private static func compare(_ a: String, _ b: String, sizes: (Int64, Int64), ignoreWhitespace: Bool) -> Verdict {
        if sizes.0 == sizes.1 {
            guard let same = sameBytes(a, b) else { return .unreadable }
            if same { return .same }
        }
        guard ignoreWhitespace, max(sizes.0, sizes.1) <= DiffLoader.maxTextBytes else { return .different }
        guard let old = FileManager.default.contents(atPath: a), let new = FileManager.default.contents(atPath: b) else { return .unreadable }
        guard !TextCodec.looksBinary(old), !TextCodec.looksBinary(new) else { return .different }
        return sameButForWhitespace(old, new) ? .same : .different
    }

    private static func sameBytes(_ a: String, _ b: String) -> Bool? {
        let first = open(a, O_RDONLY), second = open(b, O_RDONLY)
        defer {
            if first >= 0 { close(first) }
            if second >= 0 { close(second) }
        }
        guard first >= 0, second >= 0 else { return nil }
        let size = 128 * 1024
        return withUnsafeTemporaryAllocation(byteCount: size * 2, alignment: 16) { buffer -> Bool? in
            guard let base = buffer.baseAddress else { return nil }
            func fill(_ file: Int32, _ at: UnsafeMutableRawPointer) -> Int? {
                var got = 0
                while got < size {
                    let n = Darwin.read(file, at + got, size - got)
                    if n < 0 { return nil }
                    if n == 0 { break }
                    got += n
                }
                return got
            }
            while true {
                guard let x = fill(first, base), let y = fill(second, base + size) else { return nil }
                if x != y || memcmp(base, base + size, x) != 0 { return false }
                if x < size { return true }
            }
        }
    }

    /// As `git diff -w` has it: the same lines once their white space is taken out.
    static func sameButForWhitespace(_ a: Data, _ b: Data) -> Bool {
        func stripped(_ data: Data) -> [UInt8] {
            var out = [UInt8]()
            out.reserveCapacity(data.count)
            for byte in data where !(byte == 32 || byte == 9 || (11...13).contains(byte)) { out.append(byte) }
            if out.last == 10 { out.removeLast() }
            return out
        }
        return stripped(a) == stripped(b)
    }
}
