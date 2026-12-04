import Foundation

/// The staging-area mode (#35): ticks put files, changes and lines into git's index, and Commit commits what the
/// index has, as plain git does. What the index had is kept each time, so that ⌘Z can put it back: a staged version
/// that differs from both HEAD and the working tree is in no file, and would otherwise be gone.
extension WorkingTree {
    /// The index entries of some paths, before and after an operation.
    struct IndexSnapshot {
        /// `path → "mode,hash"`, nil for a path the index did not have.
        var before: [String: String?]
        var after: [String: String?] = [:]
    }

    /// `path → "mode,hash"` of what the index has for `paths` (stage 0), nil where it has nothing.
    static func indexEntries(_ paths: [String], in root: URL) async throws -> [String: String?] {
        var result: [String: String?] = [:]
        for path in paths { result[path] = .some(nil) }
        var batch: [String] = []
        var bytes = 0
        func flush() async throws {
            guard !batch.isEmpty else { return }
            let data = try await Git.run(["--literal-pathspecs", "ls-files", "--stage", "-z", "--"] + batch, in: root)
            for record in data.split(separator: 0, omittingEmptySubsequences: true) {
                // "<mode> <hash> <stage>\t<path>"
                guard let tab = record.firstIndex(of: 0x09) else { continue }
                let fields = String(decoding: record[record.startIndex..<tab], as: UTF8.self).split(separator: " ")
                let path = String(decoding: record[(tab + 1)...], as: UTF8.self)
                guard fields.count == 3, fields[2] == "0", result[path] != nil else { continue }
                result[path] = .some("\(fields[0]),\(fields[1])")
            }
            batch = []
            bytes = 0
        }
        for path in paths {
            batch.append(path)
            bytes += path.utf8.count + 1
            if bytes > 60_000 { try await flush() }
        }
        try await flush()
        return result
    }

    /// Gives the index the entries of `entries` back: an entry for each path that had one, none for the others.
    static func setIndexEntries(_ entries: [String: String?], in root: URL) async throws {
        var cacheinfo: [String] = []
        var bytes = 0
        func flush() async throws {
            guard !cacheinfo.isEmpty else { return }
            _ = try await Git.run(["update-index", "--add"] + cacheinfo, in: root)
            cacheinfo = []
            bytes = 0
        }
        for (path, entry) in entries.sorted(by: { $0.key < $1.key }) {
            guard let entry else { continue }
            cacheinfo += ["--cacheinfo", "\(entry),\(path)"]
            bytes += path.utf8.count + 64
            if bytes > 60_000 { try await flush() }
        }
        try await flush()
        let absent = entries.filter { $0.value == nil }.map(\.key).sorted()
        try await git(["update-index", "--force-remove"], paths: absent, in: root)
    }

    /// Every path a change touches in the index: a rename's old name too.
    private static func indexPaths(_ changes: [FileChange]) -> [String] {
        var paths: [String] = []
        for change in changes {
            paths.append(change.path)
            if change.kind == .renamed, let old = change.oldPath { paths.append(old) }
        }
        return Array(NSOrderedSet(array: paths)) as? [String] ?? paths
    }

    private static func isUnborn(_ root: URL) async -> Bool {
        (try? await Git.run(["rev-parse", "--verify", "--quiet", "HEAD"], in: root)) == nil
    }

    /// Stages `changes` whole, as they are in the working tree: a deleted file's removal, a new file's addition.
    static func stage(_ changes: [FileChange], in root: URL) async throws -> IndexSnapshot {
        let paths = indexPaths(changes)
        var snapshot = IndexSnapshot(before: try await indexEntries(paths, in: root))
        try await git(["add", "-A"], paths: paths, in: root)
        snapshot.after = try await indexEntries(paths, in: root)
        return snapshot
    }

