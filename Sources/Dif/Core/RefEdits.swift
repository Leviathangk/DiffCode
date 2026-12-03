import Foundation

/// Tags, pushing a branch that is not checked out, dropping a commit, archives, and the web page that opens a pull
/// request (#33): git's own commands, as the Log's and the branches' menus run them.
extension Git {
    // MARK: Tags

    /// Why `name` cannot be a new tag, or nil when it can (the rules of `git check-ref-format`).
    static func tagNameProblem(_ name: String, existing: Set<String>) -> String? {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        if trimmed.isEmpty { return L("Type a name", "请输入名称") }
        if existing.contains(trimmed) { return L("A tag named “\(trimmed)” already exists", "已有名为“\(trimmed)”的标签") }
        // The same rules as a branch's, which never clash with branches: tags are names of their own.
        return branchNameProblem(trimmed, existing: []) == nil ? nil : L("Not a valid tag name", "不是有效的标签名")
    }

    /// A tag at `commit` with just a name, as the IDE's New Tag makes one.
    static func createTag(_ name: String, at commit: String, in dir: URL) async throws {
        _ = try await run(["tag", name, commit], in: dir)
    }

    /// What a tag points at: its own object for an annotated tag (which keeps its message), else the commit.
    static func tagObject(_ name: String, in dir: URL) async -> String? {
        let out = (try? await runString(["rev-parse", "--verify", "--quiet", "refs/tags/" + name], in: dir)) ?? ""
        let oid = out.trimmingCharacters(in: .whitespacesAndNewlines)
        return oid.isEmpty ? nil : oid
    }

    static func deleteTag(_ name: String, in dir: URL) async throws {
        _ = try await run(["tag", "--delete", name], in: dir)
    }

    /// Puts a deleted tag back on what it pointed at (`tagObject`), annotated or not.
    static func restoreTag(_ name: String, object: String, in dir: URL) async throws {
        _ = try await run(["update-ref", "refs/tags/" + name, object, ""], in: dir)
    }

    static func pushTag(_ name: String, remote: String, in dir: URL) async throws {
        _ = try await run(["push", "--quiet", remote, "refs/tags/\(name):refs/tags/\(name)"], in: dir)
    }

    static func deleteRemoteTag(_ name: String, remote: String, in dir: URL) async throws {
        _ = try await run(["push", "--quiet", remote, "--delete", "refs/tags/" + name], in: dir)
    }

    // MARK: Pushing a branch

    /// The remote a branch with no upstream is pushed to: the only one, or "origin" among several.
    static func defaultRemote(_ remotes: [String]) -> String? {
        remotes.count == 1 ? remotes.first : (remotes.contains("origin") ? "origin" : nil)
    }

    /// Pushes a local branch (checked out or not) to `branch` on `remote`; with `setUpstream`, it follows that from now on.
    static func pushBranch(_ local: String, to remote: String, as branch: String, setUpstream: Bool, in dir: URL) async throws {
        var args = ["push", "--quiet"]
        if setUpstream { args.append("--set-upstream") }
        _ = try await run(args + [remote, "refs/heads/\(local):refs/heads/\(branch)"], in: dir)
    }

    // MARK: Dropping a commit

    /// Why `commit` cannot be dropped from the current branch, or nil when it can: it is on the branch, has a parent,
    /// is not a merge, and no merge came after it (replaying the rest would flatten that merge).
    static func dropProblem(_ commit: Commit, in dir: URL) async -> String? {
        if commit.isMerge { return L("Merge commits can't be dropped", "合并提交不能丢弃") }
        if commit.parents.isEmpty { return L("The first commit can't be dropped", "第一个提交不能丢弃") }
        guard await isAncestor(commit.hash, of: "HEAD", in: dir) else {
            return L("Only commits of the current branch can be dropped", "只能丢弃当前分支上的提交")
        }
        if await count("--merges", "\(commit.hash)..HEAD", in: dir) > 0 {
            return L("A merge came after it · it can't be dropped here", "它之后有合并提交 · 不能在这里丢弃")
        }
        return nil
    }

    /// Takes `commit` out of the current branch: the commits after it are replayed onto its parent. Stops at
    /// conflicts (an error, with the rebase in progress). With `autostash`, local changes are put aside and back.
    static func dropCommit(_ commit: String, autostash: Bool, in dir: URL) async throws -> HeadMove {
        let (branch, before) = (await currentBranch(in: dir), try await head(in: dir))
        var args = ["rebase"]
        if autostash { args.append("--autostash") }
        _ = try await run(args + ["--onto", commit + "^", commit], in: dir, environment: ["GIT_EDITOR": "true"])
        return HeadMove(branch: branch, before: before, after: try await head(in: dir), mode: .keep)
    }

