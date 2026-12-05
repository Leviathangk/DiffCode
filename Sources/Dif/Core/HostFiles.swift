import Foundation

/// Files of a repository, wherever it is: on this Mac through the file system, on another computer (#13) through a
/// command in one of its ssh connections. Everything that reads a project's files goes through here, so nothing
/// looks for a remote path on this Mac's disk.
enum HostFiles {
    enum Kind: Equatable, Sendable { case file, directory, link, other }

    struct Info: Equatable, Sendable {
        var kind: Kind
        var writable: Bool
        var executable: Bool
        var size: Int64
        /// Seconds since 1970.
        var modified: TimeInterval
    }

    /// The bytes of a file (a link is followed); nil when it is missing, a folder or unreadable.
    static func read(_ url: URL) async -> Data? {
        guard let target = url.sshTarget else {
            var isDirectory: ObjCBool = false
            guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory), !isDirectory.boolValue else { return nil }
            return try? Data(contentsOf: url, options: .mappedIfSafe)
        }
        let p = SSH.quote(url.path)
        guard let reply = try? await SSH.run("[ -f \(p) ] || exit 3; cat -- \(p)", on: target), reply.status == 0 else { return nil }
        return reply.output
    }

    /// The bytes of a regular file only: not a link, not a folder.
    static func readRegular(_ url: URL) async -> Data? {
        guard let target = url.sshTarget else {
            guard let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
                  attributes[.type] as? FileAttributeType == .typeRegular else { return nil }
            return try? Data(contentsOf: url)
        }
        let p = SSH.quote(url.path)
        guard let reply = try? await SSH.run("[ -f \(p) ] && [ ! -L \(p) ] || exit 3; cat -- \(p)", on: target),
              reply.status == 0 else { return nil }
        return reply.output
    }

    /// Whether something is there (a link is followed).
    static func exists(_ url: URL) async -> Bool {
        guard let target = url.sshTarget else { return FileManager.default.fileExists(atPath: url.path) }
        return (try? await SSH.run("[ -e \(SSH.quote(url.path)) ]", on: target))?.status == 0
    }

    /// What is there, without following a link; nil when nothing is.
    static func info(_ url: URL) async -> Info? {
        guard let target = url.sshTarget else { return localInfo(url) }
        let p = SSH.quote(url.path)
        let script = """
        if [ -L \(p) ]; then t=l; elif [ -d \(p) ]; then t=d; elif [ -f \(p) ]; then t=f; elif [ -e \(p) ]; then t=o; else exit 3; fi
        w=0; [ -w \(p) ] && w=1; x=0; [ -x \(p) ] && x=1; s=0
        [ $t = f ] && s=$(wc -c <\(p) | tr -d ' ')
        printf '%s %s %s %s %s\\n' $t $w $x "$s" "$($__dc_m \(p) 2>/dev/null)"
        """
        guard let reply = try? await SSH.run(script, on: target), reply.status == 0 else { return nil }
        let fields = String(decoding: reply.output, as: UTF8.self).split(separator: " ").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        guard fields.count >= 4 else { return nil }
        let kind: Kind = switch fields[0] {
        case "l": .link
        case "d": .directory
        case "f": .file
        default: .other
        }
        return Info(kind: kind, writable: fields[1] == "1", executable: fields[2] == "1", size: Int64(fields[3]) ?? 0,
                    modified: fields.count > 4 ? TimeInterval(fields[4]) ?? 0 : 0)
    }

    static func localInfo(_ url: URL) -> Info? {
        let fm = FileManager.default
        guard let attributes = try? fm.attributesOfItem(atPath: url.path) else { return nil }
        let kind: Kind = switch attributes[.type] as? FileAttributeType {
        case .typeRegular?: .file
        case .typeDirectory?: .directory
        case .typeSymbolicLink?: .link
        default: .other
        }
        return Info(kind: kind, writable: fm.isWritableFile(atPath: url.path), executable: fm.isExecutableFile(atPath: url.path),
                    size: (attributes[.size] as? NSNumber)?.int64Value ?? 0,
                    modified: (attributes[.modificationDate] as? Date)?.timeIntervalSince1970 ?? 0)
    }

    struct Entry: Equatable, Sendable {
        var name: String
        /// A folder, or a link to one.
        var isDirectory: Bool
    }

    /// What a folder holds, hidden entries too; nil when it cannot be read.
    static func list(_ directory: URL) async -> [Entry]? {
        guard let target = directory.sshTarget else {
            let fm = FileManager.default
            guard let names = try? fm.contentsOfDirectory(atPath: directory.path) else { return nil }
            return names.map { name in
                var isDirectory: ObjCBool = false
                let found = fm.fileExists(atPath: directory.appendingPathComponent(name).path, isDirectory: &isDirectory)
                return Entry(name: name, isDirectory: found && isDirectory.boolValue)
            }
        }
        let script = """
        cd -- \(SSH.quote(directory.path)) 2>/dev/null || exit 3
        for f in * .[!.]* ..?*; do if [ -d "$f" ]; then printf 'd/%s\\0' "$f"; elif [ -e "$f" ] || [ -L "$f" ]; then printf 'f/%s\\0' "$f"; fi; done
        """
        guard let reply = try? await SSH.run(script, on: target), reply.status == 0 else { return nil }
        return reply.output.split(separator: 0).compactMap { record in
            guard record.count > 2 else { return nil }
            let name = String(decoding: record.dropFirst(2), as: UTF8.self)
            return Entry(name: name, isDirectory: record.first == UInt8(ascii: "d"))
        }
    }

    /// One file of a survey.
    struct Survey: Equatable, Sendable {
        var size: Int64
        var modified: TimeInterval
        /// Lines of a text file of up to 512 KB, as git counts them; nil for a bigger or binary one.
        var lines: Int?

        /// Changes when the file does: what a diff on screen is checked against.
        var stamp: String { "\(modified)|\(size)" }
    }

    /// The most files one survey looks at.
    static let surveyLimit = 1000

    /// Size, time and line count of regular files in a folder on another computer, in one command. Missing files,
    /// links and folders are left out.
    static func survey(_ root: URL, paths: [String]) async -> [String: Survey] {
        guard let target = root.sshTarget, !paths.isEmpty else { return [:] }
        let picked = Array(paths.prefix(surveyLimit))
        let script = """
        cd -- \(SSH.quote(root.path)) 2>/dev/null || exit 3
        set -- \(picked.map(SSH.quote).joined(separator: " "))
        for f do
          if [ -f "$f" ] && [ ! -L "$f" ]; then
            s=$(wc -c <"$f" | tr -d ' '); n=-
            if [ "$s" -eq 0 ]; then n=0
            elif [ "$s" -le 524288 ] && [ "$(head -c 8000 "$f" | tr -d '\\000' | wc -c | tr -d ' ')" = "$(head -c 8000 "$f" | wc -c | tr -d ' ')" ]; then n=$(awk 'END { print NR }' "$f"); fi
            printf '%s %s %s\\n' "$s" "$($__dc_m "$f" 2>/dev/null || echo 0)" "$n"
          else echo '- - -'; fi
        done
        """
        guard let reply = try? await SSH.run(script, on: target), reply.status == 0 else { return [:] }
        var result: [String: Survey] = [:]
        let lines = String(decoding: reply.output, as: UTF8.self).split(separator: "\n", omittingEmptySubsequences: false)
        for (path, line) in zip(picked, lines) {
            let fields = line.split(separator: " ")
            guard fields.count == 3, let size = Int64(fields[0]) else { continue }
            result[path] = Survey(size: size, modified: TimeInterval(fields[1]) ?? 0, lines: Int(fields[2]))
        }
        return result
    }

    // MARK: Stamps of files on other computers

    private static let stampLock = NSLock()
    nonisolated(unsafe) private static var stamps: [String: String] = [:]

    /// Keeps what the last survey of a remote project found, for `stamp(of:)`.
    static func remember(_ survey: [String: Survey], in root: URL) {
        stampLock.lock()
        defer { stampLock.unlock() }
        let prefix = root.projectKey + "/"
        stamps = stamps.filter { !$0.key.hasPrefix(prefix) }
        for (path, item) in survey { stamps[prefix + path] = item.stamp }
    }

    /// What tells whether a file changed since a diff of it was made, without asking anyone: on this Mac its date and
    /// size; on another computer what the last refresh found (nothing for a file that is not a change).
    static func stamp(of root: URL, path: String) -> String {
        guard root.isSSH else {
            let values = try? root.appendingPathComponent(path).resourceValues(forKeys: [.contentModificationDateKey, .fileSizeKey])
            return "\(values?.contentModificationDate?.timeIntervalSince1970 ?? 0)|\(values?.fileSize ?? -1)"
        }
        stampLock.lock()
        defer { stampLock.unlock() }
        return stamps[root.projectKey + "/" + path] ?? "remote"
    }
}

