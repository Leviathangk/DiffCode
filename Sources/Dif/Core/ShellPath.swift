import Foundation

/// The PATH the user's own shell sets up, read once from their login shell (#25). Opened from the Dock or Finder,
/// the app starts with launchd's bare `/usr/bin:/bin:/usr/sbin:/sbin`, where git hooks find none of the tools that
/// Homebrew, nvm, Volta and the like put on the shell's PATH (`node`, for a hook that runs a JavaScript linter).
enum ShellPath {
    /// Bracket the value in the shell's output: startup files may print greetings before it.
    static let begin = "__DIFFCODE_PATH_BEGIN__"
    static let end = "__DIFFCODE_PATH_END__"

    private enum State {
        case idle
        case reading
        case done(String?)
    }

    private static let condition = NSCondition()
    nonisolated(unsafe) private static var state = State.idle

    /// Starts reading in the background, once; later calls do nothing. Not in the sandbox, where the shell would
    /// find none of the user's tools anyway.
    static func readInBackground(shell: String = Shell.path, environment: [String: String] = AppEnvironment.childEnvironment) {
        guard !Sandbox.isActive else { return }
        condition.lock()
        guard case .idle = state else {
            condition.unlock()
            return
        }
        state = .reading
        condition.unlock()
        DispatchQueue.global(qos: .utility).async {
            let path = read(shell: shell, environment: environment)
            condition.lock()
            state = .done(path)
            condition.broadcast()
            condition.unlock()
        }
    }

    /// The login shell's PATH once it has been read. While it is still being read, waits up to `timeout` for it.
    /// Nil when it was never read, could not be read, or has not arrived in time.
    static func value(waitingUpTo timeout: TimeInterval = 0) -> String? {
        condition.lock()
        defer { condition.unlock() }
        let deadline = Date(timeIntervalSinceNow: timeout)
        while case .reading = state, condition.wait(until: deadline) {}
        if case .done(let path) = state { return path }
        return nil
    }

    /// Sets what `value` returns, as if the login shell had been read; nil forgets it. For tests.
    static func set(_ path: String?) {
        condition.lock()
        state = path.map { .done($0) } ?? .idle
        condition.broadcast()
        condition.unlock()
    }

    /// Starts `shell` the way a terminal does, as an interactive login shell, and returns the PATH it ends up with.
    /// Nil when it cannot start, prints no PATH, or takes longer than `timeout` (it is then stopped).
    static func read(shell: String, environment: [String: String], timeout: TimeInterval = 5) -> String? {
        let fm = FileManager.default
        // The output goes to a file rather than a pipe: a program a startup file leaves running in the background
        // would hold a pipe open, and reading it would never end.
        let file = fm.temporaryDirectory.appendingPathComponent("diffcode-shell-path-\(UUID().uuidString)")
        guard fm.createFile(atPath: file.path, contents: nil), let output = try? FileHandle(forWritingTo: file) else { return nil }
        defer {
            try? output.close()
            try? fm.removeItem(at: file)
        }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: shell)
        // `printenv` rather than `echo $PATH`: fish keeps PATH as a list, which it joins with colons only for programs.
        process.arguments = ["-l", "-i", "-c", "echo \(begin); /usr/bin/printenv PATH; echo \(end)"]
        var env = environment
        // Lets a startup file skip slow work that is of no use here, like VS Code's VSCODE_RESOLVING_ENVIRONMENT.
        env["DIFFCODE_RESOLVING_ENVIRONMENT"] = "1"
        process.environment = env
        // A startup file that asks something (an update prompt) reads end of file instead of waiting for an answer.
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        let exited = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in exited.signal() }
        do { try process.run() } catch { return nil }
        if exited.wait(timeout: .now() + timeout) == .timedOut {
            // An interactive shell ignores SIGTERM.
            kill(process.processIdentifier, SIGKILL)
            _ = exited.wait(timeout: .now() + 1)
        }
        guard let data = try? Data(contentsOf: file) else { return nil }
        return parse(String(decoding: data, as: UTF8.self))
    }

    /// The PATH between the last pair of markers in `output`, if it is there in full.
    static func parse(_ output: String) -> String? {
        guard let start = output.range(of: begin, options: .backwards),
              let stop = output.range(of: end, range: start.upperBound..<output.endIndex) else { return nil }
        let path = output[start.upperBound..<stop.lowerBound].trimmingCharacters(in: .whitespacesAndNewlines)
        return path.isEmpty ? nil : path
    }

    /// The folders of all `paths` in order, each once, empty entries dropped.
    static func merge(_ paths: String...) -> String {
        var seen = Set<Substring>()
        var folders: [Substring] = []
        for path in paths {
            for folder in path.split(separator: ":") where seen.insert(folder).inserted {
                folders.append(folder)
            }
        }
        return folders.joined(separator: ":")
    }
}
