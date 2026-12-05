import Foundation

/// A computer reached with the system's `ssh` (#13), as the user names it: an alias from `~/.ssh/config`, `server`,
/// `me@server`, `server:2222`. The system's ssh does the rest (keys, the agent, ProxyJump, known hosts).
struct SSHTarget: Hashable, Sendable {
    var user: String?
    var host: String
    var port: Int?

    init(user: String? = nil, host: String, port: Int? = nil) {
        self.user = user
        self.host = host
        self.port = port
    }

    /// nil for anything ssh would not take as a destination, or could take as an option (a leading dash).
    init?(parsing text: String) {
        var rest = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if rest.lowercased().hasPrefix("ssh://") { rest.removeFirst("ssh://".count) }
        while rest.hasSuffix("/") { rest.removeLast() }
        var user: String?
        if let at = rest.lastIndex(of: "@") {
            user = String(rest[..<at])
            rest = String(rest[rest.index(after: at)...])
        }
        var port: Int?
        if let colon = rest.lastIndex(of: ":") {
            guard let number = Int(rest[rest.index(after: colon)...]), (1...65535).contains(number) else { return nil }
            port = number
            rest = String(rest[..<colon])
        }
        guard Self.isName(rest), user.map(Self.isName) ?? true else { return nil }
        self.init(user: user, host: rest, port: port)
    }

    /// Letters, digits, `.`, `_`, `-`; not starting with a dash.
    private static func isName(_ text: String) -> Bool {
        guard let first = text.first, first != "-" else { return false }
        return text.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "_" || $0 == "-") }
    }

    /// "me@server", "server": what ssh is given as the destination.
    var destination: String { user.map { "\($0)@\(host)" } ?? host }

    /// "me@server:2222", "server".
    var label: String { port.map { "\(destination):\($0)" } ?? destination }

    /// ssh's arguments naming this computer, the destination last.
    var arguments: [String] { (port.map { ["-p", String($0)] } ?? []) + [destination] }
}

/// A folder on another computer as typed (#13): `me@server:/srv/app`, `server:~/app` and `server:app` (from the home
/// folder, as scp takes them), or `ssh://me@server:2222/srv/app` (the only way to give a port).
struct SSHLocation: Equatable, Sendable {
    var target: SSHTarget
    /// Absolute, or from the home folder when `fromHome` (empty for the home folder itself).
    var path: String
    var fromHome: Bool

    init(target: SSHTarget, path: String, fromHome: Bool) {
        self.target = target
        self.path = path
        self.fromHome = fromHome
    }

    init?(parsing text: String) {
        let line = text.trimmingCharacters(in: .whitespacesAndNewlines)
        var hostPart: String, pathPart: String
        if line.lowercased().hasPrefix("ssh://") {
            let rest = line.dropFirst("ssh://".count)
            let slash = rest.firstIndex(of: "/") ?? rest.endIndex
            hostPart = String(rest[..<slash])
            pathPart = String(rest[slash...])
            // `ssh://server/~/app` names a folder in the home folder.
            if pathPart.hasPrefix("/~") { pathPart.removeFirst() }
        } else {
            // `[user@]host:path`: neither the user nor the computer has a colon in its name (the path may hold `@`).
            guard let colon = line.firstIndex(of: ":") else { return nil }
            hostPart = String(line[..<colon])
            pathPart = String(line[line.index(after: colon)...])
        }
        guard let target = SSHTarget(parsing: hostPart), !pathPart.contains("\0") else { return nil }
        while pathPart.count > 1, pathPart.hasSuffix("/") { pathPart.removeLast() }
        if pathPart.hasPrefix("/") {
            self.init(target: target, path: pathPart, fromHome: false)
        } else {
            var relative = pathPart
            if relative == "~" { relative = "" } else if relative.hasPrefix("~/") { relative.removeFirst(2) }
            guard !relative.hasPrefix("~") else { return nil }
            self.init(target: target, path: relative, fromHome: true)
        }
    }

