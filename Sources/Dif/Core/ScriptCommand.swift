import Foundation

/// What a terminal runs for a project's script, or for a script file beside whose first line ▶ was clicked (#121): the
/// command, and then a shell in its place, so the tab stays usable.
enum ScriptCommand {
    /// Files that are scripts by their names. Any other file is one when its first line names a program (`#!`).
    static let extensions: Set<String> = ["sh", "bash", "zsh", "py"]

    /// Whether ▶ shows beside the first line of the file at `path`.
    static func isScript(path: String, firstLine: String) -> Bool { interpreter(path: path, firstLine: firstLine) != nil }

    /// The program a script's first line names, with its arguments: `#!/usr/bin/env -S python3 -u`. Nil without one
    /// (`#![allow(…)]` starts Rust code, not a script).
    static func shebang(_ line: String) -> [String]? {
        guard line.hasPrefix("#!") else { return nil }
        let words = line.dropFirst(2).split(whereSeparator: \.isWhitespace).map(String.init)
        return words.first?.hasPrefix("/") == true ? words : nil
    }

    /// What runs the script when it is not a program itself: what its extension calls for; for a `.sh` file the shell its
    /// first line names, if it names one; for a file with no such extension the program its first line names. Nil for a
    /// file that is no script.
    static func interpreter(path: String, firstLine: String) -> [String]? {
        let named = shebang(firstLine)
        switch (path as NSString).pathExtension.lowercased() {
        case "py": return ["python3"]
        case "zsh": return ["zsh"]
        case "bash": return ["bash"]
        case "sh":
            let shells: Set<String> = ["sh", "bash", "dash", "zsh", "ksh", "mksh", "ash", "fish"]
            guard let named, named.contains(where: { shells.contains(($0 as NSString).lastPathComponent) }) else { return ["bash"] }
            return named
        default: return named
        }
    }

    /// The file as a shell in the project's folder names it: `./scripts/build.sh`.
    static func fileWord(_ path: String) -> String { quote("./" + path) }

    /// What `sh` in the project's folder runs for the script at `path`: the file itself when it says what runs it and may
    /// be run, else its interpreter with it. Whether it may is asked where it runs: the same line does on this Mac and
    /// over SSH. Nil for a file that is no script.
    static func fileLine(path: String, firstLine: String) -> String? {
        guard let interpreter = interpreter(path: path, firstLine: firstLine) else { return nil }
        let file = fileWord(path)
        let through = interpreter.map(quote).joined(separator: " ") + " " + file
        return shebang(firstLine) == nil ? through : "if [ -x \(file) ]; then \(file); else \(through); fi"
    }

    /// The title a terminal is given once its script is over (#153): the way to know that works over SSH too, where the
    /// programs that run are out of sight from here.
    static let overTitle = "DiffCode: the script is over"

    /// `job`, then the shell `then` (its words) in its place. The job is a process group of its own (`set -m`), as a
    /// command typed at a prompt is: the tab is busy while it runs, and ⌃C stops it and not what comes after. ⌃Z does
    /// nothing meanwhile, as the shell that would bring a stopped job back isn't there yet; the terminal is then put as it
    /// was, whatever the job left it as, and told that the job is over.
    ///
    /// Without a shell to follow, the line ends with the job, however that went, and the tab closes (#226).
    static func line(_ job: String, then: String?) -> String {
        "t=$(stty -g 2>/dev/null); stty susp undef 2>/dev/null; set -m; trap : INT; " + job
            + "; trap - INT; set +m; stty \"$t\" 2>/dev/null; "
            + (then.map { "printf '\\033]2;\(overTitle)\\007'; exec " + $0 } ?? "exit 0")
    }

    // MARK: On this Mac

    /// Shells that take a command with `-c`. Another program chosen as the terminal's shell (tmux, say) runs nothing for
    /// us: `sh` reads the command then.
    private static let takingCommands: Set<String> = ["sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "ash", "csh", "tcsh", "nu", "pwsh"]

    /// `/bin/sh`'s line for a command as typed in the script's editor: read by the shell terminals here use (#92), so that
    /// what works at its prompt works here.
    static func localLine(command: String, shell: Shell.Launch, closes: Bool = false) -> String {
        let reader = takingCommands.contains(shell.name.lowercased()) ? shell.executable : "/bin/sh"
        return localLine(file: quote(reader) + " -c " + quote(command), shell: shell, closes: closes)
    }

    static func localLine(file: String, shell: Shell.Launch, closes: Bool = false) -> String {
        line(file, then: closes ? nil : shell.execWords.map(quote).joined(separator: " "))
    }

    /// `/bin/sh`'s line for what `diffcode terminal` was given (#226): one word is a command as typed; several are a program
    /// and its arguments, each handed over as it is, whatever is in it.
    static func localLine(words: [String], shell: Shell.Launch, closes: Bool) -> String {
        words.count == 1 ? localLine(command: words[0], shell: shell, closes: closes)
            : localLine(file: shown(words), shell: shell, closes: closes)
    }

    /// What `localLine(words:)` runs, as it would be typed.
    static func shown(_ words: [String]) -> String {
        words.count == 1 ? words[0] : words.map(quote).joined(separator: " ")
    }

    // MARK: Over SSH

    /// `/bin/sh`'s line for a command as typed, run in `directory` there by the login shell of that computer, as its
    /// terminal would be. When the folder is gone nothing runs: the shell says so and stays.
    static func remoteLine(command: String, target: SSHTarget, directory: String) -> String {
        remoteLine(job: "\"$s\" -l -c " + quote(command), target: target, directory: directory)
    }

    /// The login shell only sets up the PATH: the line is for `sh`, whatever that shell is.
    static func remoteLine(file: String, target: SSHTarget, directory: String) -> String {
        remoteLine(job: "\"$s\" -l -c " + quote("exec sh -c " + quote(file)), target: target, directory: directory)
    }

    private static func remoteLine(job: String, target: SSHTarget, directory: String) -> String {
        let there = "s=${SHELL:-/bin/sh}; cd -- \(quote(directory)) || exec \"$s\" -l; " + line(job, then: "\"$s\" -l")
        let words = ["/usr/bin/ssh"] + SSH.configArguments + ["-t"] + target.arguments + ["exec sh -c " + quote(there)]
        return "exec " + words.map(quote).joined(separator: " ")
    }

    /// One word for any shell that may read it. A quote inside is written between double quotes rather than after a
    /// backslash, which fish, the login shell of some computers, reads differently inside quotes.
    static func quote(_ text: String) -> String {
        let safe = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_./-+@:,%=")
        if !text.isEmpty, text.unicodeScalars.allSatisfy(safe.contains) { return text }
        return "'" + text.replacingOccurrences(of: "'", with: "'\"'\"'") + "'"
    }
}
