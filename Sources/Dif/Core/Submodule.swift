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
        case .folders, .turn: return nil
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

// MARK: Rolling back

/// Rolling a submodule back in the repository around it (#170) checks out the commit that repository has for it. What is
/// changed inside and not committed is in no commit, so nothing is done then; everything else can be undone.
extension Submodule {
    /// What is checked out in a submodule's folder.
    struct Place: Equatable {
        var commit: String
        /// The branch checked out there, nil for a commit on its own.
        var branch: String?
        /// A file in it is changed and not committed, or git is in the middle of a merge or rebase there.
        var hasChanges = false
        /// The submodules inside it are at the commits it has for them: they go along with it.
        var nestedFollow = true
    }

    /// A submodule that was put at another commit: undoing puts it back where it was.
    struct Move {
        var path: String
        var before: Place
        var after: String
    }

    /// Why a submodule stays where it is.
    enum Obstacle: Equatable {
        case notCheckedOut, changesInside, alreadyThere

        func message(_ name: String) -> String {
            switch self {
            case .notCheckedOut:
                return L("“\(name)” is not checked out, so it cannot be rolled back.", "“\(name)”还没有检出，无法回滚。")
            case .changesInside:
                return L("“\(name)” has changes inside that are not committed. Commit or discard them first.",
                         "“\(name)”里有没提交的改动，先提交或撤掉它们。")
            case .alreadyThere:
                return L("“\(name)” is at its commit already. Only files git does not track are new inside.",
                         "“\(name)”的提交没有变，只是里面多了没跟踪的文件。")
            }
        }
    }

    /// What there is to say before a submodule is rolled back.
    struct Outlook {
        var obstacle: Obstacle?
        /// The commit it goes back to is not on this computer yet: git fetches it.
        var needsFetch = false
        /// The commit it is at, when no branch or tag has it: only undoing, or its hash, finds it again.
        var unnamedCommit: String?
    }

    /// What is checked out at `path`, nil when nothing is.
    static func place(of path: String, in root: URL) async -> Place? {
        let inside = root.appendingPathComponent(path)
        // In a folder with nothing checked out, git answers for the repository around it: with the folder's path there.
        guard let answer = try? await Git.runString(["rev-parse", "--show-prefix"], in: inside),
              answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let data = try? await Git.run(["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=no", "--ignore-submodules=none"], in: inside),
              var place = place(status: data) else { return nil }
        if let gitDirectory = await Git.gitDirectory(in: inside), await Git.currentOperation(in: gitDirectory) != nil {
            place.hasChanges = true
        }
        return place
    }

    /// Reads `git status --porcelain=v2 --branch -z` of the submodule.
    static func place(status data: Data) -> Place? {
        var commit: String?, branch: String?
        var hasChanges = false, nestedFollow = true
        for token in data.split(separator: 0).map({ String(decoding: $0, as: UTF8.self) }) {
            let fields = token.split(separator: " ", maxSplits: 3).map(String.init)
            guard fields.count >= 3 else { continue }
            switch fields[0] {
            case "#" where fields[1] == "branch.oid": commit = fields[2] == "(initial)" ? nil : fields[2]
            case "#" where fields[1] == "branch.head": branch = fields[2] == "(detached)" ? nil : fields[2]
            case "1" where fields[1].hasPrefix(".") && fields[2].hasPrefix("S") && fields[2].dropFirst(2).first == ".":
                // A submodule inside this one, at another commit ("SC..") or with new files ("S..U"), and nothing else.
                if fields[2].dropFirst().first == "C" { nestedFollow = false }
            case "1", "2", "u": hasChanges = true
            default: break
            }
        }
        return commit.map { Place(commit: $0, branch: branch, hasChanges: hasChanges, nestedFollow: nestedFollow) }
    }