/// Scratch files for git beside a repository (a commit message, an index of DiffCode's own): on this Mac for a
/// repository here, in the temporary folder of the computer the repository is on otherwise, since git reads them there.
struct Scratch: Sendable {
    let url: URL

    static func make(for root: URL) async throws -> Scratch {
        guard let target = root.sshTarget else { return Scratch(url: try WorkingTree.makeBackupDirectory()) }
        let reply = try await SSH.run("mktemp -d \"${TMPDIR:-/tmp}/diffcode.XXXXXX\"", on: target)
        let path = String(decoding: reply.output, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        guard reply.status == 0, path.hasPrefix("/") else {
            throw SSHError(kind: .remote, target: target, detail: reply.errorText)
        }
        return Scratch(url: .ssh(target, path: path))
    }

    /// Writes `data` to a file of this folder.
    func write(_ data: Data, named name: String) async throws -> URL {
        let file = url.appendingPathComponent(name)
        guard let target = url.sshTarget else {
            try data.write(to: file)
            return file
        }
        let reply = try await SSH.run("cat >\(SSH.quote(file.path))", on: target, input: data)
        guard reply.status == 0 else { throw SSHError(kind: .remote, target: target, detail: reply.errorText) }
        return file
    }

    /// A copy of `source` (on the same computer) in this folder; nil when it could not be made.
    func copy(_ source: URL, named name: String) async -> URL? {
        let file = url.appendingPathComponent(name)
        guard let target = url.sshTarget else {
            return (try? FileManager.default.copyItem(at: source, to: file)) != nil ? file : nil
        }
        let reply = try? await SSH.run("cp -- \(SSH.quote(source.path)) \(SSH.quote(file.path))", on: target)
        return reply?.status == 0 ? file : nil
    }

    func remove(named name: String) async {
        let file = url.appendingPathComponent(name)
        guard let target = url.sshTarget else {
            try? FileManager.default.removeItem(at: file)
            return
        }
        _ = try? await SSH.run("rm -f -- \(SSH.quote(file.path))", on: target)
    }

    /// Removes the folder (in the background for a remote one).
    func discard() {
        guard let target = url.sshTarget else {
            try? FileManager.default.removeItem(at: url)
            return
        }
        // Only ever a folder `make` made.
        let path = url.path
        guard path.contains("/diffcode.") else { return }
        Task.detached { _ = try? await SSH.run("rm -rf -- \(SSH.quote(path))", on: target) }
    }
}