    /// The folder as a shell word there (the home folder is the shell's to know).
    var shellWord: String {
        guard fromHome else { return SSH.quote(path) }
        return path.isEmpty ? "\"$HOME\"" : "\"$HOME\"/" + SSH.quote(path)
    }

    /// "me@server:/srv/app", "server:~/app".
    var label: String { "\(target.label):" + (fromHome ? (path.isEmpty ? "~" : "~/" + path) : path) }
}

extension URL {
    /// A repository on another computer: `ssh://me@server:2222/srv/app`.
    static func ssh(_ target: SSHTarget, path: String) -> URL {
        var components = URLComponents()
        components.scheme = "ssh"
        components.user = target.user
        components.host = target.host
        components.port = target.port
        components.path = path.hasPrefix("/") ? path : "/" + path
        // Every part was checked by SSHTarget, so this always makes a URL.
        return components.url ?? URL(fileURLWithPath: path)
    }

    /// On another computer, reached with ssh (#13): no file of it is on this one.
    var isSSH: Bool { scheme == "ssh" }

    var sshTarget: SSHTarget? {
        guard isSSH, let host, !host.isEmpty else { return nil }
        return SSHTarget(user: user, host: host, port: port)
    }

    /// "/srv/app" for a folder on this Mac, "me@server:/srv/app" for one on another computer: what a person reads.
    var displayPath: String {
        guard let target = sshTarget else { return path }
        return target.port == nil ? "\(target.destination):\(path)" : "ssh://\(target.label)\(path)"
    }

    /// What tells projects apart and is saved for them: the path of a folder on this Mac, the whole address of one on
    /// another computer (the same path can be on both).
    var projectKey: String {
        guard isSSH else { return standardizedFileURL.path }
        var key = absoluteString
        while key.hasSuffix("/"), key.count > "ssh://x/".count { key.removeLast() }
        return key
    }

    /// The project a saved key stands for.
    init(projectKey key: String) {
        if key.hasPrefix("ssh://"), let url = URL(string: key), url.sshTarget != nil {
            self = url
        } else {
            self = URL(fileURLWithPath: key)
        }
    }

    /// `path` from git (absolute, on the same computer as this folder) as a URL like this one.
    func sibling(atPath path: String) -> URL {
        guard let target = sshTarget else { return URL(fileURLWithPath: path) }
        return .ssh(target, path: path)
    }
}

/// What the remote side said: its exit status and both outputs.
struct SSHReply: Sendable {
    var status: Int32
    var output: Data
    var error: Data

    var errorText: String { String(decoding: error, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines) }
}

/// Why a computer could not be reached or stopped answering, in words for the person.
struct SSHError: Error, LocalizedError, Sendable {
    enum Kind: Sendable {
        /// The key or the server refused: retried only when asked, so a server that bans after failed logins does not.
        case authentication
        /// The server is not in known_hosts, or its key changed.
        case hostKey
        /// No route, no answer, a dropped connection: worth trying again by itself a while later.
        case network
        /// No shell or git that works there.
        case remote
    }

    var kind: Kind
    var target: SSHTarget
    /// What ssh or the server said, last lines first trimmed.
    var detail: String

    var errorDescription: String? {
        let host = target.label
        switch kind {
        case .authentication:
            return L("Could not log in to \(host): DiffCode uses your SSH keys and agent (no passwords). \(detail)",
                     "无法登录 \(host)：DiffCode 使用你的 SSH 密钥和 agent 登录（不支持密码）。\(detail)")
        case .hostKey:
            return L("\(host) is not a known host yet, or its key changed. Connect once in a terminal (ssh \(target.destination)) and check its key. \(detail)",
                     "\(host) 还不是已知主机，或者它的密钥变了。请先在终端里连一次（ssh \(target.destination)），确认它的密钥。\(detail)")
        case .network:
            return L("Could not reach \(host). \(detail)", "无法连接 \(host)。\(detail)")
        case .remote:
            return L("\(host): \(detail)", "\(host)：\(detail)")
        }
    }

