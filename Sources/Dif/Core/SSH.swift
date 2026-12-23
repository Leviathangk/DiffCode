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
/// folder, as scp takes them), or `ssh://me@server:2222/srv/app` (the only way to give a port). On a Windows computer
/// (#70) a folder is named by its drive: `me@pc:D:/code/app`.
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
            // `ssh://server/~/app` names a folder in the home folder, `ssh://pc/D:/code` one on a Windows drive.
            if pathPart.hasPrefix("/~") { pathPart.removeFirst() }
            if SSH.isDrivePath(String(pathPart.dropFirst())) { pathPart.removeFirst() }
        } else {
            // `[user@]host:path`: neither the user nor the computer has a colon in its name (the path may hold `@`).
            guard let colon = line.firstIndex(of: ":") else { return nil }
            hostPart = String(line[..<colon])
            pathPart = String(line[line.index(after: colon)...])
        }
        guard let target = SSHTarget(parsing: hostPart), !pathPart.contains("\0") else { return nil }
        if SSH.isDrivePath(pathPart) {
            // `D:\code\app` as `D:/code/app`, the way git there writes it, and the drive in capitals (Windows does not
            // tell them apart; a URL's path reads back a drive only in capitals).
            var drive = pathPart.uppercased().prefix(1) + pathPart.dropFirst().replacingOccurrences(of: "\\", with: "/")
            while drive.count > 3, drive.hasSuffix("/") { drive.removeLast() }
            self.init(target: target, path: String(drive), fromHome: false)
            return
        }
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
    /// A repository on another computer: `ssh://me@server:2222/srv/app`. A Windows folder (`D:/code/app`) is given a
    /// slash after the computer's name, `ssh://pc/D:/code/app`, which `remotePath` takes off again.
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

    /// The path as the computer it is on writes it: `/srv/app`, or `D:/code/app` for a folder on a Windows computer.
    /// What the commands there are given.
    var remotePath: String { isSSH ? SSH.unslashed(path) : path }

    /// "/srv/app" for a folder on this Mac, "me@server:/srv/app" for one on another computer: what a person reads.
    var displayPath: String {
        guard let target = sshTarget else { return path }
        return target.port == nil ? "\(target.destination):\(remotePath)" : "ssh://\(target.label)\(path)"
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
    /// How a connection starts, running `command` there (the shell, see `SSHShell`). Tests put a local shell in the
    /// place of ssh: everything after the start is the same.
    nonisolated(unsafe) static var launcher: @Sendable (SSHTarget, String) -> (executable: String, arguments: [String]) = { target, command in
        ("/usr/bin/ssh", arguments(for: target) + [command])
    }

    /// ssh's arguments for `target`, up to the command to run there: no terminal, no questions asked, and a connection
    /// that is given up when the computer stops answering.
    static func arguments(for target: SSHTarget) -> [String] {
        configArguments + ["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3"]
            + target.arguments
    }

    /// Whether a path git printed there is absolute: `/srv/app` on a Unix computer, `D:/code/app` (or `D:\code\app`)
    /// on a Windows one (#70).
    static func isAbsolutePath(_ path: String) -> Bool {
        path.hasPrefix("/") || isDrivePath(path)
    }

    /// `D:/code`, `d:\code`: a path on a Windows drive.
    static func isDrivePath(_ path: String) -> Bool {
        let bytes = Array(path.utf8.prefix(3))
        guard bytes.count == 3, let letter = Unicode.Scalar(bytes[0]) as Unicode.Scalar?, letter.properties.isAlphabetic, letter.isASCII else {
            return false
        }
        return bytes[1] == UInt8(ascii: ":") && (bytes[2] == UInt8(ascii: "/") || bytes[2] == UInt8(ascii: "\\"))
    }

    /// `/D:/code/app`, as a URL keeps a Windows folder, back to `D:/code/app`. Only a capital: git writes drives so, and
    /// a Unix folder named `a:` (`/a:/b`) is a folder, not a drive.
    static func unslashed(_ path: String) -> String {
        let bytes = Array(path.utf8.prefix(4))
        guard bytes.count == 4, bytes[0] == UInt8(ascii: "/"), (UInt8(ascii: "A")...UInt8(ascii: "Z")).contains(bytes[1]),
              bytes[2] == UInt8(ascii: ":"), bytes[3] == UInt8(ascii: "/") || bytes[3] == UInt8(ascii: "\\") else { return path }
        return String(path.dropFirst())
    }

    /// Opens each piece of input sent there. On a Windows computer the Git Bash that reads the conversation loses the
    /// first two characters of the first line of each piece it is handed (#70), so that line is a comment; a Unix
    /// shell runs the comment and loses nothing.
    static let pad = "# padding: the first two characters of this line are lost on the way in\n"

    /// Asked of a computer that refused `exec /bin/sh` (#70): whether it runs Windows, and where its Git Bash is.
    ///
    /// Asked only after that failure, so a Unix computer never sees it: no second connection, nothing left behind.
    /// The wording of the failure is no help (`cmd.exe` translates its complaints); what is asked instead is
    /// something only `cmd.exe` answers: `%OS%` is expanded there alone, so `PROBE_%OS%` comes back as
    /// `PROBE_Windows_NT`. The same line prints where the Git Bash is: the usual installs, then the one worked out from
    /// where `git` is on the PATH (a Git on another drive), whose `…\cmd\git.exe` sits two folders below the same
    /// install's `bin\bash.exe`. Each `if` is in its own brackets: joined with `&`, an `if` that is false swallows what
    /// follows it. Nothing is redirected: `2>nul` would leave a file called `nul` in a Unix home folder.
    static let askWindows = "echo PROBE_%OS%"
        + " & (if exist \"%ProgramFiles%\\Git\\bin\\bash.exe\" echo BASH=%ProgramFiles%\\Git\\bin\\bash.exe)"
        + " & (if exist \"%LOCALAPPDATA%\\Programs\\Git\\bin\\bash.exe\" echo BASH=%LOCALAPPDATA%\\Programs\\Git\\bin\\bash.exe)"
        + " & for /f \"delims=\" %G in ('where git') do @if exist \"%~dpG..\\bin\\bash.exe\" echo BASH=%~dpG..\\bin\\bash.exe"

    /// What a computer answered to `askWindows`: nil when it is not a Windows one whose sshd runs `cmd.exe`; otherwise
    /// the first Git Bash found there ("" when there is none).
    static func gitBash(inAnswer said: String) -> String? {
        guard said.contains("PROBE_Windows_NT") else { return nil }
        let found = said.split(whereSeparator: \.isNewline).compactMap { line -> String? in
            guard line.hasPrefix("BASH=") else { return nil }
            let path = line.dropFirst("BASH=".count).trimmingCharacters(in: .whitespaces)
            return path.isEmpty ? nil : withoutDotDot(path)
        }
        return found.first ?? ""
    }

    /// `D:\Git\cmd\..\bin\bash.exe` as `D:\Git\bin\bash.exe`: the shortest form of the path handed to `cmd.exe`.
    static func withoutDotDot(_ path: String) -> String {
        var parts: [Substring] = []
        for part in path.split(omittingEmptySubsequences: false, whereSeparator: { $0 == "\\" || $0 == "/" }) {
            if part == ".." { _ = parts.popLast() } else if !part.isEmpty || parts.isEmpty { parts.append(part) }
        }
        return parts.joined(separator: "\\")
    }

    /// The command that starts the Git Bash at `path` for `cmd.exe`, reading the conversation from standard input.
    static func windowsShell(_ path: String) -> String {
        "\"\(path)\" -s"
    }

    /// Where Git for Windows puts its Git Bash, unless told otherwise.
    private static let usualGitBash = "C:\\Program Files\\Git\\bin\\bash.exe"

    /// What ssh is told to run for a terminal in a folder there: the login shell of that computer, in that folder.
    ///
    /// On a computer that runs Windows (#168) that is its Git Bash, which everything else there goes through too. An
    /// earlier connection says so, and where it is; before the first one (a terminal put back at launch) the folder's
    /// drive says so, and the Git Bash is looked for in the usual place. Without one there, it is the command prompt.
    ///
    /// The line for `cmd.exe` has to survive a terminal. Windows starts a command in one through `conhost.exe`, which
    /// takes the line apart into words as a C program would, and puts it together again: quotes stay only around a word
    /// that has a space in it, and then around all of it. So every word here has its quotes around the whole, or none at
    /// all, and a bracket is a word of its own. No `%ProgramFiles%` either: it has no space, what it stands for has.
    static func terminalCommand(in path: String, on target: SSHTarget) -> String {
        let bash: String
        switch SSHShell.known(target) {
        case .windows(let found): bash = cmdWord(found)
        case nil where isDrivePath(path): bash = cmdWord(usualGitBash)
        default: return "cd -- \(quote(path)) 2>/dev/null; exec \"${SHELL:-/bin/sh}\" -l"
        }
        // A login bash of MSYS2's goes home unless told to stay in the folder it starts in; Git for Windows' stays.
        return "set CHERE_INVOKING=1& cd /d \(cmdWord(path)) & if exist \(bash) ( \(bash) --login -i ) else cmd"
    }

    /// A Windows path as one word for `cmd.exe`, as `terminalCommand` needs it: in quotes when it has a space, else with
    /// a `^` before each character that means something there.
    private static func cmdWord(_ path: String) -> String {
        let path = path.replacingOccurrences(of: "/", with: "\\")
        if path.contains(" ") { return "\"\(path)\"" }
        return path.reduce(into: "") { word, c in
            if "&()^".contains(c) { word.append("^") }
            word.append(c)
        }
    }

    /// The repositories in a plain folder there, `maxDepth` levels down, as `Git.nestedRepositories` finds them on
    /// this Mac: one `find` there rather than a round trip per folder, skipping folders whose name starts with `.`.
    static func nestedRepositories(in folder: URL, maxDepth: Int = 3) async -> [URL] {
        guard let target = folder.sshTarget else { return [] }
        let script = "cd -- \(quote(folder.remotePath)) || exit 1\nfind . -maxdepth \(maxDepth + 1) -name .git -prune -print 2>/dev/null"
        guard let reply = try? await run(script, on: target), reply.status == 0 else { return [] }
        return repositories(found: String(decoding: reply.output, as: UTF8.self), in: folder)
    }

    /// The repositories `find` printed in `folder` (`./business/.git` names `business`).
    static func repositories(found said: String, in folder: URL) -> [URL] {
        guard let target = folder.sshTarget else { return [] }
        let base = folder.remotePath.hasSuffix("/") ? String(folder.remotePath.dropLast()) : folder.remotePath
        let found = said.split(whereSeparator: \.isNewline).compactMap { line -> URL? in
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            guard trimmed.hasSuffix("/.git") else { return nil }
            var name = String(trimmed.dropLast("/.git".count))
            if name.hasPrefix("./") { name.removeFirst(2) }
            guard !name.isEmpty, name != ".", !name.split(separator: "/").contains(where: { $0.hasPrefix(".") }) else { return nil }
            return URL.ssh(target, path: base + "/" + name)
        }
        return Array(found.sorted { $0.projectKey < $1.projectKey }.prefix(Git.discoveryLimit))
    }

    /// What `Git.repositories(inside:)` does on this Mac, asked of the shell there (#125): the folders git does not track,
    /// looked in two levels down, the ignored ones that are repositories themselves, and the submodules checked out.
    /// One command answers for the whole work tree, since a round trip for each folder would add up.
    ///
    /// It prints `+` before a repository of its own and `-` before a linked work tree, whose `.git` file points into its
    /// repository's `worktrees`: one is not listed, and neither is what is inside it.
    private static let lookInside = #"""
        say() {
          if [ -f "$1/.git" ]; then
            g=
            IFS= read -r g <"$1/.git"
            case $g in *[/\\]worktrees[/\\]*) printf '%s\n' "-$1"; return;; esac
          elif [ ! -d "$1/.git" ]; then
            return
          fi
          printf '%s\n' "+$1"
        }
        list() { git ls-files -z --others --exclude-standard --directory --no-empty-directory "$@" 2>/dev/null | tr '\000' '\n'; }
        look() { [ $# -eq 0 ] || find "$@" -maxdepth 3 -name .git -prune -print 2>/dev/null; }
        list | {
          set --
          while IFS= read -r f; do
            case $f in
              .*|*/.*) ;;
              */) set -- "$@" "./${f%/}"; if [ $# -ge 50 ]; then look "$@"; set --; fi;;
            esac
          done
          look "$@"
        } | while IFS= read -r f; do
          f=${f#./}; f=${f%/.git}
          case $f in .*|*/.*) ;; *) say "$f";; esac
        done
        list --ignored | while IFS= read -r f; do
          case $f in .*|*/.*) ;; */) say "${f%/}";; esac
        done
        [ ! -f .gitmodules ] || git config -z --file .gitmodules --get-regexp '^submodule\..*\.path$' | tr '\n\000' '\t\n' | while IFS= read -r f; do
          f=${f#*"$(printf '\t')"}; say "${f%/}"
        done
        exit 0
        """#

    /// The independent repositories in the work tree of a repository there, as `Git.repositories(inside:)` finds them
    /// on this Mac.
    static func repositories(inside repository: URL) async -> [URL] {
        guard let target = repository.sshTarget else { return [] }
        let script = "cd -- \(quote(repository.remotePath)) || exit 1\n" + lookInside
        guard let reply = try? await run(script, on: target), reply.status == 0 else { return [] }
        // Without those inside another it found: they are that one's.
        let lines = String(decoding: reply.output, as: UTF8.self).split(separator: "\n")
        let folders = Set(lines.map { $0.dropFirst() })
        let base = repository.remotePath.hasSuffix("/") ? String(repository.remotePath.dropLast()) : repository.remotePath
        var found: Set<Substring> = []
        for line in lines where line.first == "+" && line.count > 1 {
            let folder = line.dropFirst()
            let isInside = folder.indices.contains { folder[$0] == "/" && folders.contains(folder[..<$0]) }
            if !isInside { found.insert(folder) }
        }
        return found.sorted { $0.localizedStandardCompare($1) == .orderedAscending }.map { URL.ssh(target, path: base + "/" + $0) }
    }

    /// The folder of the work tree at `folder` as git there names it, and what `git worktree list --porcelain` says of
    /// its repository (#166). A work tree whose folder is gone is marked `prunable` here: git before 2.31 does not say
    /// so, and the disk cannot be looked at from this Mac. Nil when it could not be asked.
    static func worktrees(in folder: URL) async -> (root: String, list: String)? {
        guard let target = folder.sshTarget else { return nil }
        let script = "cd -- \(quote(folder.remotePath)) || exit 1\n" + #"""
            git rev-parse --show-toplevel || exit 1
            git worktree list --porcelain | while IFS= read -r l; do
              printf '%s\n' "$l"
              case $l in "worktree "*) [ -e "${l#worktree }/.git" ] || echo prunable;; esac
            done
            exit 0
            """#
        guard let reply = try? await run(script, on: target), reply.status == 0 else { return nil }
        let said = String(decoding: reply.output, as: UTF8.self)
        guard let end = said.firstIndex(of: "\n") else { return nil }
        let root = String(said[..<end])
        return isAbsolutePath(root) ? (root, String(said[said.index(after: end)...])) : nil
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
    /// Mac with #25; given up after a few seconds), and the helpers the commands below use. Not on a Windows computer's
    /// Git Bash (`$OSTYPE` msys or cygwin): it starts with Windows' own PATH, and asking its login shell ran
    /// `~/.bashrc` for every connection, with whatever programs that starts (#97).
    static let prelude = """
    unset CDPATH
    export LC_ALL=C GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 GIT_PAGER=cat
    __dc_d=$(mktemp -d "${TMPDIR:-/tmp}/diffcode.XXXXXX" 2>/dev/null || mktemp -d) || exit 97
    trap 'rm -rf "$__dc_d"' EXIT
    trap 'exit 1' HUP INT TERM PIPE
    case ${OSTYPE-} in
      msys*|cygwin*) __dc_v=$(uname -r);;
      *) ( "${SHELL:-/bin/sh}" -ilc 'printenv PATH' </dev/null >"$__dc_d/p" 2>/dev/null & __dc_k=$!; ( sleep 6; kill $__dc_k ) >/dev/null 2>&1 & wait $__dc_k ) >/dev/null 2>&1
         __dc_p=$(tail -n 1 "$__dc_d/p" 2>/dev/null)
         case $__dc_p in */*) PATH=$__dc_p; export PATH;; esac;;
    esac
    if [ "$(printf eA== | base64 -d 2>/dev/null)" = x ]; then __dc_b='base64 -d'; else __dc_b='base64 -D'; fi
    if stat -c %Y / >/dev/null 2>&1; then __dc_m='stat -c %Y'; else __dc_m='stat -f %m'; fi
    __dc_end() { __dc_s=$?; printf '\\n@@DC %s %s %s\\n' "$__dc_s" "$(wc -c <"$__dc_d/o" | tr -d ' ')" "$(wc -c <"$__dc_d/e" | tr -d ' ')"; cat "$__dc_d/o" "$__dc_d/e"; }
    printf '\\n@@DC-READY %s\\n' "${__dc_v-}"

    """

    /// Whether Git Bash, with this version of the runtime it is built on (what `uname -r` says there:
    /// `3.5.4-395fda67.x86_64`, nothing on Unix), waits for its next command badly. Before 3.6, so in Git for Windows
    /// before 2.50, a shell that has waited a few seconds on the pipe `sshd` gives it uses up a processor core and never
    /// sees what is sent to it (PR #122; tried there with 2.46.2 to 2.49.0, which all do it, and 2.50.0 to 2.56.1, which
    /// do not).
    static func waitsBadly(runtime: String) -> Bool {
        let parts = runtime.split(whereSeparator: { $0 == "." || $0 == "-" }).prefix(2).map { Int($0) }
        guard parts.count == 2, let major = parts[0], let minor = parts[1] else { return false }
        return (major, minor) < (3, 6)
    }

    /// How long a connection to such a shell may go unused before it is closed. The commands of a refresh follow each
    /// other faster than this, so they still share a connection.
    static let closeAfter: TimeInterval = 0.5

    /// One request: `command` (a shell command line) with `input` on its standard input, both outputs kept apart.
    static func request(_ command: String, input: Data?) -> String {
        // `pad` opens every request, before its input: what a Windows computer loses is a comment.
        var text = pad
        var source = "/dev/null"
        if let input {
            text += "$__dc_b >\"$__dc_d/i\" <<'@@DC-INPUT'\n"
            text += input.base64EncodedString(options: [.lineLength76Characters, .endLineWithLineFeed])
            text += "\n@@DC-INPUT\n"
            source = "\"$__dc_d/i\""
        }
        // A subshell: several commands end in `exit`, which ends only it.
        text += "( \(command)\n) <\(source) >\"$__dc_d/o\" 2>\"$__dc_d/e\"; __dc_end\n"
        return text
    }

    /// Runs `command` on the computer, in the shell of one of its connections.
    static func run(_ command: String, on target: SSHTarget, input: Data? = nil) async throws -> SSHReply {
        if !SSHOrder.isWriting { await SSHOrder.settled(target) }
        return try await SSHConnection.shared(target).run(request(command, input: input))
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

    /// Runs `command` there with no shell of ours (through `launcher`, as a connection starts), and returns what it
    /// printed; nil when ssh could not be started. Blocks, up to a minute.
    static func ask(_ command: String, on target: SSHTarget) -> String? {
        let (executable, arguments) = launcher(target, command)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = arguments
        process.environment = AppEnvironment.toolEnvironment(waitingUpTo: 0)
        let output = Pipe()
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        let giveUp = DispatchWorkItem { if process.isRunning { process.terminate() } }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 60, execute: giveUp)
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        giveUp.cancel()
        return String(decoding: data, as: UTF8.self)
    }

    /// Forgets that a computer could not be reached, so the next command tries again now (the person asked).
    static func retry(_ target: SSHTarget) {
        SSHConnection.shared(target).forgetFailure()
    }
}

/// How a computer starts the shell the conversation goes through (#70).
enum SSHShell: Hashable, Sendable {
    /// `exec /bin/sh`: every Unix computer, and what is tried first everywhere.
    case posix
    /// Windows: where its Git Bash is (see `SSH.windowsShell`).
    case windows(String)

    var command: String {
        switch self {
        case .posix: return "exec /bin/sh"
        case .windows(let bash): return SSH.windowsShell(bash)
        }
    }

    private static let lock = NSLock()
    nonisolated(unsafe) private static var found: [SSHTarget: SSHShell] = [:]

    /// The shell an earlier connection found; a computer not tried yet is taken for a Unix one, as almost all are.
    static func of(_ target: SSHTarget) -> SSHShell { known(target) ?? .posix }

    /// What an earlier connection found; nil before the first one.
    static func known(_ target: SSHTarget) -> SSHShell? { lock.withLock { found[target] } }

    static func remember(_ shell: SSHShell, for target: SSHTarget) { lock.withLock { found[target] = shell } }
}

/// One `ssh` process and the shell it runs there. Used by one command at a time.
final class SSHSession: @unchecked Sendable {
    let target: SSHTarget
    let shell: SSHShell
    private let process = Process()
    private var writer: FileHandle?
    private var reader: FileHandle?
    private var pending = Data()
    private let errorLock = NSLock()
    private var errorTail = Data()
    private(set) var isAlive = false
    /// The shell there must not be left waiting for long (`SSH.waitsBadly`).
    private(set) var waitsBadly = false
    private var lastUsed = Date()

    /// Worth using for the next command.
    var isFresh: Bool { isAlive && !(waitsBadly && isUnused) }

    /// No command used it for `SSH.closeAfter`: a little early, for the timer and the clock to agree; a clock set back
    /// counts as unused.
    var isUnused: Bool { !(0..<SSH.closeAfter * 0.9).contains(Date().timeIntervalSince(lastUsed)) }

    init(target: SSHTarget, shell: SSHShell = .posix) {
        self.target = target
        self.shell = shell
    }

    /// A connection to `target`, ready: with the shell an earlier connection found, or `exec /bin/sh` first. When
    /// that fails as a computer without `/bin/sh` fails, it is asked whether it runs Windows (#70), and its Git Bash
    /// is started instead; Unix computers pay nothing for this. "No Git Bash" is not remembered, so Git installed
    /// there afterwards is found at the next try. Blocks.
    static func open(_ target: SSHTarget) throws -> SSHSession {
        let shell = SSHShell.of(target)
        let first = SSHSession(target: target, shell: shell)
        do {
            try first.connect()
            // Known from now on, for a terminal there: also a Windows computer whose sshd starts a bash by itself.
            SSHShell.remember(shell, for: target)
            return first
        } catch let error as SSHError where error.kind == .remote && shell == .posix {
            guard let said = SSH.ask(SSH.askWindows, on: target), let bash = SSH.gitBash(inAnswer: said) else { throw error }
            guard !bash.isEmpty else {
                throw SSHError(kind: .remote, target: target,
                               detail: L("This computer runs Windows, but no Git Bash was found there. Install Git for Windows first.",
                                         "这台电脑是 Windows，但没有找到 Git Bash，请先安装 Git for Windows。"))
            }
            let windows = SSHShell.windows(bash)
            let second = SSHSession(target: target, shell: windows)
            try second.connect()
            SSHShell.remember(windows, for: target)
            return second
        }
    }

    /// What ssh printed lately (its own complaints and the remote shell's), for the error when it stops.
    private var recentErrors: String {
        errorLock.lock()
        defer { errorLock.unlock() }
        return String(decoding: errorTail, as: UTF8.self)
    }

    /// Starts ssh and waits until the shell there is ready, up to `timeout` seconds. Blocks.
    func connect(timeout: TimeInterval = 45) throws {
        let (executable, arguments) = SSH.launcher(target, shell.command)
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
            try send(SSH.pad + SSH.prelude)
            let ready = "@@DC-READY"
            var line = try readLine()
            while !line.hasPrefix(ready) { line = try readLine() }
            waitsBadly = SSH.waitsBadly(runtime: line.dropFirst(ready.count).trimmingCharacters(in: .whitespaces))
        } catch {
            // ssh ends by itself once the shell there has, with that shell's status: give it a moment to, rather than
            // end it at once, which would make every such end ssh's own 255 (a computer without `/bin/sh`, #70, would
            // then read as one that cannot be reached).
            try? writer?.close()
            writer = nil
            let deadline = Date().addingTimeInterval(3)
            while process.isRunning, Date() < deadline { Thread.sleep(forTimeInterval: 0.02) }
            close(patience: 0)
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
        defer { lastUsed = Date() }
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

    /// Ends the connection: the shell there is told to end and takes its folder away, and ssh ends with it. ssh is ended
    /// from here only after `patience` seconds, as on a network that is gone: at once, it could end the shell before the
    /// folder is gone.
    func close(patience: TimeInterval = 3) {
        guard isAlive else { return }
        isAlive = false
        try? send(SSH.pad + "exit\n")
        try? writer?.close()
        let process = self.process
        guard patience > 0 else {
            if process.isRunning { process.terminate() }
            return
        }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + patience) {
            if process.isRunning { process.terminate() }
        }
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

/// Writes to the files of another computer, in the order they were asked for (#13). A request asked after a write
/// waits for it, whichever connection either goes through: typing is saved without holding up the window, and still a
/// commit, a checkout or a read asked next sees what was written.
enum SSHOrder {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var last: [SSHTarget: Task<Void, Never>] = [:]

    /// Set while a write runs: its own requests go ahead.
    @TaskLocal static var isWriting = false

    /// Asks for a write now: `body` runs once the writes asked before it on `target` are done, and whatever is asked
    /// after this call returns waits for it. Synchronous, so that nothing asked next can slip ahead.
    static func enqueue<T: Sendable>(on target: SSHTarget, _ body: @escaping @Sendable () async -> T) -> Task<T, Never> {
        lock.withLock {
            let previous = last[target]
            let task = Task<T, Never> {
                await previous?.value
                return await $isWriting.withValue(true) { await body() }
            }
            last[target] = Task { _ = await task.value }
            return task
        }
    }

    /// Waits for the writes asked so far on `target`.
    static func settled(_ target: SSHTarget) async {
        let pending = lock.withLock { last[target] }
        await pending?.value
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

    /// Connections open or being opened, for the tests.
    var openCount: Int { lock.withLock { count } }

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
                if session.isFresh { return session }
                session.close()
                lock.withLock { count -= 1 }
            case .fail(let error):
                throw error
            case .wait:
                await withCheckedContinuation { park($0) }
            case .connect:
                let target = self.target
                let result: Result<SSHSession, Error> = await withCheckedContinuation { continuation in
                    DispatchQueue.global(qos: .userInitiated).async {
                        continuation.resume(returning: Result { try SSHSession.open(target) })
                    }
                }
                connected(result.map { _ in () })
                return try result.get()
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
        if session.isAlive, session.waitsBadly {
            DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + SSH.closeAfter) { [weak self] in self?.closeUnused() }
        }
    }

    /// Closes the connections to a shell that waits badly which no command used for `SSH.closeAfter`.
    private func closeUnused() {
        let closing = lock.withLock {
            let closing = idle.filter { $0.waitsBadly && $0.isUnused }
            idle.removeAll { session in closing.contains { $0 === session } }
            count -= closing.count
            return closing
        }
        closing.forEach { $0.close() }
    }
}
