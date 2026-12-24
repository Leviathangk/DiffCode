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
/// Nothing here touches the disk, git or the main thread while a row is being built: `knownFacts` and `commitDates`
/// only read what has already been read, and `request` does the reading on a background task, then asks the window to
/// build its rows again. So a repository of any size scrolls at the speed it always did, and what a row shows follows
/// the disk: a save (`invalidate`) or a commit (`forgetCommits`) is read afresh the next time the tree is drawn.
final class FileDetails: @unchecked Sendable {
    static let shared = FileDetails()

    private struct Facts {
        var size: Int64
        var modified: Date
    }

    private let lock = NSLock()
    /// Absolute path → size and write time.
    private var facts: [String: Facts] = [:]
    /// Repository root's path → relative path → last commit date.
    private var commits: [String: [String: Date]] = [:]
    /// Paths whose size and write time are being read, so a redraw does not ask twice.
    private var reading: Set<String> = []
    /// Repositories whose walk is running.
    private var walking: Set<String> = []
    /// Bumped whenever something arrives, so the rows are built again with it.
    private var version = 0
    private var waking = false

    /// How the window hears that the numbers have arrived.
    @MainActor static var onArrive: (() -> Void)?

    private static let dateFormat = "yyyy/M/d HH:mm"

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
        let formatter = DateFormatter()
        formatter.dateFormat = dateFormat
        return formatter.string(from: date)
    }

    /// What has already been read of a file; nil until `request` has been round. Never touches the disk.
    func knownFacts(atPath path: String) -> (size: Int64, modified: Date)? {
        lock.lock()
        defer { lock.unlock() }
        guard let facts = facts[path] else { return nil }
        return (facts.size, facts.modified)
    }

    /// The commit times read for a repository so far; nil while none have been.
    func commitDates(root: URL) -> [String: Date]? {
        lock.lock()
        defer { lock.unlock() }
        return commits[root.path]
    }

    /// How many times something has arrived; the rows are rebuilt when it changes.
    var readVersion: Int {
        lock.lock()
        defer { lock.unlock() }
        return version
    }

    /// Reads, on a background task, whatever is not known yet: `paths` (absolute) and, once per repository, the
    /// commit times of `root`. Arrivals are handed to `onArrive` on the main actor.
    func request(paths: [String], root: URL) {
        var missingPaths: [String] = []
        var walk = false
        do {
            lock.lock()
            for path in paths where facts[path] == nil && !reading.contains(path) {
                reading.insert(path)
                missingPaths.append(path)
            }
            if commits[root.path] == nil && !walking.contains(root.path) {
                walking.insert(root.path)
                walk = true
            }
            lock.unlock()
        }
        guard !missingPaths.isEmpty || walk else { return }
        let rootPath = root.path
        Task.detached(priority: .utility) { [self] in
            var arrived: [String: Facts] = [:]
            for path in missingPaths {
                if let attributes = try? FileManager.default.attributesOfItem(atPath: path),
                   let size = (attributes[.size] as? NSNumber)?.int64Value,
                   let modified = attributes[.modificationDate] as? Date {
                    arrived[path] = Facts(size: size, modified: modified)
                }
            }
            var dates: [String: Date]?
            if walk {
                dates = await Self.walkCommits(root: root)
            }
            guard self.keep(arrived, paths: missingPaths, commits: dates, root: rootPath) else { return }
            await MainActor.run {
                Self.onArrive?()
                self.awake()
            }
        }
    }

    /// Keeps what the background task read. Returns whether the window has to be woken: the first arrival does the
    /// waking, and the ones that follow it are already on their way to a redraw.
    private func keep(_ arrived: [String: Facts], paths: [String], commits dates: [String: Date]?, root: String) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        for (path, value) in arrived { facts[path] = value }
        for path in paths { reading.remove(path) }
        if let dates {
            commits[root] = dates
            walking.remove(root)
        }
        version += 1
        let wake = !waking
        if wake { waking = true }
        return wake
    }

    /// The window has been woken.
    private func awake() {
        lock.lock()
        waking = false
        lock.unlock()
    }

    /// Forgets a file's size and write time, so the next draw reads it again (a save, a rollback, a delete).
    func invalidate(atPath path: String) {
        lock.lock()
        facts.removeValue(forKey: path)
        reading.remove(path)
        version += 1
        lock.unlock()
    }

    /// Forgets every file's size and write time: a whole-file write elsewhere (a checkout, a pull, a rollback of many
    /// files) makes them all uncertain, and they are cheap to read again.
    func invalidateAll() {
        lock.lock()
        facts.removeAll()
        reading.removeAll()
        version += 1
        lock.unlock()
    }

    /// Forgets a repository's commit times, so the next draw walks the log again (a commit, a pull, a checkout).
    func forgetCommits(root: URL) {
        lock.lock()
        commits.removeValue(forKey: root.path)
        walking.remove(root.path)
        version += 1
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
