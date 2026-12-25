import Foundation

/// What the file tree shows to the right of a file's name while File Details is on: how big the file is, when it was
/// last written, and when git last committed it.
struct TreeFileDetail: Equatable {
    var size: Int64
    var modified: Date
    /// The file's last commit; nil for a file git does not track, or one whose commit times are still being read.
    var committed: Date?
}

/// The numbers behind the tree's details column.
///
/// Nothing here reads the disk, git or the main thread while a row is built: `knownFacts` and `commitDates` only answer
/// from what has already been read, and `request` does the reading on a background task, then asks the window to build
/// its rows again. A repository of any size therefore scrolls at the speed it always did.
///
/// Two things keep what is shown true rather than merely plausible:
/// - every read carries the repository's *generation*. Invalidating a path or a repository's commits raises it, and a
///   read that started before the change is thrown away instead of stored — the late answer to an old question.
/// - a path that could not be read is remembered as unreadable, so a file that is gone, or a repository on another
///   computer, is not asked for again on every draw.
final class FileDetails: @unchecked Sendable {
    static let shared = FileDetails()

    private struct Facts {
        var size: Int64
        var modified: Date
    }

    private let lock = NSLock()
    /// Absolute path → size and write time.
    private var facts: [String: Facts] = [:]
    /// Paths that were asked for and could not be read (a file deleted in the work tree, a path on another computer).
    private var unreadable: Set<String> = []
    /// Repository root's path → relative path → last commit date.
    private var commits: [String: [String: Date]] = [:]
    /// Paths whose size and write time are being read, so a redraw does not ask twice.
    private var reading: Set<String> = []
    /// Repositories whose walk is running.
    private var walking: Set<String> = []
    /// Repository root → generation, raised whenever something it holds is dropped.
    private var generations: [String: Int] = [:]
    /// Repository root → how many times its numbers have changed, so its rows can be built again.
    private var versions: [String: Int] = [:]
    private var waking: Set<String> = []

    /// How the window hears that the numbers have arrived, for a project.
    @MainActor static var onArrive: ((URL) -> Void)?

