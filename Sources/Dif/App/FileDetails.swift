import Foundation

/// What the file tree shows to the right of a file's name while File Details is on: how big the file is, when it was
/// last written, and when git last committed it.
struct TreeFileDetail: Equatable {
    var size: Int64
    var modified: Date
    /// The file's last commit; nil for a file git does not track, one last committed further back than the walk goes, or
    /// one whose commit times are still being read.
    var committed: Date?
}

/// The numbers behind the tree's details column.
///
/// Building rows never waits for the disk or git: `fill` puts on them what has been read, and asks for the rest on a
/// background task, which has the window build its rows again when something new came of it.
///
/// Two things keep the numbers true:
/// - `changed` reads again whatever is known of the files a refresh names. The old numbers stay until the new ones are
///   there, so nothing blinks; one that changes while it is being read is read once more after that.
/// - a file that cannot be read (deleted in the work tree) is remembered as such, and asked for again only once it
///   changes.
final class FileDetails: @unchecked Sendable {
    static let shared = FileDetails()

    struct Facts: Equatable, Sendable {
        var size: Int64
        var modified: Date
    }

    /// What is known of one repository. Paths are relative to it.
    private struct Repository {
        /// A file that was asked for and could not be read has nil.
        var facts: [String: Facts?] = [:]
        var reading: Set<String> = []
        /// Files that changed while they were being read.
        var again: Set<String> = []
        /// Path → its last commit; nil until git's log has been read.
        var commits: [String: Date]?
        var isWalking = false
        /// HEAD moved while git's log was being read.
        var walksAgain = false
        var version = 0
    }

    /// Reads one file. Another one in tests.
    private let readFacts: @Sendable (String) -> Facts?
    private let lock = NSLock()
    /// By the path of the repository's folder.
    private var repositories: [String: Repository] = [:]

    init(reading readFacts: @escaping @Sendable (String) -> Facts? = { FileDetails.facts(atPath: $0) }) {
        self.readFacts = readFacts
    }

    /// How the window hears that there is something new to show.
    @MainActor static var onArrive: ((URL) -> Void)?

    /// Written alike on every platform, whatever the language.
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

    // MARK: For the rows

    /// Puts what has been read on the rows of files, and asks for what has not. Ignored files are left out: git never
    /// names them in its status, so nothing would tell that their numbers are old.
    func fill(_ rows: inout [TreeRow], root: URL) {
        var missing: [String] = []
        lock.withLock {
            let known = repositories[root.path]
            for i in rows.indices where !rows[i].isDirectory && !rows[i].isIgnored {
                let path = rows[i].path
                switch known?.facts[path] {
                case .some(.some(let facts)):
                    rows[i].detail = TreeFileDetail(size: facts.size, modified: facts.modified, committed: known?.commits?[path])
                case .some(.none): break
                case .none: missing.append(path)
                }
            }
        }
        request(missing, root: root)
    }

    /// How many times there was something new of a repository: its rows are built again when it moves.
    func version(root: URL) -> Int {
        lock.withLock { repositories[root.path]?.version ?? 0 }
    }

    /// Reads whatever of `paths` is neither known nor being read and, once per repository, its commit times.
    func request(_ paths: [String], root: URL) {
        var unread: [String] = []
        var walks = false
        lock.withLock {
            var repository = repositories[root.path] ?? Repository()
            unread = paths.filter { repository.facts[$0] == nil && repository.reading.insert($0).inserted }
            walks = repository.commits == nil && !repository.isWalking
            if walks { repository.isWalking = true }
            if walks || !unread.isEmpty { repositories[root.path] = repository }
        }
        read(unread, root: root)
        if walks { walk(root: root) }
    }

    // MARK: Following the repository