    /// Sorts what ssh printed when it gave up.
    static func classify(_ message: String, target: SSHTarget) -> SSHError {
        let detail = message.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("@@") && !$0.hasPrefix("Warning:") }.suffix(2).joined(separator: " ")
        let lower = message.lowercased()
        let kind: Kind
        if lower.contains("host key verification failed") || lower.contains("remote host identification has changed")
            || lower.contains("no matching host key") {
            kind = .hostKey
        } else if lower.contains("permission denied") || lower.contains("too many authentication failures")
            || lower.contains("authentication failed") {
            kind = .authentication
        } else {
            kind = .network
        }
        return SSHError(kind: kind, target: target, detail: detail)
    }
}

/// Repositories on other computers (#13): each computer gets a few long-lived `ssh` connections, each running a POSIX
/// shell that DiffCode sends commands to, so a refresh costs a round trip per command rather than an ssh handshake
/// (the ssh that comes with Windows cannot share one connection between several runs, so this works the same on all
/// three). Commands' output comes back framed by its length, so file contents arrive byte for byte.
enum SSH {
    /// How a connection starts. Tests put a local shell in the place of ssh: everything after the start is the same.
    nonisolated(unsafe) static var launcher: @Sendable (SSHTarget) -> (executable: String, arguments: [String]) = { target in
        ("/usr/bin/ssh",
         configArguments + ["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3"]
         + target.arguments + ["exec /bin/sh"])
    }

    /// `-F file` when `DIF_SSH_CONFIG` names an ssh configuration to use in place of `~/.ssh/config` (tests against a
    /// server of their own, leaving the user's files alone).
    static var configArguments: [String] {
        guard let file = ProcessInfo.processInfo.environment["DIF_SSH_CONFIG"], !file.isEmpty else { return [] }
        return ["-F", file]
    }

    /// The most connections one computer gets: commands run side by side up to this many.
    static let maxSessions = 3