    /// Takes `changes` out of the index: it has HEAD's version of them again (nothing, before the first commit).
    /// The working tree is not touched.
    static func unstage(_ changes: [FileChange], in root: URL) async throws -> IndexSnapshot {
        let paths = indexPaths(changes)
        var snapshot = IndexSnapshot(before: try await indexEntries(paths, in: root))
        if await isUnborn(root) {
            try await git(["rm", "--cached", "-q", "--ignore-unmatch"], paths: paths, in: root)
        } else {
            try await git(["reset", "-q", "HEAD"], paths: paths, in: root)
        }
        snapshot.after = try await indexEntries(paths, in: root)
        return snapshot
    }

    /// The two versions a change of the staging-area mode compares, as the viewer has them: the index's and the
    /// working tree's for an unstaged change, HEAD's and the index's for a staged one.
    static func stagingSides(of change: FileChange, in root: URL) async throws -> Sides {
        let staged = change.stage == .staged
        var old = Data(), new = Data()
        if change.kind != .added && change.kind != .untracked {
            let rev = staged ? "HEAD" : Git.indexRev
            guard let blob = await Git.blob(rev: rev, path: staged ? change.oldPath ?? change.path : change.path, in: root) else {
                throw Failure(message: L("“\(change.name)” changed. Look at it again.", "“\(change.name)”变了，请再看一眼。"))
            }
            old = blob
        }
        if change.kind != .deleted {
            if staged {
                guard let blob = await Git.blob(rev: Git.indexRev, path: change.path, in: root) else {
                    throw Failure(message: L("“\(change.name)” changed. Look at it again.", "“\(change.name)”变了，请再看一眼。"))
                }
                new = blob
            } else {
                let url = root.appendingPathComponent(change.path)
                guard let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
                      attributes[.type] as? FileAttributeType == .typeRegular, let data = try? Data(contentsOf: url) else {
                    throw Failure(message: L("“\(change.name)” can only be staged whole.", "“\(change.name)”只能整个暂存。"))
                }
                new = data
            }
        }
        if HunkPatch.isUTF16(old) || HunkPatch.isUTF16(new) {
            throw Failure(message: L("UTF-16 files can only be staged whole.", "UTF-16 文件只能整个暂存。"))
        }
        let oldText = TextCodec.splitLines(TextCodec.decode(old)), newText = TextCodec.splitLines(TextCodec.decode(new))
        var hunks: [Hunk]
        if change.kind == .added || change.kind == .untracked {
            hunks = newText.isEmpty ? [] : [Hunk(leftStart: 0, leftCount: 0, rightStart: 0, rightCount: newText.count)]
        } else if change.kind == .deleted {
            hunks = oldText.isEmpty ? [] : [Hunk(leftStart: 0, leftCount: oldText.count, rightStart: 0, rightCount: 0)]
        } else {
            guard let computed = await DiffLoader.computeHunks(old: old, new: new, ignoreWhitespace: false) else {
                throw Failure(message: L("Could not compare “\(change.name)”.", "无法比较“\(change.name)”。"))
            }
            hunks = computed
        }
        return Sides(old: old, new: new, oldText: oldText, newText: newText, hunks: hunks)
    }

    /// Every changed line of `sides`, on both sides.
    static func changeLines(_ sides: Sides) -> Set<ChangeLine> {
        var lines = Set<ChangeLine>()
        for hunk in sides.hunks {
            for line in hunk.leftStart..<min(hunk.leftStart + hunk.leftCount, sides.oldText.count) {
                lines.insert(ChangeLine(removed: true, line: line, text: sides.oldText[line]))
            }
            for line in hunk.rightStart..<min(hunk.rightStart + hunk.rightCount, sides.newText.count) {
                lines.insert(ChangeLine(removed: false, line: line, text: sides.newText[line]))
            }
        }
        return lines
    }

