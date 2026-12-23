import Foundation

/// An AI tool the user runs on their own machine (#35): `claude -p`, `codex exec -`, `dsh headless -`, `gemini`, `llm`… DiffCode
/// hands the command a prompt on standard input, in the repository, and reads what it prints; what the command talks to,
/// and with which key, is its own business. The same command writes commit messages and, in a terminal, reviews commits.
/// The other way to write them is a service's API (`AIEndpoint`, #123), which gets the same prompt.
enum AICommand {
    /// Tools people are likely to have, and the command line that runs each on a prompt read from standard input.
    static let known: [(program: String, command: String)] = [
        // dsh: DeepSeek's command line (#54); `headless -` answers the prompt on standard input and exits.
        ("claude", "claude -p"), ("codex", "codex exec -"), ("dsh", "dsh headless -"), ("gemini", "gemini"), ("llm", "llm"),
    ]

    /// The command lines of the `known` tools found in the folders of `path`, in the order they are listed.
    static func installed(searching path: String) -> [String] {
        let folders = path.split(separator: ":").map(String.init)
        return known.filter { tool in
            folders.contains { FileManager.default.isExecutableFile(atPath: ($0 as NSString).appendingPathComponent(tool.program)) }
        }.map(\.command)
    }

    /// The program a command line starts, for the menus: `claude -p` → "claude".
    static func name(of command: String) -> String {
        let first = command.split(whereSeparator: \.isWhitespace).first.map(String.init) ?? command
        return (first as NSString).lastPathComponent
    }

    /// The most of a diff a prompt carries; past it the diff is cut, on a line, with a note.
    static let diffLimit = 120_000

    /// Past this much diff, writing a commit message asks first whether to send it all or only this much (#54): the more
    /// a command reads, the longer it takes.
    static let askAbove = 30_000

    /// A size for people: whole kilobytes, rounded up, so that anything past `askAbove` reads as more than it.
    static func kilobytes(_ bytes: Int) -> String { "\((bytes + 999) / 1000) KB" }

    /// Where a commit to review is written for the terminal to hand to the command, under the repository's git
    /// directory (as COMMIT_EDITMSG is).
    static let reviewFile = "DIFFCODE_REVIEW.md"

    /// How a generated commit message is written (Settings → Commit message format, #123).
    enum MessageFormat: Equatable {
        /// In the language and style of the repository's recent commits.
        case recent
        /// Conventional Commits: `feat(login): remember the last account`.
        case conventional
        /// The user's own requirements, a few lines of text.
        case custom(String)
    }

    /// The prompt for a commit message for `diff`, written as `format` says. Its language is that of `recent` (the
    /// repository's last commit subjects) unless the user's requirements name one; with no commits yet, the app's. Past
    /// `limit` the diff is cut.
    static func messagePrompt(diff: String, recent: [String], chinese: Bool, limit: Int = diffLimit, format: MessageFormat = .recent) -> String {
        let subjects = recent.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        let language = chinese ? "Chinese" : "English"
        var lines = [
            "Write a git commit message for the changes below.",
            "Reply with the commit message only: no introduction, no explanation, no code fences.",
        ]
        switch format {
        case .recent:
            lines.append("Start with a summary line of at most 72 characters. If the change needs more explanation, add a blank line and a short body.")
            lines.append(subjects.isEmpty ? "Write it in \(language)."
                                          : "Write it in the language and style of the repository's recent commit messages:")
        case .conventional:
            lines += [
                "Follow the Conventional Commits specification. The first line is \"type: description\" or \"type(scope): description\", "
                    + "at most 72 characters, with type one of feat, fix, docs, style, refactor, perf, test, build, ci, chore, revert.",
                "Only for a change that breaks compatibility, put ! before the colon and explain it in a footer starting with \"BREAKING CHANGE: \".",
                "If the change needs more explanation, add a blank line and a short body.",
            ]
            lines.append(subjects.isEmpty ? "Write the description and the body in \(language)."
                                          : "Write the description and the body in the language of the repository's recent commit messages, "
                                              + "but in the format above even where they are not:")
        case .custom(let requirements):
            lines.append("These requirements come before everything after them:")
            lines.append(requirements.trimmingCharacters(in: .whitespacesAndNewlines))
            lines.append("")
            lines.append("Where they say nothing else, start with a summary line of at most 72 characters, and if the change needs more "
                + "explanation, add a blank line and a short body.")
            lines.append(subjects.isEmpty ? "Where they name no language, write it in \(language)."
                                          : "Where they say nothing else, write it in the language and style of the repository's recent commit messages:")
        }
        lines += subjects.map { "- " + $0 }
        return lines.joined(separator: "\n") + "\n\n" + withheldNote(diff) + "The changes:\n\n" + truncated(diff, limit: limit)
    }