    /// `text` as one word for the shell, whatever it holds.
    static func quote(_ text: String) -> String {
        "'" + text.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    /// Sent first on every connection: git's settings, a folder of its own for the outputs (gone with the
    /// connection), the PATH an interactive login shell has there (where git hooks find node and the like, as on this
    /// Mac with #25; given up after a few seconds), and the helpers the commands below use.
    static let prelude = """
    unset CDPATH
    export LC_ALL=C GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 GIT_PAGER=cat
    __dc_d=$(mktemp -d "${TMPDIR:-/tmp}/diffcode.XXXXXX" 2>/dev/null || mktemp -d) || exit 97
    trap 'rm -rf "$__dc_d"' EXIT
    trap 'exit 1' HUP INT TERM PIPE
    ( "${SHELL:-/bin/sh}" -ilc 'printenv PATH' </dev/null >"$__dc_d/p" 2>/dev/null & __dc_k=$!; ( sleep 6; kill $__dc_k ) >/dev/null 2>&1 & wait $__dc_k ) >/dev/null 2>&1
    __dc_p=$(tail -n 1 "$__dc_d/p" 2>/dev/null)
    case $__dc_p in */*) PATH=$__dc_p; export PATH;; esac
    if [ "$(printf eA== | base64 -d 2>/dev/null)" = x ]; then __dc_b='base64 -d'; else __dc_b='base64 -D'; fi
    if stat -c %Y / >/dev/null 2>&1; then __dc_m='stat -c %Y'; else __dc_m='stat -f %m'; fi
    __dc_end() { __dc_s=$?; printf '\\n@@DC %s %s %s\\n' "$__dc_s" "$(wc -c <"$__dc_d/o" | tr -d ' ')" "$(wc -c <"$__dc_d/e" | tr -d ' ')"; cat "$__dc_d/o" "$__dc_d/e"; }
    printf '\\n@@DC-READY\\n'

    """

    /// One request: `command` (a shell command line) with `input` on its standard input, both outputs kept apart.
    static func request(_ command: String, input: Data?) -> String {
        var text = ""
        var source = "/dev/null"
        if let input {
            text += "$__dc_b >\"$__dc_d/i\" <<'@@DC-INPUT'\n"
            text += input.base64EncodedString(options: [.lineLength76Characters, .endLineWithLineFeed])
            text += "\n@@DC-INPUT\n"
            source = "\"$__dc_d/i\""
        }
        text += "( \(command)\n) <\(source) >\"$__dc_d/o\" 2>\"$__dc_d/e\"; __dc_end\n"
        return text
    }

    /// Runs `command` on the computer, in the shell of one of its connections.
    static func run(_ command: String, on target: SSHTarget, input: Data? = nil) async throws -> SSHReply {
        try await SSHConnection.shared(target).run(request(command, input: input))
    }

    /// `git <args>` in `directory` there, with `environment` added to git's own.
    static func git(_ args: [String], in directory: String, on target: SSHTarget, environment: [String: String] = [:],
                    input: Data? = nil) async throws -> SSHReply {
        var line = "cd -- \(quote(directory)) && "
        for (key, value) in environment.sorted(by: { $0.key < $1.key }) where key.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "_" }) {
            line += "\(key)=\(quote(value)) "
        }
        line += "git " + args.map(quote).joined(separator: " ")
        let reply = try await run(line, on: target, input: input)
        if reply.status == 127, reply.errorText.contains("git") {
            throw SSHError(kind: .remote, target: target, detail: L("git is not installed there, or not on the PATH.", "那里没有安装 git，或者它不在 PATH 里。"))
        }
        return reply
    }

    /// Drops every connection, so the next command starts afresh: after the Mac slept, its connections may be dead
    /// without ssh knowing yet, and a command on one would wait for ssh to notice.
    static func dropAllConnections() {
        SSHConnection.dropAll()
    }

    /// Forgets that a computer could not be reached, so the next command tries again now (the person asked).
    static func retry(_ target: SSHTarget) {
        SSHConnection.shared(target).forgetFailure()
    }
}

/// One `ssh` process and the shell it runs there. Used by one command at a time.
final class SSHSession: @unchecked Sendable {
    let target: SSHTarget
    private let process = Process()
    private var writer: FileHandle?
    private var reader: FileHandle?
    private var pending = Data()
    private let errorLock = NSLock()
    private var errorTail = Data()
    private(set) var isAlive = false

    init(target: SSHTarget) {
        self.target = target
    }

    /// What ssh printed lately (its own complaints and the remote shell's), for the error when it stops.
    private var recentErrors: String {
        errorLock.lock()
        defer { errorLock.unlock() }
        return String(decoding: errorTail, as: UTF8.self)
    }