    /// Stages or unstages some of a change's lines (those of the diff on screen: the index against the working tree
    /// for an unstaged change, HEAD against the index for a staged one), and leaves the rest where it is.
    ///
    /// The index gets a version of the file worked out line by line, as a partial commit does. All of a change's lines
    /// stage or unstage the file whole. Fails, changing nothing, when the lines cannot be found in the file as it is now.
    static func moveLines(_ lines: Set<ChangeLine>, of change: FileChange, in root: URL) async throws -> IndexSnapshot {
        let staged = change.stage == .staged
        let sides = try await stagingSides(of: change, in: root)
        let moved = relocate(lines, old: sides.oldText, new: sides.newText, hunks: sides.hunks)
        let all = changeLines(sides)
        let picked = moved.lines.intersection(all)
        guard moved.lost == 0, !picked.isEmpty else {
            throw Failure(message: L("“\(change.name)” changed. Look at it again.", "“\(change.name)”变了，请再看一眼。"))
        }
        if picked == all {
            return staged ? try await unstage([change], in: root) : try await stage([change], in: root)
        }
        // Staging takes the picked lines into the index's version; unstaging leaves them out of it.
        guard let data = partialContent(old: sides.old, new: sides.new, hunks: sides.hunks,
                                        excluded: staged ? picked : all.subtracting(picked)) else {
            throw Failure(message: L("“\(change.name)” changed. Look at it again.", "“\(change.name)”变了，请再看一眼。"))
        }
        let paths = [change.path]
        var snapshot = IndexSnapshot(before: try await indexEntries(paths, in: root))
        var mode = (snapshot.before[change.path] ?? nil).map { String($0.prefix { $0 != "," }) }
        if mode == nil, staged {
            // A staged deletion: the index has nothing, HEAD has the mode.
            let line = try? await Git.runString(["--literal-pathspecs", "ls-tree", "HEAD", "--", change.oldPath ?? change.path], in: root)
            mode = line?.split(separator: " ").first.map(String.init)
        }
        if mode == nil {
            // Not in the index yet (a new file): its mode on disk.
            let url = root.appendingPathComponent(change.path)
            mode = FileManager.default.isExecutableFile(atPath: url.path) ? "100755" : "100644"
        }
        guard let mode, mode == "100644" || mode == "100755" else {
            throw Failure(message: L("“\(change.name)” can only be staged whole.", "“\(change.name)”只能整个暂存。"))
        }
        let directory = try makeBackupDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = directory.appendingPathComponent("part")
        try data.write(to: file)
        // From the working tree, the content goes through the file's filters as `git add` would take it; from HEAD and
        // the index, it is what git keeps already.
        let filter = staged ? "--no-filters" : "--path=\(change.path)"
        let hash = try await Git.runString(["hash-object", "-w", filter, file.path], in: root)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        _ = try await Git.run(["update-index", "--add", "--cacheinfo", "\(mode),\(hash),\(change.path)"], in: root)
        snapshot.after = try await indexEntries(paths, in: root)
        return snapshot
    }

    /// Puts unstaged changes back to what the index has, in the working tree; the index is not touched.
    static func rollbackToIndex(_ changes: [FileChange], in root: URL) async throws -> (record: Record, failure: Error?) {
        let targets = changes.filter { $0.kind != .untracked && !$0.isSubmodule && $0.kind != .conflicted }
        guard !targets.isEmpty else {
            throw Failure(message: L("Nothing here can be rolled back.", "这里没有可以回滚的内容。"))
        }
        let directory = try makeBackupDirectory()
        var record = Record(root: root, directory: directory)
        for (index, change) in targets.enumerated() {
            let url = root.appendingPathComponent(change.path)
            var backup: URL?
            if stamp(url) != nil {
                let copy = directory.appendingPathComponent(String(index))
                try FileManager.default.copyItem(at: url, to: copy)
                backup = copy
            }
            record.entries.append(Entry(path: change.path, backup: backup))
        }
        var failure: Error?
        do {
            try await git(["checkout"], paths: targets.map(\.path), in: root)
        } catch {
            failure = error
        }
        for index in record.entries.indices {
            record.entries[index].after = stamp(root.appendingPathComponent(record.entries[index].path))
        }
        return (record, failure)
    }