    /// One formatter for every date drawn, in the interface's own language and with a fixed format: the Windows and
    /// Linux builds write the same date the same way.
    private static let formatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy/MM/dd HH:mm"
        return formatter
    }()

    /// A size as the tree writes it: "820 B", "13.2 KB", "7.0 MB".
    static func sizeText(_ bytes: Int64) -> String {
        let units = ["B", "KB", "MB", "GB", "TB"]
        var value = Double(bytes)
        var unit = 0
        while value >= 1000, unit < units.count - 1 {
            value /= 1024
            unit += 1
        }
        // A tenth of a unit while the numbers are small: "13.2 KB", not "13 KB"; whole numbers when they are not.
        let rounded = unit == 0 ? String(Int(value))
            : value < 100 ? String(format: "%.1f", value) : String(Int(value.rounded()))
        return rounded + " " + units[unit]
    }

    /// A date as the tree writes it: "2024/10/23 15:14".
    static func dateText(_ date: Date) -> String {
        formatter.string(from: date)
    }

    /// What has already been read of a file; nil until `request` has been round, or when it could not be read. Never
    /// touches the disk.
    func knownFacts(atPath path: String) -> (size: Int64, modified: Date)? {
        lock.lock()
        defer { lock.unlock() }
        guard let facts = facts[path] else { return nil }
        return (facts.size, facts.modified)
    }

    /// Whether the file was asked for and could not be read, so it is not asked for again.
    func isUnreadable(_ path: String) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return unreadable.contains(path)
    }

    /// The commit times read for a repository so far; nil while none have been.
    func commitDates(root: URL) -> [String: Date]? {
        lock.lock()
        defer { lock.unlock() }
        return commits[root.path]
    }

    /// How many times a repository's numbers have changed: rows are built again when it does.
    func readVersion(root: URL) -> Int {
        lock.lock()
        defer { lock.unlock() }
        return versions[root.path] ?? 0
    }

    /// Reads, on a background task, whatever is neither known nor known to be unreadable: `paths` (absolute) and, once
    /// per repository, the commit times of `root`. Arrivals are handed to `onArrive` on the main actor.
    func request(paths: [String], root: URL) {
        var missing: [String] = []
        var walk = false
        var generation = 0
        let rootPath = root.path
        do {
            lock.lock()
            generation = generations[rootPath] ?? 0
            for path in paths where facts[path] == nil && !unreadable.contains(path) && !reading.contains(path) {
                reading.insert(path)
                missing.append(path)
            }
            if commits[rootPath] == nil && !walking.contains(rootPath) {
                walking.insert(rootPath)
                walk = true
            }
            lock.unlock()
        }
        guard !missing.isEmpty || walk else { return }
        Task.detached(priority: .utility) { [self] in
            var arrived: [String: Facts] = [:]
            var failed: [String] = []
            for path in missing {
                if let attributes = try? FileManager.default.attributesOfItem(atPath: path),
                   let size = (attributes[.size] as? NSNumber)?.int64Value,
                   let modified = attributes[.modificationDate] as? Date {
                    arrived[path] = Facts(size: size, modified: modified)
                } else {
                    failed.append(path)
                }
            }
            var dates: [String: Date]?
            if walk {
                dates = await Self.walkCommits(root: root)
            }
            guard self.keep(arrived, failed: failed, paths: missing, commits: dates, root: rootPath, generation: generation) else { return }
            await MainActor.run {
                Self.onArrive?(root)
                self.awake(rootPath)
            }
        }
    }

    /// Keeps what the background task read, unless the repository changed while it was reading: an answer that started
    /// before an invalidation is about a file that has since been written, and is thrown away. Returns whether the
    /// window has to be woken.
    private func keep(_ arrived: [String: Facts], failed: [String], paths: [String], commits dates: [String: Date]?,
                      root: String, generation: Int) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        for path in paths { reading.remove(path) }
        if dates != nil { walking.remove(root) }
        guard (generations[root] ?? 0) == generation else { return false }
        for (path, value) in arrived { facts[path] = value }
        for path in failed { unreadable.insert(path) }
        if let dates { commits[root] = dates }
        versions[root, default: 0] += 1
        guard !waking.contains(root) else { return false }
        waking.insert(root)
        return true
    }

    /// The window has been woken for that repository.
    private func awake(_ root: String) {
        lock.lock()
        waking.remove(root)
        lock.unlock()
    }

    /// Forgets these files' size and write time — and that they were unreadable, in case they are back — so the next
    /// draw reads them again. A save, a rollback, a delete, a checkout all come through here.
    func invalidate(paths: [String], root: URL) {
        guard !paths.isEmpty else { return }
        lock.lock()
        for path in paths {
            facts.removeValue(forKey: path)
            unreadable.remove(path)
            reading.remove(path)
        }
        generations[root.path, default: 0] += 1
        versions[root.path, default: 0] += 1
        lock.unlock()
    }

    /// Forgets every file's size and write time: a checkout, a pull or a rollback of many files makes them all
    /// uncertain, and they are cheap to read again.
    func invalidateAll(root: URL) {
        let prefix = root.path.hasSuffix("/") ? root.path : root.path + "/"
        lock.lock()
        facts = facts.filter { !$0.key.hasPrefix(prefix) && $0.key != root.path }
        unreadable = unreadable.filter { !$0.hasPrefix(prefix) && $0 != root.path }
        reading = reading.filter { !$0.hasPrefix(prefix) && $0 != root.path }
        generations[root.path, default: 0] += 1
        versions[root.path, default: 0] += 1
        lock.unlock()
    }

    /// Forgets a repository's commit times, so the next draw walks the log again (a commit, a pull, a checkout).
    func forgetCommits(root: URL) {
        lock.lock()
        commits.removeValue(forKey: root.path)
        walking.remove(root.path)
        generations[root.path, default: 0] += 1
        versions[root.path, default: 0] += 1
        lock.unlock()
    }

    /// One `git log` walk for the whole repository: newest commit first, so the first time a path is seen is its last.
    private static func walkCommits(root: URL) async -> [String: Date] {
        var map: [String: Date] = [:]
        let arguments = ["-c", "core.quotepath=false", "log", "--no-renames", "--name-only", "--format=@@%ct", "-n", "3000"]
        guard let data = try? await Git.run(arguments, in: root), data.count < 24_000_000 else { return map }
        var current = Date.distantPast
        for line in String(decoding: data, as: UTF8.self).split(separator: "\n", omittingEmptySubsequences: true) {
            if line.hasPrefix("@@") {
                if let seconds = Double(line.dropFirst(2)) { current = Date(timeIntervalSince1970: seconds) }
            } else if map[String(line)] == nil {
                map[String(line)] = current
            }
        }
        return map
    }
}