    /// Starts ssh and waits until the shell there is ready, up to `timeout` seconds. Blocks.
    func connect(timeout: TimeInterval = 45) throws {
        let (executable, arguments) = SSH.launcher(target)
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = arguments
        process.environment = AppEnvironment.toolEnvironment(waitingUpTo: 0)
        let input = Pipe(), output = Pipe(), errors = Pipe()
        process.standardInput = input
        process.standardOutput = output
        process.standardError = errors
        // A write after ssh ended must fail, not end DiffCode.
        _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        errors.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            guard !data.isEmpty else {
                handle.readabilityHandler = nil
                return
            }
            guard let self else { return }
            self.errorLock.lock()
            self.errorTail.append(data)
            if self.errorTail.count > 8192 { self.errorTail = self.errorTail.suffix(4096) }
            self.errorLock.unlock()
        }
        do {
            try process.run()
        } catch {
            throw SSHError(kind: .network, target: target, detail: error.localizedDescription)
        }
        writer = input.fileHandleForWriting
        reader = output.fileHandleForReading
        isAlive = true
        let ready = DispatchSemaphore(value: 0)
        let process = self.process
        DispatchQueue.global(qos: .utility).async {
            // A login that never finishes (a prompt nobody sees, a shell profile that hangs) is given up.
            if ready.wait(timeout: .now() + timeout) == .timedOut, process.isRunning { process.terminate() }
        }
        defer { ready.signal() }
        do {
            try send(SSH.prelude)
            while try readLine() != "@@DC-READY" {}
        } catch {
            close()
            process.waitUntilExit()
            // Its last words come a moment after the pipe closes.
            Thread.sleep(forTimeInterval: 0.05)
            let said = recentErrors.trimmingCharacters(in: .whitespacesAndNewlines)
            if process.terminationReason == .uncaughtSignal {
                throw SSHError(kind: .network, target: target, detail: L("The login did not finish.", "登录没有完成。") + " " + said)
            }
            // ssh's own failures (no connection, a refused login, an unknown host) end it with 255; any other status
            // is the shell's there.
            guard process.terminationStatus == 255 else {
                throw SSHError(kind: .remote, target: target, detail: said.isEmpty ? L("The shell there did not start.", "那里的 shell 没有启动。") : said)
            }
            throw SSHError.classify(said.isEmpty ? L("The connection closed.", "连接已断开。") : said, target: target)
        }
    }

    /// Sends one request and reads its reply. Blocks.
    func execute(_ request: String) throws -> SSHReply {
        do {
            try send(request)
            var line = try readLine()
            while !line.hasPrefix("@@DC ") { line = try readLine() }
            let fields = line.split(separator: " ")
            guard fields.count == 4, let status = Int32(fields[1]), let outCount = Int(fields[2]), let errCount = Int(fields[3]) else {
                throw SSHError(kind: .remote, target: target, detail: L("Unexpected reply: \(line)", "无法理解的回复：\(line)"))
            }
            let output = try read(count: outCount)
            let error = try read(count: errCount)
            return SSHReply(status: status, output: output, error: error)
        } catch let error as SSHError {
            close()
            throw error
        } catch {
            close()
            let said = recentErrors
            throw SSHError.classify(said.isEmpty ? L("The connection closed.", "连接已断开。") : said, target: target)
        }
    }

    func close() {
        guard isAlive else { return }
        isAlive = false
        try? writer?.close()
        if process.isRunning { process.terminate() }
    }

    private func send(_ text: String) throws {
        guard let writer else { throw CocoaError(.fileWriteUnknown) }
        try writer.write(contentsOf: Data(text.utf8))
    }

    /// Reads more of the shell's output, whatever has come (FileHandle's reads wait for a full buffer); throws at its end.
    private func fill() throws {
        guard let reader else { throw CocoaError(.fileReadUnknown) }
        var buffer = [UInt8](repeating: 0, count: 1 << 16)
        while true {
            let count = buffer.withUnsafeMutableBytes { Darwin.read(reader.fileDescriptor, $0.baseAddress, $0.count) }
            if count > 0 {
                pending.append(contentsOf: buffer[0..<count])
                return
            }
            if count < 0 && errno == EINTR { continue }
            throw CocoaError(.fileReadUnknown)
        }
    }

    private func readLine() throws -> String {
        while true {
            if let newline = pending.firstIndex(of: 0x0A) {
                let line = pending[pending.startIndex..<newline]
                pending.removeSubrange(pending.startIndex...newline)
                return String(decoding: line, as: UTF8.self)
            }
            try fill()
        }
    }

    private func read(count: Int) throws -> Data {
        while pending.count < count { try fill() }
        let data = Data(pending.prefix(count))
        pending.removeFirst(count)
        return data
    }
}