    /// Looks at the submodule of `change` before anything is asked or done.
    static func outlook(for change: FileChange, in root: URL) async -> Outlook {
        guard let place = await place(of: change.path, in: root) else { return Outlook(obstacle: .notCheckedOut) }
        guard !place.hasChanges else { return Outlook(obstacle: .changesInside) }
        // An unstaged change goes back to what is staged (#35); a conflict has nothing staged.
        let rev = change.stage == .unstaged && change.kind != .conflicted ? ":" : "HEAD:"
        guard let target = await commit(rev + change.path, in: root) else { return Outlook(obstacle: .notCheckedOut) }
        if place.commit == target, change.kind != .conflicted, change.indexHash ?? target == target { return Outlook(obstacle: .alreadyThere) }
        let inside = root.appendingPathComponent(change.path)
        var outlook = Outlook()
        outlook.needsFetch = !(await has(target, inside: inside))
        if place.branch == nil, place.commit != target,
           let found = try? await Git.runString(["rev-list", "--max-count=1", place.commit, "--not", "--branches", "--tags", "--remotes"], in: inside),
           !found.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            outlook.unnamedCommit = place.commit
        }
        return outlook
    }

    /// Checks out in the submodule at `path` the commit the index has for it. Returns where it was, when it is somewhere
    /// else now, also when git failed after that.
    static func follow(_ path: String, in root: URL) async -> (move: Move?, failure: Error?) {
        let name = (path as NSString).lastPathComponent
        guard let before = await place(of: path, in: root) else {
            return (nil, WorkingTree.Failure(message: Obstacle.notCheckedOut.message(name)))
        }
        guard !before.hasChanges else { return (nil, WorkingTree.Failure(message: Obstacle.changesInside.message(name))) }
        guard let target = await commit(":" + path, in: root) else {
            return (nil, WorkingTree.Failure(message: Obstacle.notCheckedOut.message(name)))
        }
        guard target != before.commit else { return (nil, nil) }
        let inside = root.appendingPathComponent(path)
        var failure: Error?
        do {
            if await has(target, inside: inside) {
                try await checkOut(["--detach", target], nested: before.nestedFollow, inside: inside)
            } else {
                // Not here yet: git fetches it from where the submodule comes from, then checks it out the same way.
                _ = try await Git.run(["submodule", "--quiet", "update", "--checkout"] + (before.nestedFollow ? ["--recursive"] : [])
                                      + ["--", path], in: root)
            }
        } catch {
            failure = error
        }
        let now = await place(of: path, in: root)?.commit
        if now != target, failure == nil {
            failure = WorkingTree.Failure(message: L("“\(name)” does not have commit \(target.prefix(7)), and git could not fetch it.",
                                                     "“\(name)”里没有提交 \(target.prefix(7))，git 也没能获取到它。"))
        }
        guard let now, now != before.commit else { return (nil, failure) }
        return (Move(path: path, before: before, after: now), failure)
    }

    /// Puts a submodule back where it was, unless something happened to it since. Returns whether it did.
    static func undo(_ move: Move, in root: URL) async -> Bool {
        guard let now = await place(of: move.path, in: root), now.commit == move.after, !now.hasChanges else { return false }
        let inside = root.appendingPathComponent(move.path)
        var target = ["--detach", move.before.commit]
        // Its branch again, if that is still at the commit.
        if let branch = move.before.branch, await commit("refs/heads/" + branch, in: inside) == move.before.commit { target = [branch] }
        return (try? await checkOut(target, nested: move.before.nestedFollow, inside: inside)) != nil
    }

    private static func checkOut(_ target: [String], nested: Bool, inside: URL) async throws {
        _ = try await Git.run(["-c", "submodule.recurse=false", "checkout", "--quiet"] + target + ["--"], in: inside)
        if nested, await HostFiles.info(inside.appendingPathComponent(".gitmodules")) != nil {
            _ = try await Git.run(["submodule", "--quiet", "update", "--checkout", "--recursive"], in: inside)
        }
    }

    /// The object `rev` names, e.g. the commit HEAD or the index has for a submodule ("HEAD:lib", ":lib").
    private static func commit(_ rev: String, in root: URL) async -> String? {
        guard let out = try? await Git.runString(["rev-parse", "--verify", "--quiet", rev], in: root) else { return nil }
        let hash = out.trimmingCharacters(in: .whitespacesAndNewlines)
        return hash.isEmpty ? nil : hash
    }

    private static func has(_ commit: String, inside: URL) async -> Bool {
        (try? await Git.run(["cat-file", "-e", commit + "^{commit}"], in: inside)) != nil
    }
}