    /// Rollback in the staging-area mode: a staged change goes back to HEAD, in the index and on disk; an unstaged one
    /// to what the index has, on disk only. What the index had comes back with the rest when the record is undone.
    static func rollbackStaging(_ changes: [FileChange], in root: URL) async throws -> (record: Record, failure: Error?) {
        // A conflict has nothing staged to go back to: HEAD's version, as in the usual list.
        let toHead = changes.filter { $0.stage == .staged || $0.kind == .conflicted }
        let headPaths = Set(toHead.map(\.path))
        let toIndex = changes.filter { $0.stage != .staged && $0.kind != .conflicted && !headPaths.contains($0.path) }
        let paths = indexPaths(toHead + toIndex)
        let before = try await indexEntries(paths, in: root)
        var record: Record?
        var failure: Error?
        if !toIndex.isEmpty {
            (record, failure) = try await rollbackToIndex(toIndex, in: root)
        }
        if !toHead.isEmpty {
            do {
                let (done, failed) = try await rollback(toHead, in: root)
                if var first = record {
                    first.entries += done.entries
                    first.moreDirectories += [done.directory].compactMap { $0 } + done.moreDirectories
                    record = first
                } else {
                    record = done
                }
                failure = failure ?? failed
            } catch {
                guard record != nil else { throw error }
                failure = failure ?? error
            }
        }
        guard var result = record else {
            throw Failure(message: L("Nothing here can be rolled back.", "这里没有可以回滚的内容。"))
        }
        result.index = IndexSnapshot(before: before, after: (try? await indexEntries(paths, in: root)) ?? [:])
        return (result, failure)
    }

    /// Commits what the index has, as `git commit` does. Hooks run.
    /// - Parameter amend: replaces the last commit with one that has what is staged too, and this message. With
    ///   nothing staged, only the message changes.
    static func commitIndex(message: String, amend: Bool, in root: URL) async throws -> CommitResult {
        let text = message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else {
            throw Failure(message: L("Write a commit message first.", "先写提交说明。"))
        }
        let staged = try await Git.run(["diff", "--cached", "--name-only", "-z", "--no-renames"], in: root)
        let count = staged.split(separator: 0, omittingEmptySubsequences: true).count
        guard count > 0 || amend else {
            throw Failure(message: L("Stage the files to commit first.", "先暂存要提交的文件。"))
        }
        let amended = amend ? try await amendTarget(in: root) : nil
        let unborn = await isUnborn(root)
        let directory = try makeBackupDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let messageFile = directory.appendingPathComponent("message")
        try Data((text + "\n").utf8).write(to: messageFile)
        _ = try await Git.run(["commit", "--quiet", "--file=\(messageFile.path)"] + (amend ? ["--amend"] : []), in: root)
        let hash = try await Git.runString(["rev-parse", "HEAD"], in: root).trimmingCharacters(in: .whitespacesAndNewlines)
        var isRoot = unborn
        if !isRoot {
            let line = try await Git.runString(["rev-list", "--parents", "-n", "1", hash], in: root)
            isRoot = line.split(separator: " ").count <= 1
        }
        return CommitResult(hash: hash, isRoot: isRoot, fileCount: count, message: text, amended: amended)
    }

    /// What committing the index would bring, as `git diff --stat --patch` prints it (#35); with `amend`, the whole
    /// amended commit.
    static func stagedDiff(amend: Bool, in root: URL) async throws -> String {
        var args = ["diff", "--cached", "--no-ext-diff", "--stat", "--patch", "-M"]
        if amend {
            let parent = try? await Git.runString(["rev-parse", "--verify", "--quiet", "HEAD^"], in: root)
            args.append(parent?.trimmingCharacters(in: .whitespacesAndNewlines) ?? Git.emptyTree)
        }
        return try await Git.runString(args, in: root)
    }
}