    /// The prompt for a review of a commit, whose `git show --stat --patch` is `commit`.
    static func reviewPrompt(commit: String, chinese: Bool) -> String {
        """
        Review this commit of the repository in the current directory. Point out bugs, risky or unclear changes and \
        anything missing, such as tests, most important first. Be specific: name the file and the line. Reply in \
        \(chinese ? "Chinese" : "English").


        """ + withheldNote(commit) + truncated(commit)
    }

    /// What a prompt says of the gaps in a diff that `Withheld.fromDiff` took something out of; nothing without any.
    private static func withheldNote(_ diff: String) -> String {
        guard Withheld.isMarked(diff) else { return "" }
        return "DiffCode took keys, passwords and the contents of lock files out of the text below. \"left out\" in square brackets marks "
            + "such a place: it is not part of the change, so do not mention it.\n\n"
    }

    /// `text`, cut on a line once it is past `diffLimit`, saying how much was left out.
    static func truncated(_ text: String, limit: Int = diffLimit) -> String {
        let utf8 = text.utf8
        guard utf8.count > limit else { return text }
        var end = utf8.index(utf8.startIndex, offsetBy: limit)
        // Back to the end of a line, and never into the middle of a character.
        while end > utf8.startIndex, utf8[utf8.index(before: end)] != UInt8(ascii: "\n") { end = utf8.index(before: end) }
        if end == utf8.startIndex {
            // No line break before the limit: cut inside the line, at the start of a character.
            end = utf8.index(utf8.startIndex, offsetBy: limit)
            while end > utf8.startIndex, utf8[end] & 0xC0 == 0x80 { end = utf8.index(before: end) }
        }
        let kept = String(decoding: text.utf8[..<end], as: UTF8.self)
        let left = text.utf8[end...].split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false).count
        return kept + "\n[… \(left) more lines left out]\n"
    }

    /// What the command printed, as a commit message: without terminal colours, a code fence around it, or a
    /// "Commit message:" heading; nil when nothing is left.
    static func message(from output: String) -> String? {
        var text = withoutEscapes(output).replacingOccurrences(of: "\r\n", with: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if text.hasPrefix("```") {
            var lines = text.components(separatedBy: "\n")
            lines.removeFirst()
            if lines.last?.trimmingCharacters(in: .whitespaces) == "```" { lines.removeLast() }
            text = lines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        for heading in ["Commit message:", "commit message:", "提交说明：", "提交信息："] where text.hasPrefix(heading) {
            text = String(text.dropFirst(heading.count)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return text.isEmpty ? nil : text
    }

    /// `text` without the sequences that colour a terminal or move about in it, one cut short at its end among them.
    private static func withoutEscapes(_ text: String) -> String {
        guard text.contains("\u{1B}") else { return text }
        return text.replacingOccurrences(of: "\u{1B}\\[[0-9;?]*([A-Za-z]|$)", with: "", options: .regularExpression)
    }

    /// What a command has printed last while it runs (#169), for the commit box: its newest line.
    final class Progress: @unchecked Sendable {
        private let lock = NSLock()
        private var newest: String?

        var line: String? { lock.withLock { newest } }

        fileprivate func show(_ line: String) { lock.withLock { newest = line } }
    }

    /// Finds the newest line in what a command prints, which comes in pieces.
    struct NewestLine {
        /// The most of a line that is looked at, and that is shown.
        static let looked = 4096, shown = 200
        /// The line that has not ended yet.
        private var open = Data()

        /// The newest line with something to read in it, now that `piece` has come; nil when that brought none. A
        /// carriage return ends a line too: progress is often written over itself.
        mutating func after(_ piece: Data) -> String? {
            let lines = (open + piece).split(omittingEmptySubsequences: false) { $0 == 0x0A || $0 == 0x0D }
            open = Data((lines.last ?? Data()).prefix(Self.looked))
            for line in lines.reversed() {
                if let text = Self.readable(line) { return text }
            }
            return nil
        }

        /// `line` as text, without colours and Markdown's marks around it; nil for a rule, a blank line or no text at all.
        private static func readable(_ line: Data) -> String? {
            var text = String(decoding: line.prefix(looked), as: UTF8.self)
            // Cut inside a character: the rest of it is still to come.
            while text.hasSuffix("\u{FFFD}") { text.removeLast() }
            text = String(String.UnicodeScalarView(withoutEscapes(text).unicodeScalars.map { $0 == "\t" ? " " : $0 }
                .filter { $0.properties.generalCategory != .control }))
            text = text.trimmingCharacters(in: CharacterSet(charactersIn: "*#").union(.whitespaces))
            guard !text.contains("\u{FFFD}"), text.contains(where: { $0.isLetter || $0.isNumber }) else { return nil }
            return String(text.prefix(shown))
        }
    }

    struct Failure: LocalizedError {
        let message: String
        /// What the command wrote to standard error, for the dialog.
        var output = ""
        var errorDescription: String? { message }
    }

    /// Runs `command` through `/bin/sh` in `directory`, with `input` on its standard input, and returns what it printed.
    /// The PATH is the user's login shell's, as for git hooks, so tools put there by Homebrew, nvm or npm are found.
    /// Cancelling the task stops it, and returns straight away. `progress` has its newest line meanwhile.
    static func run(_ command: String, input: Data, in directory: URL, progress: Progress = Progress()) async throws -> String {
        guard !Sandbox.isActive else {
            throw Failure(message: L("This edition of DiffCode cannot run commands of its own.", "这个版本的 DiffCode 不能运行命令。"))
        }
        let box = RunningProcess()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (cont: CheckedContinuation<String, Error>) in
                box.continuation = cont
                DispatchQueue.global(qos: .userInitiated).async {
                    let process = Process()
                    process.executableURL = URL(fileURLWithPath: "/bin/sh")
                    process.arguments = ["-c", shellLine(command)]
                    // A repository on another computer (#13) has no folder here: the command runs in the home folder,
                    // with everything it needs in the prompt.
                    process.currentDirectoryURL = directory.isSSH ? FileManager.default.homeDirectoryForCurrentUser : directory
                    var env = AppEnvironment.toolEnvironment(waitingUpTo: 5)
                    env["NO_COLOR"] = "1"
                    env["TERM"] = "dumb"
                    process.environment = env
                    let stdin = Pipe(), stdout = Pipe(), stderr = Pipe()
                    process.standardInput = stdin
                    process.standardOutput = stdout
                    process.standardError = stderr
                    do { try process.run() } catch {
                        box.finish(.failure(Failure(message: error.localizedDescription)))
                        return
                    }
                    box.attach(process)
                    let group = DispatchGroup()
                    // Written and read on threads of their own: a command that prints before it has read all of a
                    // long prompt must not wait on us, nor we on it.
                    group.enter()
                    DispatchQueue.global(qos: .utility).async {
                        let handle = stdin.fileHandleForWriting
                        try? handle.write(contentsOf: input)
                        try? handle.close()
                        group.leave()
                    }
                    let errors = Collected()
                    group.enter()
                    DispatchQueue.global(qos: .utility).async {
                        errors.data = readAll(stderr, telling: progress)
                        group.leave()
                    }
                    let output = readAll(stdout, telling: progress)
                    group.wait()
                    process.waitUntilExit()
                    let printed = String(decoding: output, as: UTF8.self)
                    let said = String(decoding: errors.data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                    let status = process.terminationStatus
                    guard status == 0 else {
                        let tool = name(of: command)
                        let message = status == 127 ? L("“\(tool)” was not found.", "找不到“\(tool)”。")
                                                    : L("“\(tool)” exited with status \(status).", "“\(tool)”退出，状态码 \(status)。")
                        box.finish(.failure(Failure(message: message, output: said.isEmpty ? printed : said)))
                        return
                    }
                    box.finish(.success(printed))
                }
            }
        } onCancel: {
            box.cancel()
        }
    }

    /// Everything a command prints to `pipe`, and as it comes, its newest line to `progress`.
    private static func readAll(_ pipe: Pipe, telling progress: Progress) -> Data {
        var all = Data(), newest = NewestLine()
        var buffer = [UInt8](repeating: 0, count: 65_536)
        return withExtendedLifetime(pipe) {
            let file = pipe.fileHandleForReading.fileDescriptor
            while true {
                let count = read(file, &buffer, buffer.count)
                if count < 0, errno == EINTR { continue }
                guard count > 0 else { return all }
                let piece = Data(buffer[..<count])
                all.append(piece)
                if let line = newest.after(piece) { progress.show(line) }
            }
        }
    }

    /// The line `/bin/sh` runs: a single program takes the shell's place (`exec`), so that stopping it stops the tool
    /// itself rather than only the shell around it. A line with pipes, lists or substitutions runs as it is.
    static func shellLine(_ command: String) -> String {
        let trimmed = command.trimmingCharacters(in: .whitespacesAndNewlines)
        let operators = CharacterSet(charactersIn: "|;&<>()$`\n")
        return trimmed.unicodeScalars.contains(where: operators.contains) ? trimmed : "exec " + trimmed
    }

    /// What `/bin/sh` runs in a terminal for a review: `command` on the prompt in `file`, then the user's shell in its
    /// place, so the answer stays on screen with a prompt under it. ⌃C stops the command, not what comes after.
    /// - Parameter then: the shell's words for `exec`: the login shell's, or the one chosen in Settings (#92).
    static func reviewLine(_ command: String, file: String, then: [String] = [Shell.path, "-l"]) -> String {
        // A trap rather than ignoring the signal: a program inherits an ignored signal, but not a handler.
        // The braces give the whole line the input, a pipeline's first command included; the newline ends a comment.
        "trap : INT; {\n" + command.trimmingCharacters(in: .whitespacesAndNewlines) + "\n} < " + Shell.quote(file)
            + "; trap - INT; exec " + then.map(Shell.quote).joined(separator: " ")
    }

    private final class Collected: @unchecked Sendable {
        var data = Data()
    }

    /// Lets a cancelled task stop the command it started, and hands back the outcome once.
    private final class RunningProcess: @unchecked Sendable {
        private let lock = NSLock()
        private var process: Process?
        private var isCancelled = false
        var continuation: CheckedContinuation<String, Error>?

        func attach(_ p: Process) {
            lock.lock(); process = p; let c = isCancelled; lock.unlock()
            if c, p.isRunning { p.terminate() }
        }

        /// Stops the command and gives up on it at once: something it started could keep its output open for a while.
        func cancel() {
            lock.lock(); isCancelled = true; let p = process; lock.unlock()
            if let p, p.isRunning { p.terminate() }
            finish(.failure(CancellationError()))
        }

        func finish(_ result: Result<String, Error>) {
            lock.lock(); let cont = continuation; continuation = nil; lock.unlock()
            cont?.resume(with: result)
        }
    }
}
