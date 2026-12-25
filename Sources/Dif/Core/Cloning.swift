import Foundation

/// Cloning a repository from its address (#196): which addresses git can clone from, the folder a clone goes in, and what
/// git says of how far it is. The same rules as in `cloning.rs`.
enum Cloning {
    // MARK: The address

    /// What was typed as an address for git: without the `git clone` it was copied with, and for a page of a repository on
    /// a site that shows them (`https://github.com/owner/repo/tree/main`), the repository's own.
    static func address(_ typed: String) -> String {
        let quotes = CharacterSet(charactersIn: "\"'")
        let line = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        let words = line.split(whereSeparator: \.isWhitespace).map { $0.trimmingCharacters(in: quotes) }
        if words.count > 2, words[0] == "git", words[1] == "clone" {
            return repository(ofPage: words.dropFirst(2).first(where: isAddress) ?? line)
        }
        let address = line.trimmingCharacters(in: quotes)
        // `github.com/owner/repo`, as a browser may show it.
        let parts = address.split(separator: "/", omittingEmptySubsequences: false)
        if parts.count > 2, let site = parts.first, site.contains("."), !site.hasPrefix("."), !site.contains(":"), !site.contains("@") {
            return repository(ofPage: "https://" + address)
        }
        return repository(ofPage: address)
    }

    /// Whether git takes it for the address of a repository: a URL, `git@server:owner/repo.git`, or a folder of this Mac.
    static func isAddress(_ text: String) -> Bool {
        if let mark = text.range(of: "://") {
            return ["http", "https", "ssh", "git", "file"].contains(text[..<mark.lowerBound].lowercased()) && !folderName(of: text).isEmpty
        }
        if text.hasPrefix("/") || text.hasPrefix("~/") { return !folderName(of: text).isEmpty }
        guard let colon = text.firstIndex(of: ":") else { return false }
        let place = text[..<colon], path = text[text.index(after: colon)...]
        return !place.isEmpty && !place.hasPrefix("-") && !place.contains("/") && !place.contains(where: \.isWhitespace)
            && !path.hasPrefix(":") && !folderName(of: text).isEmpty
    }

    static func problem(_ typed: String) -> String? {
        isAddress(address(typed)) ? nil
            : L("Type a repository's address: https://github.com/owner/repo.git", "请填写仓库地址，比如 https://github.com/owner/repo.git")
    }

    private static func repository(ofPage address: String) -> String {
        guard let mark = address.range(of: "://"), ["http", "https"].contains(address[..<mark.lowerBound].lowercased()) else { return address }
        let page = address[mark.upperBound...].prefix { $0 != "?" && $0 != "#" }
        var parts = page.split(separator: "/")
        guard let place = parts.first else { return address }
        var site = (place.split(separator: "@").last.map(String.init) ?? "").lowercased()
        if site.hasPrefix("www.") { site.removeFirst(4) }
        switch site {
        case "github.com", "gitee.com", "bitbucket.org", "codeberg.org": parts = Array(parts.prefix(3))
        // Groups in groups: the repository's own pages are behind a dash.
        case "gitlab.com": parts = Array(parts.prefix { $0 != "-" })
        default: return address
        }
        return parts.count < 3 ? address : address[..<mark.upperBound] + parts.joined(separator: "/")
    }

    /// Whether what was typed as a folder on another computer is an address to clone from: a web address, or one of the
    /// sites that store repositories, where no folder can be opened. Any other server may be either.
    static func isHosted(_ typed: String) -> Bool {
        let address = address(typed)
        guard isAddress(address) else { return false }
        if let mark = address.range(of: "://"), ["http", "https", "git"].contains(address[..<mark.lowerBound].lowercased()) { return true }
        guard let host = SSHLocation(parsing: address)?.target.host.lowercased() else { return false }
        return ["github.com", "ssh.github.com", "gist.github.com", "gitlab.com", "altssh.gitlab.com", "gitee.com", "bitbucket.org",
                "altssh.bitbucket.org", "codeberg.org", "ssh.dev.azure.com", "vs-ssh.visualstudio.com"].contains(host)
    }

    /// The site of an address, to name it by.
    static func site(of address: String) -> String {
        var rest = address[...]
        if let mark = rest.range(of: "://") { rest = rest[mark.upperBound...] }
        let place = rest.prefix { $0 != "/" }
        return String(place.split(separator: "@").last?.prefix { $0 != ":" } ?? "")
    }

    // MARK: The folder

    /// The folder git makes for a clone of `address`: its last part, without ".git". "" when it names none.
    static func folderName(of address: String) -> String {
        var rest = address[...]
        if let mark = rest.range(of: "://") {
            // Only a server so far.
            guard let path = rest[mark.upperBound...].firstIndex(of: "/") else { return "" }
            rest = rest[path...]
        } else if !rest.hasPrefix("/"), let colon = rest.firstIndex(of: ":") {
            rest = rest[rest.index(after: colon)...]
        }
        while rest.hasSuffix("/") { rest = rest.dropLast() }
        if rest.hasSuffix("/.git") { rest = rest.dropLast(5) }
        while rest.hasSuffix("/") { rest = rest.dropLast() }
        var name = rest.split(separator: "/").last.map(String.init) ?? ""
        for ending in [".git", ".bundle"] where name.hasSuffix(ending) { name.removeLast(ending.count) }
        return ["", ".", "..", "~"].contains(name) ? "" : name
    }

