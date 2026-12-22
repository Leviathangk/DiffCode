import Foundation

/// Patch files (#141): commits as `git format-patch` writes them, which `git am` and `git apply` both take, and the
/// working tree's changes to some files as one diff for `git apply`. The bytes are git's own, in whatever encoding and
/// with whatever line endings the files have.
enum PatchFile {
    /// Settings of the user's that would make a patch other people's git cannot read, or that is more than the patch,
    /// put back to git's own for one command.
    private static let plain = [
        "diff.relative=false",
        "diff.suppressBlankEmpty=false",
        "format.coverLetter=false",
        "format.mboxrd=false",
        "format.signOff=false",
        "format.thread=false",
        "format.useAutoBase=false",
        "i18n.logOutputEncoding=UTF-8",
        "log.showRoot=true",
        "log.showSignature=false",
    ].flatMap { ["-c", $0] }

    /// How a patch is written whatever the settings are: a/ and b/ before the paths, three lines around each change,
    /// and binary files with their contents.
    private static let diff = ["--no-ext-diff", "--no-textconv", "--no-color", "--binary", "-M", "-U3", "--submodule=short",
                               "--src-prefix=a/", "--dst-prefix=b/"]

    /// Commits as one patch file.
    struct Commits: Equatable {
        var data = Data()
        /// The commits in it.
        var count = 0
        /// Those that have no patch, and are not in it: merges, and commits that change nothing.
        var leftOut = 0
    }

    /// `hashes` (newest first, as the lists run) as one patch, a message for each, the oldest first.
    static func commits(_ hashes: [String], in dir: URL) async throws -> Commits {
        func lines(_ hashes: [String]) -> Data { Data(hashes.map { $0 + "\n" }.joined().utf8) }
        // Git is asked first which of them have a patch: `format-patch -1` of a merge takes the commit before it, and
        // `git am` stops at a message with no change in it.
        let listed = try await Git.runString(plain + ["log", "--no-walk=unsorted", "--stdin", "--no-renames", "--name-only",
                                                      "--format=%x01%H %P"], in: dir, input: lines(hashes))
        let kept = withPatches(listed)
        let leftOut = max(0, hashes.count - kept.count)
        guard let first = kept.first else { return Commits(leftOut: leftOut) }
        let args = plain + ["format-patch", "--stdout", "--no-attach"] + diff
        // Alone, a commit is where format-patch starts from, not the one it writes; several it writes from the last to
        // the first.
        let data = kept.count == 1 ? try await Git.run(args + ["-1", first], in: dir)
            : try await Git.run(args + ["--no-walk=unsorted", "--stdin"], in: dir, input: lines(kept))
        return Commits(data: data, count: kept.count, leftOut: leftOut)
    }

    /// The commits of `git log --name-only --format=%x01%H %P` with one parent or none, and a file changed.
    private static func withPatches(_ log: String) -> [String] {
        log.split(separator: "\u{1}").compactMap { record in
            let lines = record.split(whereSeparator: \.isNewline)
            guard let hashes = lines.first?.split(separator: " "), hashes.count <= 2, lines.count > 1 else { return nil }
            return hashes.first.map(String.init)
        }
    }

    /// Whether a change can go in a patch: a file with conflicts has only its markers to show.
    static func takes(_ change: FileChange) -> Bool { change.kind != .conflicted }

    /// What the working tree changes in `changes`, against HEAD, whatever of it is staged: unversioned files, deletions
    /// and renames too. It is put together in an index of DiffCode's own; the repository's stays as it is. Empty when
    /// there is nothing to it.
    static func changes(_ changes: [FileChange], in root: URL) async throws -> Data {
        let whole = changes.filter(takes)
        guard !whole.isEmpty else { return Data() }
        let scratch = try await Scratch.make(for: root)
        defer { scratch.discard() }
        let staged = try await WorkingTree.stage(whole: whole, partial: [], in: root, scratch: scratch)
        return try await Git.run(plain + ["diff", "--cached"] + diff + [staged.unborn ? Git.emptyTree : "HEAD"],
                                 in: root, environment: staged.environment)
    }

    /// A name for a patch file, from a commit's subject or a project's name: its words joined with "-", as format-patch
    /// names its files, without what a file's name cannot have on some system, and not too long.
    static func fileName(_ title: String) -> String {
        var name = ""
        for character in title.unicodeScalars {
            let kept = !character.properties.isWhitespace && character.properties.generalCategory != .control
                && !"/\\:*?\"<>|".unicodeScalars.contains(character)
            if kept { name.unicodeScalars.append(character) } else if !name.hasSuffix("-") { name.append("-") }
            if name.count >= 60 { break }
        }
        name = name.trimmingCharacters(in: CharacterSet(charactersIn: "-."))
        return (name.isEmpty ? "changes" : name) + ".patch"
    }
}
