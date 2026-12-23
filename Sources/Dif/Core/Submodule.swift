import Foundation

/// What a diff shows of a submodule (#170). Git keeps no file for one, only the commit it is at, and words that as a line
/// of text: "Subproject commit 6f2a…", with "-dirty" behind it when something inside is changed and not committed.
///
/// The Windows and Linux versions do the same in `submodule.rs`.
enum Submodule {
    /// The two sides of `request` in git's own words, or nil when its path is no submodule.
    static func sides(_ request: DiffRequest) async -> (old: Data?, new: Data?)? {
        // Where it was moved from comes first.
        let paths = [request.oldPath, request.path].compactMap { $0 }
        func ask(_ revisions: [String]) async -> (old: Data?, new: Data?)? {
            let options = ["--literal-pathspecs", "diff", "--no-ext-diff", "--no-color", "--no-renames", "--submodule=short",
                           "--ignore-submodules=none"]
            guard let diff = try? await Git.run(options + revisions + ["--"] + paths, in: request.root) else { return nil }
            return read(String(decoding: diff, as: UTF8.self))
        }
        switch request.source {
        case .worktree(let base):
            let revisions: [String]
            switch base {
            case Git.indexRev: revisions = []
            case ConflictBase.base.rev: revisions = ["--base"]
            case ConflictBase.incoming.rev: revisions = ["--theirs"]
            default: revisions = [base]
            }
            if let sides = await ask(revisions) { return sides }
            // Nothing differs, as when a merge stopped at it and it is still at HEAD's commit: that one, on both sides.
            guard let now = await ask([Git.emptyTree])?.new else { return nil }
            return (now, now)
        case .staged(let base): return await ask(["--cached", base])
        case .commit(let hash, let parent): return await ask([parent ?? Git.emptyTree, hash])
        // On its own: all of it is new to the empty tree.
        case .file: return await ask([Git.emptyTree])
        case .revision(let hash): return await ask([Git.emptyTree, hash])
        case .folders: return nil
        }
    }

    /// The line a diff takes out for a submodule and the one it puts in, nil when it has neither. Not those of a file,
    /// which may hold such a line too: git names a file's mode, and for a submodule 160000, or none when only something
    /// inside it is changed.
    static func read(_ diff: String) -> (old: Data?, new: Data?)? {
        let modes = ["index ", "new file mode ", "deleted file mode ", "new mode "]
        var isSubmodule = false
        var old: Data?, new: Data?
        for line in diff.split(separator: "\n") {
            if line.hasPrefix("diff --git ") {
                isSubmodule = true
            } else if modes.contains(where: line.hasPrefix) {
                // "index 1c2d3e4..5f6a7b8 100644", or without the mode when another line has it.
                if let mode = line.split(separator: " ").last, mode.count == 6, mode != "160000" { isSubmodule = false }
            } else if isSubmodule, line.hasPrefix("-Subproject commit ") {
                old = old ?? Data((line.dropFirst() + "\n").utf8)
            } else if isSubmodule, line.hasPrefix("+Subproject commit ") {
                new = new ?? Data((line.dropFirst() + "\n").utf8)
            }
        }
        return old == nil && new == nil ? nil : (old, new)
    }
}
