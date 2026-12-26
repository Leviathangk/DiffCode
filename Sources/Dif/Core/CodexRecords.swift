import Foundation

/// The records Codex, OpenAI's coding agent, keeps of its sessions on this Mac (#206), read to tell which of its turns changed a
/// file and what had been asked for. They are only read, and nothing of them is kept anywhere else.
///
/// A session is a file of JSON lines, `sessions/2026/12/26/rollout-<time>-<id>.jsonl`, packed as `.jsonl.zst` once it is a week
/// old. How they are written is Codex's own business and may change: what does not read as expected is passed over.
enum CodexRecords {
    /// Where Codex keeps its things.
    static var home: URL {
        if let named = ProcessInfo.processInfo.environment["CODEX_HOME"], !named.isEmpty { return URL(fileURLWithPath: named, isDirectory: true) }
        return FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".codex", isDirectory: true)
    }

    /// Whether there are any.
    static func exist(in home: URL = CodexRecords.home) -> Bool {
        ["sessions", "archived_sessions"].contains { FileManager.default.fileExists(atPath: home.appendingPathComponent($0).path) }
    }

    // MARK: Sessions

    /// A session, by what the first line of its file says.
    struct Session: Sendable, Equatable {
        var file: URL
        /// The folder it was started in, and the address of the repository there.
        var folder: String
        var repository: String?
        /// The conversation it is part of: a helper's session belongs to the one it was started from, named by its id.
        var conversation: String

        /// The file's name without what tells how it is packed.
        var name: String { Self.name(file) }

        static func name(_ file: URL) -> String {
            let name = file.lastPathComponent
            return name.hasSuffix(".zst") ? String(name.dropLast(4)) : name
        }
    }

    /// The files of all sessions, the latest first: their names begin with when they were started.
    static func files(in home: URL = CodexRecords.home) -> [URL] {
        var found: [URL] = []
        for folder in ["sessions", "archived_sessions"] {
            // Nothing is listed of a link itself: the folder may have been moved to another disk.
            let folder = home.appendingPathComponent(folder, isDirectory: true).resolvingSymlinksInPath()
            let files = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: nil)
            while let file = files?.nextObject() as? URL {
                let name = Session.name(file)
                if name.hasPrefix("rollout-"), name.hasSuffix(".jsonl") { found.append(file) }
            }
        }
        return found.sorted { $0.lastPathComponent > $1.lastPathComponent }
    }

    static func session(_ file: URL) -> Session? {
        var session: Session?
        RecordLines.forEach(in: file, piece: 1 << 16) { line in
            // Not taken apart as a whole: thirty kilobytes of instructions are in it. What looks like a name and its value
            // there has its quotation marks escaped.
            if let folder = text("cwd", in: line), let id = text("session_id", in: line) ?? text("id", in: line) {
                session = Session(file: file, folder: folder, repository: text("repository_url", in: line), conversation: id)
            }
            return false
        }
        return session
    }

    /// The text a line of JSON has for a name, wherever that first is.
    private static func text(_ name: String, in line: UnsafeRawBufferPointer) -> String? {
        guard let start = line.range(of: Array("\"\(name)\":\"".utf8))?.upperBound else { return nil }
        var end = start
        while end < line.count, line[end] != UInt8(ascii: "\"") { end += line[end] == UInt8(ascii: "\\") ? 2 : 1 }
        guard end < line.count else { return nil }
        return try? JSONDecoder().decode(String.self, from: Data(line[(start - 1)...end]))
    }

    // MARK: The file

    /// A file of a repository, and how to know it in a record.
    struct Place: Sendable {
        /// The repository's folder: as it was added, and with the links on the way there followed.
        let roots: [String]
        let path: String
        /// The addresses of the repository's remotes, as `address` writes them.
        let remotes: Set<String>

        init(root: URL, path: String, remotes: [String]) {
            let given = root.standardizedFileURL.path, real = root.resolvingSymlinksInPath().path
            // `resolvingSymlinksInPath` leaves out the /private that /tmp and /var lead to; the shell Codex runs in does not.
            roots = NSOrderedSet(array: [given, real, "/private" + given, "/private" + real]).array as? [String] ?? [given]
            self.path = path
            self.remotes = Set(remotes.map(CodexRecords.address))
        }

        /// Whether a session was about this repository: started in it, in a folder that holds it, or in another copy of it.
        func concerns(_ session: Session) -> Bool {
            let folder = session.folder, home = NSHomeDirectory()
            if let address = session.repository.map(CodexRecords.address), remotes.contains(address) { return true }
            return roots.contains { root in
                folder == root || folder.hasPrefix(root + "/") ||
                    // One started in the home folder may have been about anything.
                    (root.hasPrefix(folder + "/") && folder != home && !home.hasPrefix(folder + "/"))
            }
        }

        /// Where the repository's copy is that `file` is this file of: "" for this one, a folder for another; nil for another file.
        /// - Parameter isAbout: whether the session is about this repository, as `concerns` has it.
        func copy(holding file: String, _ session: Session, isAbout: Bool) -> String? {
            guard file.hasSuffix("/" + path) else { return nil }
            let folder = String(file.dropLast(path.count + 1))
            if roots.contains(folder) { return "" }
            // A linked work tree, or a clone: Codex makes one for work beside the rest, and it is gone once that is merged.
            guard isAbout else { return nil }
            if folder == session.folder, let address = session.repository.map(CodexRecords.address), remotes.contains(address) { return folder }
            guard FileManager.default.fileExists(atPath: folder) else { return path.contains("/") ? folder : nil }
            guard let theirs = CodexRecords.gitFolder(folder) else { return nil }
            return roots.contains { CodexRecords.gitFolder($0) == theirs } ? folder : nil
        }
    }

    /// The git folder the work tree at `folder` goes by, which linked ones have in common.
    private static func gitFolder(_ folder: String) -> String? {
        let git = URL(fileURLWithPath: folder).appendingPathComponent(".git")
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: git.path, isDirectory: &isDirectory) else { return nil }
        if isDirectory.boolValue { return git.resolvingSymlinksInPath().path }
        guard let said = try? String(contentsOf: git, encoding: .utf8), said.hasPrefix("gitdir: ") else { return nil }
        let named = URL(fileURLWithPath: said.dropFirst("gitdir: ".count).trimmingCharacters(in: .whitespacesAndNewlines), relativeTo: URL(fileURLWithPath: folder, isDirectory: true))
        let linked = named.deletingLastPathComponent()
        return (linked.lastPathComponent == "worktrees" ? linked.deletingLastPathComponent() : named).resolvingSymlinksInPath().path
    }

    /// A repository's address without what differs between the ways to reach it: `github.com/ihou/diffcode`.
    static func address(_ url: String) -> String {
        var text = url.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if let scheme = text.range(of: "://") {
            text = String(text[scheme.upperBound...])
        } else if let colon = text.firstIndex(of: ":"), !text[..<colon].contains("/") {
            text.replaceSubrange(colon...colon, with: "/")
        }
        var parts = text.split(separator: "/").map(String.init)
        if let host = parts.first {
            parts[0] = String((host.split(separator: "@").last ?? "").split(separator: ":").first ?? "")
        }
        text = parts.joined(separator: "/")
        return text.hasSuffix(".git") ? String(text.dropLast(4)) : text
    }

    // MARK: Turns

    /// A turn that changed the file.
    struct Turn: Sendable, Identifiable, Equatable {
        var id: String
        /// What was asked for; empty when the record does not tell.
        var prompt: String
        /// When it last changed the file.
        var date: Date
        var comparison: PatchedFile.Comparison
        /// The file was not there before, or was no more after.
        var isNew = false, isGone = false
        /// The copy of the repository it worked in, when that is another one.
        var folder: String?

        /// The first line of what was asked for that says something.
        var title: String {
            prompt.split(whereSeparator: \.isNewline).lazy.map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? ""
        }
    }

    /// One change of the file as it is written down.
    fileprivate struct Edit: Sendable {
        enum What { case write(String), delete(String), patch(String) }
        var turn: String
        /// The change's id, and the file it was of.
        var id: String, file: String
        var date: Date
        var what: What
        var folder: String
    }

    /// What tells the kinds of lines apart, near their beginning.
    private enum Kind {
        case change, message, turn

        private static let marks: [(kind: Kind, text: [UInt8])] = {
            let names: [(Kind, String)] = [
                (.change, "FileChange"), (.change, "patch_apply_end"), (.message, "UserMessage"), (.message, "user_message"),
                (.turn, "turn_context"), (.turn, "task_started"), (.turn, "turn_started"),
            ]
            return names.map { ($0.0, Array("\"\($0.1)\"".utf8)) }
        }()

        static func of(_ line: UnsafeRawBufferPointer) -> Kind? {
            let head = UnsafeRawBufferPointer(rebasing: line.prefix(700))
            return marks.first { head.range(of: $0.text) != nil }?.kind
        }
    }

    /// What a line is about, and when it was written.
    private static func payload(_ line: UnsafeRawBufferPointer) -> (payload: [String: Any], date: Date?)? {
        guard let object = try? JSONSerialization.jsonObject(with: Data(line)) as? [String: Any], let payload = object["payload"] as? [String: Any] else { return nil }
        let date = (object["timestamp"] as? String).flatMap { try? Date($0, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)) }
        return (payload, date)
    }

    /// The files a line says were changed, and how; none for a change that failed.
    private static func changes(_ payload: [String: Any]) -> [String: [String: Any]] {
        let item = payload["item"] as? [String: Any] ?? payload
        guard item["status"] as? String ?? "completed" == "completed", item["success"] as? Bool != false else { return [:] }
        return item["changes"] as? [String: [String: Any]] ?? [:]
    }

    /// What a session's record tells: which files it changed, how it changed the one asked about, what was asked for, and which
    /// turn another goes back to.
    struct Account: Sendable {
        /// As the record names them.
        private(set) var files: Set<String> = []
        fileprivate private(set) var edits: [Edit] = []
        /// Each with the turn it was asked in.
        fileprivate private(set) var asked: [(turn: String, text: String)] = []
        fileprivate private(set) var roots: [String: String] = [:]
        fileprivate private(set) var askedBefore: [String: String] = [:]

        var tellsOfTheFile: Bool { !edits.isEmpty }

        init(_ session: Session, of place: Place, stopped: () -> Bool) {
            var current = ""
            let isAbout = place.concerns(session)
            func take(_ line: UnsafeRawBufferPointer, _ kind: Kind) {
                guard let (payload, written) = payload(line) else { return }
                switch kind {
                case .message:
                    if let text = Self.text(payload) { asked.append((payload["turn_id"] as? String ?? current, text)) }
                case .turn:
                    guard let turn = payload["turn_id"] as? String else { return }
                    current = turn
                    if let root = payload["root_turn_id"] as? String { roots[turn] = root }
                    if askedBefore[turn] == nil, let last = asked.last { askedBefore[turn] = last.turn }
                case .change:
                    // Older records do not say with a change which turn it is of.
                    let named = payload["turn_id"] as? String ?? "", turn = named.isEmpty ? current : named
                    let item = payload["item"] as? [String: Any] ?? payload
                    let id = (item["id"] ?? item["call_id"]) as? String ?? ""
                    let finished = (payload["completed_at_ms"] as? NSNumber).map { Date(timeIntervalSince1970: $0.doubleValue / 1000) }
                    for (file, change) in changes(payload) {
                        let moved = change["move_path"] as? String
                        files.insert(file)
                        if let moved { files.insert(moved) }
                        guard let folder = place.copy(holding: file, session, isAbout: isAbout) ?? moved.flatMap({ place.copy(holding: $0, session, isAbout: isAbout) }),
                              let what = Self.what(change) else { continue }
                        edits.append(Edit(turn: turn, id: id, file: file, date: finished ?? written ?? .distantPast, what: what, folder: folder))
                    }
                }
            }
            RecordLines.forEach(in: session.file, stopped: stopped) { line in
                // What JSON is read into would pile up until the whole session is through.
                if let kind = Kind.of(line) { autoreleasepool { take(line, kind) } }
                return true
            }
        }

        private static func what(_ change: [String: Any]) -> Edit.What? {
            switch change["type"] as? String {
            case "add": .write(change["content"] as? String ?? "")
            case "delete": .delete(change["content"] as? String ?? "")
            case "update": .patch(change["unified_diff"] as? String ?? "")
            default: nil
            }
        }

        /// What a person wrote, without what an editor put before it on its own account; nil for a line that is no message.
        private static func text(_ payload: [String: Any]) -> String? {
            var text: String
            if payload["type"] as? String == "user_message" {
                text = payload["message"] as? String ?? ""
            } else {
                guard let item = payload["item"] as? [String: Any], item["type"] as? String == "UserMessage" else { return nil }
                let parts = item["content"] as? [[String: Any]] ?? []
                text = parts.compactMap { $0["type"] as? String == "text" ? $0["text"] as? String : nil }.joined(separator: "\n")
                if text.isEmpty, parts.contains(where: { ($0["type"] as? String)?.hasSuffix("image") == true }) { text = L("[Image]", "[图片]") }
            }
            if let request = text.range(of: "## My request for Codex:") { text = String(text[request.upperBound...]) }
            return text.trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    /// The turns of one conversation that changed the file, by what its sessions tell.
    static func turns(_ accounts: [Account]) -> [Turn] {
        var asked: [String: [String]] = [:], edits: [Edit] = [], seen: Set<[String]> = []
        var roots: [String: String] = [:], askedBefore: [String: String] = [:]
        for account in accounts {
            // A session begun from another may have that one's lines in it as well.
            for (turn, text) in account.asked where asked[turn]?.contains(text) != true { asked[turn, default: []].append(text) }
            edits += account.edits.filter { $0.id.isEmpty || seen.insert([$0.turn, $0.id, $0.file]).inserted }
            roots.merge(account.roots) { $1 }
            askedBefore.merge(account.askedBefore) { first, _ in first }
        }
        /// The turn a person began that led to `turn`. A helper's leads there, and one Codex went on with by itself.
        func origin(of turn: String) -> String {
            let root = roots[turn] ?? turn
            return asked[root] != nil ? root : askedBefore[turn] ?? root
        }
        return Dictionary(grouping: edits) { origin(of: $0.turn) }.map { id, edits in turn(id, edits, asked: asked[id] ?? []) }
    }

    private static func turn(_ id: String, _ edits: [Edit], asked: [String]) -> Turn {
        var made = PatchedFile.Comparison(), file = PatchedFile(), isNew = false
        let edits = edits.enumerated().sorted { ($0.element.date, $0.offset) < ($1.element.date, $1.offset) }.map(\.element)
        for (index, edit) in edits.enumerated() {
            func take() -> Bool {
                switch edit.what {
                case .write(let text): file.write(text)
                case .delete(let text): file.delete(text)
                case .patch(let diff): file.apply(diff)
                }
            }
            if !take() {
                // Something else changed the file since the patch before: from here on it stands by itself.
                made.append(file.comparison)
                file = PatchedFile()
                _ = take()
            }
            if index == 0 { isNew = file.isNew }
        }
        let isGone = file.isGone
        made.append(file.comparison)
        return Turn(id: id, prompt: asked.filter { !$0.isEmpty }.joined(separator: "\n\n"), date: edits.last?.date ?? .distantPast, comparison: made,
                    isNew: isNew, isGone: isGone, folder: edits.last { !$0.folder.isEmpty }?.folder)
    }
}

/// The sessions there are, and which files each changed: read once and remembered while DiffCode runs, for as long as no more is
/// written to their records.
actor CodexSessions {
    static let shared = CodexSessions()

    private var known: [String: CodexRecords.Session] = [:]
    private var changed: [URL: (size: Int, files: Set<String>)] = [:]

    /// A conversation while its sessions are looked through, some at a time.
    private final class Conversation: @unchecked Sendable {
        let sessions: [CodexRecords.Session]
        private let lock = NSLock()
        /// Which of them are through, and what each told: nothing where it is known not to have changed the file.
        private var read: [Int: CodexRecords.Account?] = [:]

        init(_ sessions: [CodexRecords.Session]) { self.sessions = sessions }

        /// One more is through. What all of them told, once it was the last and any told of the file.
        func finish(_ index: Int, _ account: CodexRecords.Account?) -> [Int: CodexRecords.Account?]? {
            lock.withLock {
                read[index] = .some(account)
                guard read.count == sessions.count else { return nil }
                defer { read = [:] }
                return read.values.contains { $0?.tellsOfTheFile == true } ? read : nil
            }
        }
    }

    private func session(_ file: URL) -> CodexRecords.Session? {
        let name = CodexRecords.Session.name(file)
        // One without a first line yet is only just being started: looked at again next time.
        guard var session = known[name] ?? CodexRecords.session(file) else { return nil }
        // It may have been packed since.
        session.file = file
        known[name] = session
        return session
    }

    /// In which of these repositories Codex was ever used.
    func know(_ places: [CodexRecords.Place], in home: URL = CodexRecords.home) async -> [Bool] {
        var found = places.map { _ in false }
        for file in CodexRecords.files(in: home) {
            if Task.isCancelled || !found.contains(false) { break }
            guard let session = session(file) else { continue }
            for (index, place) in places.enumerated() where !found[index] && place.concerns(session) { found[index] = true }
            await Task.yield()
        }
        return found
    }

    /// Every session, the latest first.
    func all(in home: URL = CodexRecords.home) async -> [CodexRecords.Session] {
        let files = CodexRecords.files(in: home)
        let unread = files.filter { known[CodexRecords.Session.name($0)] == nil }
        var read: [(name: String, session: CodexRecords.Session?)] = []
        await Self.each(unread) { CodexRecords.session($0) } _: { read.append((CodexRecords.Session.name($0), $1)) }
        for one in read { known[one.name] = one.session }
        return files.compactMap(session)
    }

    /// What was found so far, the latest first, and how many of the sessions were looked through.
    struct Progress: Sendable {
        var turns: [CodexRecords.Turn] = []
        var done = 0, total = 0
        /// Those about the file's repository are all through; the rest changes a file of it now and then.
        var isNearlyAll = false
    }

    /// Looks for the turns that changed a file in every session, those about its repository first. `report` hears of what was
    /// found, and now and then of how far it is; the last time when all is done, unless the task was cancelled.
    nonisolated func look(for place: CodexRecords.Place, in home: URL = CodexRecords.home, _ report: @Sendable (Progress) -> Void) async {
        let sessions = await all(in: home)
        // A helper's session goes with the one it was started from.
        let conversations = Dictionary(grouping: sessions, by: \.conversation)
        var order: [String] = [], met: Set<String> = []
        for session in sessions where met.insert(session.conversation).inserted { order.append(session.conversation) }
        let about = order.filter { conversations[$0]?.contains(where: place.concerns) == true }, first = Set(about)
        func parts(_ ids: [String]) -> [(of: Conversation, index: Int)] {
            let parts = ids.compactMap { conversations[$0].map(Conversation.init) }.flatMap { conversation in conversation.sessions.indices.map { (of: conversation, index: $0) } }
            // The odd one of hundreds of megabytes is read beside all the others: begun last, it would be waited for.
            let isGiant = parts.map { Self.size(of: $0.of.sessions[$0.index].file) >> 28 }
            return parts.indices.sorted { (-isGiant[$0], $0) < (-isGiant[$1], $1) }.map { parts[$0] }
        }
        let mine = parts(about), all = mine + parts(order.filter { !first.contains($0) })
        var left = mine.count, progress = Progress(total: all.count, isNearlyAll: mine.isEmpty), reported = ContinuousClock.now
        await Self.each(Array(all.enumerated())) { part in
            await self.turns(of: place, in: part.element.of, part.element.index)
        } _: { part, turns in
            progress.done += 1
            if part.offset < mine.count { left -= 1 }
            progress.isNearlyAll = left == 0
            if !turns.isEmpty { progress.turns = (progress.turns + turns).sorted { ($0.date, $0.id) > ($1.date, $1.id) } }
            if !turns.isEmpty || reported.duration(to: .now) > .milliseconds(100), !Task.isCancelled, progress.done < progress.total {
                report(progress)
                reported = .now
            }
        }
        if !Task.isCancelled { report(progress) }
    }

    /// Looks through one session of a conversation. The turns come with the last of them.
    private nonisolated func turns(of place: CodexRecords.Place, in conversation: Conversation, _ index: Int) async -> [CodexRecords.Turn] {
        let session = conversation.sessions[index]
        guard let read = conversation.finish(index, await mayTell(session, of: place) ? account(session, of: place) : nil) else { return [] }
        var accounts: [CodexRecords.Account] = []
        for (index, session) in conversation.sessions.enumerated() {
            // The conversation's own session has what was asked for, whether it changed the file or not.
            if let account = read[index] ?? nil { accounts.append(account) } else if session.name.contains(session.conversation) { accounts.append(await account(session, of: place)) }
        }
        return CodexRecords.turns(accounts)
    }

    /// Whether a session has something to tell of the file. One that was read before is known to have changed it, or not to.
    private nonisolated func mayTell(_ session: CodexRecords.Session, of place: CodexRecords.Place) async -> Bool {
        guard let files = await files(session.file, Self.size(of: session.file)) else { return true }
        let isAbout = place.concerns(session)
        return files.contains { place.copy(holding: $0, session, isAbout: isAbout) != nil }
    }

    private nonisolated func account(_ session: CodexRecords.Session, of place: CodexRecords.Place) async -> CodexRecords.Account {
        let size = Self.size(of: session.file)
        let account = CodexRecords.Account(session, of: place) { Task.isCancelled }
        if !Task.isCancelled { await remember(account.files, session.file, size) }
        return account
    }

    private static func size(of file: URL) -> Int { (try? FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int) ?? 0 }

    private func files(_ file: URL, _ size: Int) -> Set<String>? { changed[file].flatMap { $0.size == size ? $0.files : nil } }

    private func remember(_ files: Set<String>, _ file: URL, _ size: Int) { changed[file] = (size, files) }

    /// Does `work` for all `items`, some at a time, in half as many tasks as there are cores. `done` hears of one after another, but
    /// not on the actor: what is kept there is not for it to change.
    private static func each<Item: Sendable, Result: Sendable>(_ items: [Item], _ work: @escaping @Sendable (Item) async -> Result,
                                                               _ done: (Item, Result) -> Void) async {
        await withTaskGroup(of: (Int, Result).self) { group in
            var next = 0
            func start() {
                guard next < items.count, !Task.isCancelled else { return }
                let index = next, item = items[index]
                group.addTask { (index, await work(item)) }
                next += 1
            }
            for _ in 0..<max(2, ProcessInfo.processInfo.activeProcessorCount / 2) { start() }
            for await (index, result) in group {
                done(items[index], result)
                start()
            }
        }
    }
}