    /// A refresh found these files changed, or no longer changed: what is known of them is read again, whether or not
    /// git's status is another one, since a file can be saved twice and be "modified, one line" both times. With HEAD
    /// moved (a commit, a pull, a checkout) any file may be another one, and the commit times are.
    func changed(_ paths: [String], headMoved: Bool, root: URL) {
        var unread: [String] = []
        var walks = false
        lock.withLock {
            guard var repository = repositories[root.path] else { return }
            // A set: with the staging area a file can be named twice.
            for path in headMoved ? Set(repository.facts.keys).union(repository.reading) : Set(paths) {
                if repository.reading.contains(path) {
                    repository.again.insert(path)
                } else if repository.facts[path] != nil {
                    repository.reading.insert(path)
                    unread.append(path)
                }
            }
            if headMoved {
                if repository.isWalking {
                    repository.walksAgain = true
                } else if repository.commits != nil {
                    repository.isWalking = true
                    walks = true
                }
            }
            repositories[root.path] = repository
        }
        read(unread, root: root)
        if walks { walk(root: root) }
    }

    /// Lets go of all that is known of a repository, or of every one: the column was switched off, a project removed.
    func forget(root: URL? = nil) {
        lock.withLock {
            if let root { repositories[root.path] = nil } else { repositories = [:] }
        }
    }

    // MARK: Reading

    private func read(_ paths: [String], root: URL) {
        guard !paths.isEmpty else { return }
        Task.detached(priority: .utility) { [self] in
            var unread = paths
            while !unread.isEmpty {
                unread = keep(unread.map { ($0, readFacts(root.path + "/" + $0)) }, root: root)
            }
        }
    }

    private static func facts(atPath path: String) -> Facts? {
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: path),
              attributes[.type] as? FileAttributeType != .typeDirectory, // a submodule
              let size = (attributes[.size] as? NSNumber)?.int64Value,
              let modified = attributes[.modificationDate] as? Date else { return nil }
        return Facts(size: size, modified: modified)
    }

    /// Keeps what was read; returns the files that changed meanwhile, to be read once more.
    private func keep(_ read: [(path: String, facts: Facts?)], root: URL) -> [String] {
        var unread: [String] = []
        var isNews = false
        lock.withLock {
            guard var repository = repositories[root.path] else { return }
            for (path, facts) in read {
                if repository.facts[path] != .some(facts) {
                    isNews = true
                    repository.facts.updateValue(facts, forKey: path)
                }
                if repository.again.remove(path) != nil { unread.append(path) } else { repository.reading.remove(path) }
            }
            if isNews { repository.version += 1 }
            repositories[root.path] = repository
        }
        if isNews { announce(root) }
        return unread
    }

    private func walk(root: URL) {
        Task.detached(priority: .utility) { [self] in
            while keep(commits: await Self.commitDates(root: root), root: root) {}
        }
    }

    /// Keeps the commit times; returns whether HEAD moved meanwhile, so git's log is read once more.
    private func keep(commits: [String: Date], root: URL) -> Bool {
        var walksAgain = false
        var isNews = false
        lock.withLock {
            guard var repository = repositories[root.path] else { return }
            isNews = repository.commits != commits
            walksAgain = repository.walksAgain
            repository.commits = commits
            repository.walksAgain = false
            repository.isWalking = walksAgain
            if isNews { repository.version += 1 }
            repositories[root.path] = repository
        }
        if isNews { announce(root) }
        return walksAgain
    }

    private func announce(_ root: URL) {
        Task { @MainActor in Self.onArrive?(root) }
    }

    /// One walk of git's log for the whole repository: newest commit first, so the first time a path is seen is its last.
    private static func commitDates(root: URL) async -> [String: Date] {
        var dates: [String: Date] = [:]
        let arguments = ["-c", "core.quotepath=false", "log", "--no-renames", "--name-only", "--format=@@%ct", "-n", "3000"]
        guard let data = try? await Git.run(arguments, in: root), data.count < 24_000_000 else { return dates }
        var current = Date.distantPast
        for line in String(decoding: data, as: UTF8.self).split(separator: "\n") {
            if line.hasPrefix("@@"), let seconds = Double(line.dropFirst(2)) {
                current = Date(timeIntervalSince1970: seconds)
            } else if dates[String(line)] == nil {
                dates[String(line)] = current
            }
        }
        return dates
    }
}
