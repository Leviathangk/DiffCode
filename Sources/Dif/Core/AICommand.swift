import Foundation

/// An AI tool the user runs on their own machine (#35): `claude -p`, `codex exec -`, `gemini`, `llm`… DiffCode keeps no
/// keys and talks to no service; it hands the command a prompt on standard input, in the repository, and reads what it
/// prints. The same command writes commit messages and, in a terminal, reviews commits.
enum AICommand {
    /// Tools people are likely to have, and the command line that runs each on a prompt read from standard input.
    static let known: [(program: String, command: String)] = [
        ("claude", "claude -p"), ("codex", "codex exec -"), ("gemini", "gemini"), ("llm", "llm"),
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

    /// Where a commit to review is written for the terminal to hand to the command, under the repository's git
    /// directory (as COMMIT_EDITMSG is).
    static let reviewFile = "DIFFCODE_REVIEW.md"

    /// The prompt for a commit message for `diff`. It follows the language and style of `recent` (the repository's last
    /// commit subjects); with none, it is written in the app's language.
    static func messagePrompt(diff: String, recent: [String], chinese: Bool) -> String {
        var lines = [
            "Write a git commit message for the changes below.",
            "Reply with the commit message only: no introduction, no explanation, no code fences.",
            "Start with a summary line of at most 72 characters. If the change needs more explanation, add a blank line and a short body.",
        ]
        let subjects = recent.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if subjects.isEmpty {
            lines.append("Write it in \(chinese ? "Chinese" : "English").")
        } else {
            lines.append("Write it in the language and style of the repository's recent commit messages:")
            lines += subjects.map { "- " + $0 }
        }
        return lines.joined(separator: "\n") + "\n\nThe changes:\n\n" + truncated(diff)
    }

    /// The prompt for a review of a commit, whose `git show --stat --patch` is `commit`.
    static func reviewPrompt(commit: String, chinese: Bool) -> String {
        """
        Review this commit of the repository in the current directory. Point out bugs, risky or unclear changes and \
        anything missing, such as tests, most important first. Be specific: name the file and the line. Reply in \
        \(chinese ? "Chinese" : "English").


        """ + truncated(commit)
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
        var text = output.replacingOccurrences(of: "\u{1B}\\[[0-9;?]*[A-Za-z]", with: "", options: .regularExpression)
            .replacingOccurrences(of: "\r\n", with: "\n")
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

    struct Failure: LocalizedError {
        let message: String
        /// What the command wrote to standard error, for the dialog.
        var output = ""
        var errorDescription: String? { message }
    }

    /// Runs `command` through `/bin/sh` in `directory`, with `input` on its standard input, and returns what it printed.
    /// The PATH is the user's login shell's, as for git hooks, so tools put there by Homebrew, nvm or npm are found.
    /// Cancelling the task stops it, and returns straight away.
    static func run(_ command: String, input: Data, in directory: URL) async throws -> String {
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
                        errors.data = stderr.fileHandleForReading.readDataToEndOfFile()
                        group.leave()
                    }
                    let output = stdout.fileHandleForReading.readDataToEndOfFile()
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

    /// The line `/bin/sh` runs: a single program takes the shell's place (`exec`), so that stopping it stops the tool
    /// itself rather than only the shell around it. A line with pipes, lists or substitutions runs as it is.
    static func shellLine(_ command: String) -> String {
        let trimmed = command.trimmingCharacters(in: .whitespacesAndNewlines)
        let operators = CharacterSet(charactersIn: "|;&<>()$`\n")
        return trimmed.unicodeScalars.contains(where: operators.contains) ? trimmed : "exec " + trimmed
    }

    /// What `/bin/sh` runs in a terminal for a review: `command` on the prompt in `file`, then the user's shell in its
    /// place, so the answer stays on screen with a prompt under it. ⌃C stops the command, not what comes after.
    static func reviewLine(_ command: String, file: String, shell: String = Shell.path) -> String {
        // A trap rather than ignoring the signal: a program inherits an ignored signal, but not a handler.
        // The braces give the whole line the input, a pipeline's first command included; the newline ends a comment.
        "trap : INT; {\n" + command.trimmingCharacters(in: .whitespacesAndNewlines) + "\n} < " + Shell.quote(file)
            + "; trap - INT; exec " + Shell.quote(shell) + " -l"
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