    // MARK: Archives

    /// The kinds of archive git writes, by the file's name.
    static func archiveFormat(for url: URL) -> String {
        let name = url.lastPathComponent.lowercased()
        if name.hasSuffix(".tar.gz") || name.hasSuffix(".tgz") { return "tar.gz" }
        if name.hasSuffix(".tar") { return "tar" }
        return "zip"
    }

    /// The archive's name without its extension: "app-v1.0" for "app-v1.0.tar.gz".
    static func archiveStem(_ url: URL) -> String {
        let name = url.lastPathComponent
        for suffix in [".tar.gz", ".tgz", ".tar", ".zip"] where name.lowercased().hasSuffix(suffix) {
            return String(name.dropLast(suffix.count))
        }
        return name
    }

    /// Writes the files of `revision` to an archive, all in one folder named as the archive is.
    static func archive(_ revision: String, to url: URL, in dir: URL) async throws {
        _ = try await run(["archive", "--format=" + archiveFormat(for: url), "--prefix=\(archiveStem(url))/",
                           "--output=" + url.path, revision], in: dir)
    }

    // MARK: Pull requests

    /// Each remote and the URL it fetches from.
    static func remoteURLs(in dir: URL) async -> [String: String] {
        let out = (try? await runString(["remote", "-v"], in: dir)) ?? ""
        return parseRemoteURLs(out)
    }

    /// `git remote -v`: "origin\thttps://… (fetch)" and the same with "(push)".
    static func parseRemoteURLs(_ text: String) -> [String: String] {
        var urls: [String: String] = [:]
        for line in text.split(separator: "\n") where line.hasSuffix(" (fetch)") {
            let parts = line.dropLast(" (fetch)".count).split(separator: "\t", maxSplits: 1)
            guard parts.count == 2 else { continue }
            urls[String(parts[0])] = parts[1].trimmingCharacters(in: .whitespaces)
        }
        return urls
    }

    /// The web page that starts a pull (merge) request from `branch` of a repository at `remoteURL`, on the hosts
    /// whose pages are known: GitHub, GitLab (also one's own, named so) and Bitbucket. Nil for any other.
    static func pullRequestURL(remoteURL: String, branch: String) -> URL? {
        guard let (host, path) = webLocation(remoteURL) else { return nil }
        let base = "https://\(host)/\(path)"
        let lower = host.lowercased()
        let pathBranch = branch.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? branch
        var query = CharacterSet.urlQueryAllowed
        query.remove(charactersIn: "&=+?#")
        let queryBranch = branch.addingPercentEncoding(withAllowedCharacters: query) ?? branch
        if lower == "github.com" || lower.hasPrefix("github.") {
            return URL(string: "\(base)/pull/new/\(pathBranch)")
        }
        if lower.contains("gitlab") {
            return URL(string: "\(base)/-/merge_requests/new?merge_request%5Bsource_branch%5D=\(queryBranch)")
        }
        if lower == "bitbucket.org" {
            return URL(string: "\(base)/pull-requests/new?source=\(queryBranch)")
        }
        return nil
    }

    /// The host and "owner/repository" of a remote's URL, written as git takes them: https://host/owner/repo.git,
    /// ssh://git@host:22/owner/repo.git, or git@host:owner/repo.git.
    static func webLocation(_ remoteURL: String) -> (host: String, path: String)? {
        var text = remoteURL.trimmingCharacters(in: .whitespacesAndNewlines)
        var host: Substring
        var path: Substring
        if let scheme = text.range(of: "://") {
            text = String(text[scheme.upperBound...])
            guard let slash = text.firstIndex(of: "/") else { return nil }
            host = text[..<slash]
            path = text[text.index(after: slash)...]
            if let at = host.lastIndex(of: "@") { host = host[host.index(after: at)...] }
            if let colon = host.firstIndex(of: ":") { host = host[..<colon] }
        } else if let colon = text.firstIndex(of: ":"), !text[..<colon].contains("/") {
            // scp-like: [user@]host:path
            host = text[..<colon]
            path = text[text.index(after: colon)...]
            if let at = host.lastIndex(of: "@") { host = host[host.index(after: at)...] }
        } else {
            return nil
        }
        var cleaned = String(path).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        if cleaned.hasSuffix(".git") { cleaned = String(cleaned.dropLast(4)) }
        guard !host.isEmpty, cleaned.contains("/") else { return nil }
        return (String(host), cleaned)
    }
}