/// The connections to one computer: started when needed, at most `SSH.maxSessions`, one at a time.
final class SSHConnection: @unchecked Sendable {
    let target: SSHTarget
    private let lock = NSLock()
    private var idle: [SSHSession] = []
    /// Connections open or being opened.
    private var count = 0
    private var connecting = false
    private var waiters: [CheckedContinuation<Void, Never>] = []
    /// The last time a connection could not be made, and why: commands fail at once with it for a while, so a
    /// refresh every few seconds does not knock on the server's door again and again.
    private var failure: (error: SSHError, at: Date)?

    private static let registryLock = NSLock()
    nonisolated(unsafe) private static var registry: [SSHTarget: SSHConnection] = [:]

    private init(target: SSHTarget) {
        self.target = target
    }

    static func shared(_ target: SSHTarget) -> SSHConnection {
        registryLock.lock()
        defer { registryLock.unlock() }
        if let existing = registry[target] { return existing }
        let connection = SSHConnection(target: target)
        registry[target] = connection
        return connection
    }

    static func dropAll() {
        registryLock.lock()
        let all = Array(registry.values)
        registryLock.unlock()
        all.forEach { $0.dropIdle() }
    }

    func forgetFailure() {
        lock.withLock { failure = nil }
    }

    private func dropIdle() {
        let sessions = lock.withLock {
            let sessions = idle
            idle = []
            count -= sessions.count
            return sessions
        }
        sessions.forEach { $0.close() }
    }

    /// How long a failure stands before the next command tries again by itself. A refused login waits for the person.
    private static func pause(after error: SSHError) -> TimeInterval? {
        switch error.kind {
        case .authentication, .hostKey: return nil
        case .network, .remote: return 20
        }
    }

    func run(_ request: String) async throws -> SSHReply {
        let session = try await acquire()
        let reply: Result<SSHReply, Error> = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: Result { try session.execute(request) })
            }
        }
        release(session)
        return try reply.get()
    }

    private enum Next {
        case use(SSHSession)
        case connect
        case wait
        case fail(SSHError)
    }

    private func nextStep() -> Next {
        lock.withLock {
            if let session = idle.popLast() { return .use(session) }
            if let failure, Self.pause(after: failure.error).map({ Date().timeIntervalSince(failure.at) < $0 }) ?? true {
                return .fail(failure.error)
            }
            guard count < SSH.maxSessions && !connecting else { return .wait }
            count += 1
            connecting = true
            return .connect
        }
    }

    /// Waits for a connection to be freed or made, unless that happened since the last look.
    private func park(_ continuation: CheckedContinuation<Void, Never>) {
        let parked = lock.withLock {
            guard idle.isEmpty && (connecting || count >= SSH.maxSessions) else { return false }
            waiters.append(continuation)
            return true
        }
        if !parked { continuation.resume() }
    }

    /// Records how making a connection went and wakes everyone waiting for one.
    private func connected(_ result: Result<Void, Error>) {
        let woken = lock.withLock {
            connecting = false
            switch result {
            case .success:
                failure = nil
            case .failure(let error):
                count -= 1
                failure = (error as? SSHError ?? SSHError(kind: .network, target: target, detail: error.localizedDescription), Date())
            }
            let woken = waiters
            waiters = []
            return woken
        }
        woken.forEach { $0.resume() }
    }

    private func acquire() async throws -> SSHSession {
        while true {
            switch nextStep() {
            case .use(let session):
                if session.isAlive { return session }
                lock.withLock { count -= 1 }
            case .fail(let error):
                throw error
            case .wait:
                await withCheckedContinuation { park($0) }
            case .connect:
                let session = SSHSession(target: target)
                let result: Result<Void, Error> = await withCheckedContinuation { continuation in
                    DispatchQueue.global(qos: .userInitiated).async {
                        continuation.resume(returning: Result { try session.connect() })
                    }
                }
                connected(result)
                try result.get()
                return session
            }
        }
    }

    private func release(_ session: SSHSession) {
        let woken = lock.withLock {
            if session.isAlive {
                idle.append(session)
            } else {
                count -= 1
            }
            return waiters.isEmpty ? nil : waiters.removeFirst()
        }
        woken?.resume()
    }
}