    /// Where git runs to make `folder`, and `folder` from there: it makes the folders on the way that are missing.
    static func start(for folder: URL) -> (directory: URL, path: String) {
        var directory = folder.deletingLastPathComponent(), names = [folder.lastPathComponent]
        var isDirectory: ObjCBool = false
        while directory.path != "/", !FileManager.default.fileExists(atPath: directory.path, isDirectory: &isDirectory) || !isDirectory.boolValue {
            names.insert(directory.lastPathComponent, at: 0)
            directory.deleteLastPathComponent()
        }
        return (directory, names.joined(separator: "/"))
    }

    /// Takes away what a stopped clone left in `folder`, which was `there` before (and empty) or was not. Git does so
    /// itself, but not once it is writing the files.
    static func cleanUp(_ folder: URL, there: Bool) {
        let files = FileManager.default
        guard there else { return (try? files.removeItem(at: folder)) ?? () }
        for name in (try? files.contentsOfDirectory(atPath: folder.path)) ?? [] {
            try? files.removeItem(at: folder.appendingPathComponent(name))
        }
    }

    /// Takes away the folders git made on the way to `folder` from `directory`, now that nothing came of it: empty ones only.
    static func removeWay(to folder: URL, from directory: URL) {
        var parent = folder.deletingLastPathComponent()
        while parent.path.hasPrefix(directory.path), parent.path != directory.path, rmdir(parent.path) == 0 { parent.deleteLastPathComponent() }
    }

    // MARK: What git says

    struct Progress: Equatable, Sendable {
        enum Phase: Sendable { case preparing, receiving, resolving, writing, large }
        var phase: Phase
        var percent: Int?
        /// How much has arrived and how fast, in git's words: "1.20 MiB, 500.00 KiB/s".
        var amount = ""
    }

    /// The last thing `text`, a piece of what git wrote, says of how far it is.
    static func progress(in text: String) -> Progress? {
        text.split(whereSeparator: \.isNewline).reversed().lazy.compactMap { progress(line: $0) }.first
    }

    private static func progress(line: Substring) -> Progress? {
        if ["Enumerating", "Counting", "Compressing"].contains(where: { line.hasPrefix("remote: \($0) objects") }) { return Progress(phase: .preparing) }
        let phases: [(String, Progress.Phase)] = [("Receiving objects:", .receiving), ("Resolving deltas:", .resolving), ("Updating files:", .writing),
                                                  ("Checking out files:", .writing), ("Filtering content:", .large)]
        guard let (start, phase) = phases.first(where: { line.hasPrefix($0.0) }) else { return nil }
        let rest = line.dropFirst(start.count).drop { $0 == " " }
        guard let sign = rest.firstIndex(of: "%"), let percent = Int(rest[..<sign]) else { return nil }
        var amount = ""
        if let end = rest.firstIndex(of: ")") {
            amount = rest[rest.index(after: end)...].components(separatedBy: ", ").filter { !$0.isEmpty && !$0.hasPrefix("done") }.joined(separator: ", ")
                .replacingOccurrences(of: " | ", with: ", ")
        }
        return Progress(phase: phase, percent: min(percent, 100), amount: amount)
    }

    /// What git wrote without how far it was at each moment: why it failed.
    static func message(_ text: String) -> String {
        text.split(whereSeparator: \.isNewline)
            .filter { progress(line: $0) == nil && !$0.hasPrefix("Cloning into ") && !$0.hasPrefix("remote: Total ") }
            .joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Whether the repository is there after all, with files missing: git keeps it when only writing them failed.
    static func leftRepository(_ message: String) -> Bool { message.contains("Clone succeeded, but checkout failed") }
}

extension SSHLocation {
    /// Written as servers that only store repositories have them: `git@server:team/app.git`.
    var looksCloned: Bool { target.user == "git" || path.hasSuffix(".git") }
}

extension Git {
    /// Clones the repository at `address` into `folder`, which is not there yet, or empty. Cancelled, nothing of it stays.
    static func clone(_ address: String, into folder: URL, onProgress: @escaping @Sendable (Cloning.Progress) -> Void) async throws {
        let there = FileManager.default.fileExists(atPath: folder.path)
        let (directory, path) = Cloning.start(for: folder)
        let source = address.hasPrefix("~/") ? (address as NSString).expandingTildeInPath : address
        do {
            _ = try await run(["clone", "--progress", "--", source, path], in: directory, onErrorText: { text in
                if let progress = Cloning.progress(in: text) { onProgress(progress) }
            })
        } catch let failure as Failure {
            Cloning.removeWay(to: folder, from: directory)
            throw Failure(status: failure.status, message: Cloning.message(failure.message))
        } catch is CancellationError {
            Cloning.cleanUp(folder, there: there)
            Cloning.removeWay(to: folder, from: directory)
            throw CancellationError()
        }
    }
}
