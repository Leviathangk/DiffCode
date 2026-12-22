import Foundation

/// A remote as the repository's configuration names it (#41): where it fetches from and, when set apart, where
/// pushes go.
struct GitRemote: Hashable {
    var name: String
    /// `remote.<name>.url`, the first when there are several; empty for a remote without one.
    var url: String
    /// `remote.<name>.pushurl` when one is set and differs from `url`.
    var pushURL: String?
}

/// What removing a remote takes away, put back on undo: its settings, its remote-tracking branches, and the
/// settings of the local branches that followed it.
struct RemovedRemote: Equatable {
    struct Setting: Equatable {
        var key: String
        /// Nil for a key written without a value, which git reads as true.
        var value: String?
    }

    struct Ref: Equatable {
        var name: String
        /// A commit, or for a symbolic ref (`refs/remotes/origin/HEAD`) the ref it points at.
        var target: String
        var isSymbolic = false
    }

    struct Tracking: Equatable {
        var branch: String
        /// `branch.<name>.merge`, when the branch tracked a branch of this remote.
        var merge: String?
        var tracked: Bool
        /// Whether `branch.<name>.pushRemote` named it.
        var pushedTo: Bool
    }

    var name: String
    var settings: [Setting]
    var refs: [Ref]
    var tracking: [Tracking]
    /// Whether `remote.pushDefault` named it.
    var wasPushDefault: Bool
}

extension Git {
    // MARK: Reading

    /// Every remote of the repository, `origin` first and the rest as git lists them.
    static func remoteList(in dir: URL) async throws -> [GitRemote] {
        let names = try await runString(["remote"], in: dir)
            .split(separator: "\n").map { String($0) }.filter { !$0.isEmpty }
        guard !names.isEmpty else { return [] }
        // Status 1: nothing matched.
        let config = try await runString(["config", "-z", "--get-regexp", "^remote\\."], in: dir, okStatuses: [0, 1])
        return parseRemotes(names: names, config: config)
    }

    /// The remotes named in `names`, with their URLs from `git config -z --get-regexp` output.
    static func parseRemotes(names: [String], config: String) -> [GitRemote] {
        var urls: [String: [String]] = [:], pushURLs: [String: [String]] = [:]
        for entry in configEntries(config) {
            guard let key = ConfigKey(entry.key), key.section == "remote", let name = key.subsection, let value = entry.value else { continue }
            switch key.variable {
            case "url": urls[name, default: []].append(value)
            case "pushurl": pushURLs[name, default: []].append(value)
            default: break
            }
        }
        let ordered = names.filter { $0 == "origin" } + names.filter { $0 != "origin" }
        return ordered.map { name in
            let url = urls[name]?.first ?? ""
            let push = pushURLs[name]?.first
            return GitRemote(name: name, url: url, pushURL: push == url ? nil : push)
        }
    }

    /// `git config -z` output: each entry is the key, a newline and the value, or the key alone for a key written
    /// without a value.
    static func configEntries(_ text: String) -> [(key: String, value: String?)] {
        text.split(separator: "\0").map { entry in
            guard let newline = entry.firstIndex(of: "\n") else { return (String(entry), nil) }
            return (String(entry[..<newline]), String(entry[entry.index(after: newline)...]))
        }
    }

    /// A configuration key cut where git cuts it: `section.subsection.variable`, the subsection keeping its dots
    /// and its case.
    struct ConfigKey: Equatable {
        var section: String
        var subsection: String?
        var variable: String

        init(section: String, subsection: String?, variable: String) {
            self.section = section
            self.subsection = subsection
            self.variable = variable
        }

        init?(_ key: String) {
            guard let first = key.firstIndex(of: "."), let last = key.lastIndex(of: ".") else { return nil }
            section = key[..<first].lowercased()
            variable = key[key.index(after: last)...].lowercased()
            subsection = first == last ? nil : String(key[key.index(after: first)..<last])
        }
    }

    /// Why `name` cannot name a new remote, in the user's words; nil when it can. Git's own rules for the
    /// branches it would make, `refs/remotes/<name>/…`.
    static func remoteNameProblem(_ name: String, taken: [String]) -> String? {
        if name.isEmpty { return L("Name the remote", "请填写名称") }
        if name.unicodeScalars.contains(where: { $0.properties.isWhitespace || $0.value < 0x20 || $0.value == 0x7F }) {
            return L("A remote's name has no spaces", "名称里不能有空格")
        }
        let components = name.split(separator: "/", omittingEmptySubsequences: false)
        let refused = name.contains(where: { "~^:?*[\\".contains($0) }) || name.contains("..") || name.contains("@{")
            || name.hasPrefix("-") || name.hasSuffix(".")
            || components.contains { $0.isEmpty || $0.hasPrefix(".") || $0.hasSuffix(".lock") }
        if refused { return L("Git does not accept “\(name)” as a name", "Git 不接受“\(name)”这个名称") }
        if taken.contains(name) { return L("There is a remote named “\(name)” already", "已经有名为“\(name)”的远程仓库") }
        return nil
    }

    /// Why `url` cannot be a remote's address; nil when it can.
    static func remoteURLProblem(_ url: String) -> String? {
        if url.isEmpty { return L("Enter the address", "请填写地址") }
        if url.contains(where: { $0.isNewline }) { return L("An address is one line", "地址只能有一行") }
        return nil
    }

    // MARK: Changing

    static func addRemote(_ name: String, url: String, in dir: URL) async throws {
        _ = try await run(["remote", "add", "--", name, url], in: dir)
    }

    /// `git remote <command>` on `names`. Older versions of git take no `--` before them (seen in 2.24); only a name
    /// that looks like an option needs it.
    private static func naming(_ command: String, _ names: [String]) -> [String] {
        ["remote", command] + (names.contains { $0.hasPrefix("-") } ? ["--"] : []) + names
    }

    /// Renames a remote with its remote-tracking branches; the branches that track it follow.
    static func renameRemote(_ name: String, to newName: String, in dir: URL) async throws {
        _ = try await run(naming("rename", [name, newName]), in: dir)
    }

    /// Points a remote somewhere else; a separate push URL stays as it is.
    static func setRemoteURL(_ name: String, url: String, in dir: URL) async throws {
        let current = try await runString(["config", "--get", "remote.\(name).url"], in: dir, okStatuses: [0, 1])
        if current.trimmingCharacters(in: .newlines).isEmpty {
            // `set-url` changes a URL there is; a remote without one gets its first.
            _ = try await run(["config", "--local", "--", "remote.\(name).url", url], in: dir)
        } else {
            _ = try await run(["remote", "set-url", "--", name, url], in: dir)
        }
    }

    /// Removes a remote, its remote-tracking branches and the tracking settings that named it, and hands back what
    /// `restoreRemote` needs to put them back.
    static func removeRemote(_ name: String, in dir: URL) async throws -> RemovedRemote {
        let remoteConfig = try await runString(["config", "--local", "-z", "--get-regexp", "^remote\\."], in: dir, okStatuses: [0, 1])
        let branchConfig = try await runString(["config", "--local", "-z", "--get-regexp", "^branch\\."], in: dir, okStatuses: [0, 1])
        let refs = try await runString(["for-each-ref", "--format=%(objectname)%00%(refname)%00%(symref)", "refs/remotes/\(name)"], in: dir)
        let removed = removedRemote(name, remoteConfig: remoteConfig, branchConfig: branchConfig, refs: refs)
        _ = try await run(naming("remove", [name]), in: dir)
        return removed
    }

    /// What removing `name` takes away, from `git config --local -z --get-regexp` output for `remote.` and `branch.`
    /// and `for-each-ref` lines of object, ref and symbolic target separated by NULs.
    static func removedRemote(_ name: String, remoteConfig: String, branchConfig: String, refs: String) -> RemovedRemote {
        var settings: [RemovedRemote.Setting] = []
        var wasPushDefault = false
        for entry in configEntries(remoteConfig) {
            guard let key = ConfigKey(entry.key), key.section == "remote" else { continue }
            if key.subsection == name {
                settings.append(.init(key: entry.key, value: entry.value))
            } else if key.subsection == nil, key.variable == "pushdefault", entry.value == name {
                wasPushDefault = true
            }
        }
        var branches: [String] = []
        var remoteOf: [String: String] = [:], mergeOf: [String: String] = [:], pushRemoteOf: [String: String] = [:]
        for entry in configEntries(branchConfig) {
            guard let key = ConfigKey(entry.key), key.section == "branch", let branch = key.subsection, let value = entry.value else { continue }
            switch key.variable {
            case "remote": remoteOf[branch] = value
            case "merge": mergeOf[branch] = value
            case "pushremote": pushRemoteOf[branch] = value
            default: continue
            }
            if !branches.contains(branch) { branches.append(branch) }
        }
        let tracking: [RemovedRemote.Tracking] = branches.compactMap { branch in
            let tracked = remoteOf[branch] == name, pushedTo = pushRemoteOf[branch] == name
            guard tracked || pushedTo else { return nil }
            return .init(branch: branch, merge: tracked ? mergeOf[branch] : nil, tracked: tracked, pushedTo: pushedTo)
        }
        let saved: [RemovedRemote.Ref] = refs.split(separator: "\n").compactMap { line in
            let parts = line.split(separator: "\0", omittingEmptySubsequences: false).map(String.init)
            guard parts.count >= 2, !parts[1].isEmpty else { return nil }
            if parts.count > 2, !parts[2].isEmpty { return .init(name: parts[1], target: parts[2], isSymbolic: true) }
            return .init(name: parts[1], target: parts[0])
        }
        return RemovedRemote(name: name, settings: settings, refs: saved, tracking: tracking, wasPushDefault: wasPushDefault)
    }

    /// Puts back a removed remote as it was: settings in their order, remote-tracking branches at their commits, and
    /// the local branches' tracking.
    static func restoreRemote(_ removed: RemovedRemote, in dir: URL) async throws {
        let names = try await runString(["remote"], in: dir).split(separator: "\n").map { String($0) }
        if names.contains(removed.name) {
            throw Failure(status: 1, message: L("There is a remote named “\(removed.name)” again", "又有了名为“\(removed.name)”的远程仓库"))
        }
        for setting in removed.settings {
            _ = try await run(["config", "--local", "--add", "--", setting.key, setting.value ?? "true"], in: dir)
        }
        let commits = removed.refs.filter { !$0.isSymbolic }
        if !commits.isEmpty {
            let lines = commits.map { "create \($0.name) \($0.target)\n" }.joined()
            _ = try await run(["update-ref", "--stdin"], in: dir, input: Data(lines.utf8))
        }
        for link in removed.refs where link.isSymbolic {
            _ = try await run(["symbolic-ref", link.name, link.target], in: dir)
        }
        for track in removed.tracking {
            if track.tracked {
                _ = try await run(["config", "--local", "--", "branch.\(track.branch).remote", removed.name], in: dir)
                if let merge = track.merge {
                    _ = try await run(["config", "--local", "--", "branch.\(track.branch).merge", merge], in: dir)
                }
            }
            if track.pushedTo {
                _ = try await run(["config", "--local", "--", "branch.\(track.branch).pushRemote", removed.name], in: dir)
            }
        }
        if removed.wasPushDefault {
            _ = try await run(["config", "--local", "--", "remote.pushDefault", removed.name], in: dir)
        }
    }
}
