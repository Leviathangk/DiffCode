import Foundation

/// What `diffcode terminal` asks for: a new terminal tab in `directory`, with `command` run in its shell as if typed at
/// the prompt, named `title` when one is given. The command leaves the three fields, each ended by a NUL, in a request
/// file of its own; the link names only the file (`diffcode://terminal/<id>`), never the command.
struct TerminalRequest: Equatable {
    /// The folder the tab runs in: an absolute path that is a folder on this Mac.
    var directory: URL
    /// The command line, as typed: quotes, `$`, newlines and non-ASCII text are kept as they are.
    var command: String
    /// The tab's name; nil for the shell's own.
    var title: String?
    /// Close the tab once the command is over instead of leaving the user's shell in it (DC-TERM-CLOSE-1230).
    var closeOnExit: Bool = false
    /// Open the tab without bringing the window forward, changing the project or tab on screen, or taking the keyboard
    /// (DC-TERM-BG-1231).
    var background: Bool = false

    /// A command longer than this is refused: one line typed at a prompt, not a script.
    static let longestCommand = 64 * 1024
    /// The longest title a tab takes.
    static let longestTitle = 200

    /// Why a request is refused, said in words for the person who asked.
    enum Problem: Error, Equatable, CustomStringConvertible {
        case malformed
        case directoryNotFound(String)
        case noCommand
        case commandTooLong
        case invalidTitle

        var description: String {
            switch self {
            case .malformed: return "not a terminal request"
            case .directoryNotFound(let path): return "no such folder: \(path)"
            case .noCommand: return "the command is empty"
            case .commandTooLong: return "the command is too long"
            case .invalidTitle: return "the title must be one line of at most \(TerminalRequest.longestTitle) characters"
            }
        }
    }

    /// The fields as the command leaves them: folder, command, title, the three separated by NULs; a fourth field `1`
    /// asks for the tab to close once the command is over (DC-TERM-CLOSE-1230). A request of three fields is read as
    /// before, leaving the tab open. With `background` a fifth field `1` is added, after the close flag `0` or `1`
    /// (DC-TERM-BG-1231); without it the three or four fields are exactly as before.
    static func body(directory: String, command: String, title: String, closeOnExit: Bool = false, background: Bool = false) -> Data {
        let fields: [String]
        if background {
            fields = [directory, command, title, closeOnExit ? "1" : "0", "1"]
        } else {
            fields = [directory, command, title] + (closeOnExit ? ["1"] : [])
        }
        return Data(fields.joined(separator: "\0").utf8)
    }

    /// Reads the request in `data`: a folder that is there, a command that is not blank and not too long, and a title
    /// that is one line when given. `isDirectory` is asked of the folder, the file system by default.
    static func parse(_ data: Data, isDirectory: (String) -> Bool = TerminalRequest.isDirectory) -> Result<TerminalRequest, Problem> {
        guard let said = String(data: data, encoding: .utf8) else { return .failure(.malformed) }
        let fields = said.split(separator: "\0", omittingEmptySubsequences: false).map(String.init)
        guard (3...5).contains(fields.count) else { return .failure(.malformed) }
        var closeOnExit = false, background = false
        if fields.count >= 4 {
            switch fields[3] {
            case "0": closeOnExit = false
            case "1": closeOnExit = true
            default: return .failure(.malformed)
            }
        }
        if fields.count == 5 {
            switch fields[4] {
            case "0": background = false
            case "1": background = true
            default: return .failure(.malformed)
            }
        }
        let folder = fields[0], command = fields[1], title = fields[2]
        guard folder.hasPrefix("/") else { return .failure(.malformed) }
        guard isDirectory(folder) else { return .failure(.directoryNotFound(folder)) }
        guard command.contains(where: { !$0.isWhitespace }) else { return .failure(.noCommand) }
        guard command.utf8.count <= longestCommand else { return .failure(.commandTooLong) }
        let name = title.trimmingCharacters(in: .whitespaces)
        guard name.isEmpty || isValidTitle(name) else { return .failure(.invalidTitle) }
        return .success(TerminalRequest(directory: URL(fileURLWithPath: folder, isDirectory: true), command: command,
                                        title: name.isEmpty ? nil : name, closeOnExit: closeOnExit, background: background))
    }

    /// Whether a request opens in the background (DC-TERM-BG-1231): an explicit `--background` always does, and so does
    /// any request while the user's setting keeps new terminal tabs from taking the keyboard (`settingTakesFocus` off).
    static func opensInBackground(background: Bool, settingTakesFocus: Bool) -> Bool {
        background || !settingTakesFocus
    }

    /// One line, no control characters, not longer than a tab's name may be.
    static func isValidTitle(_ title: String) -> Bool {
        !title.isEmpty && title.count <= longestTitle
            && !title.contains(where: \.isNewline)
            && title.unicodeScalars.allSatisfy { $0.properties.generalCategory != .control }
    }

    static func isDirectory(_ path: String) -> Bool {
        var folder: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &folder) && folder.boolValue
    }

    /// Which project a folder belongs to: the deepest of their folders that holds it, or nil for a folder of none.
    static func owner<ID: Hashable>(of directory: URL, among projects: [(id: ID, folder: URL)]) -> ID? {
        let path = directory.standardizedFileURL.path
        var best: (id: ID, depth: Int)?
        for project in projects {
            let root = normalized(project.folder)
            guard holds(path, under: root), best == nil || root.count > best!.depth else { continue }
            best = (project.id, root.count)
        }
        return best?.id
    }

    /// Which project a folder of no project goes to (DC-TERM-TABFIX-1230): the deepest registered project holding it;
    /// else, when a folder of a group of projects (or a workspace folder) holds it, the project on screen when that one
    /// belongs to the group, else the group's last project; nil when nothing holds it.
    static func resolvedOwner<ID: Hashable>(of directory: URL, among projects: [(id: ID, folder: URL)],
                                            groups: [(folder: URL, members: [ID])] = [], current: ID? = nil) -> ID? {
        if let owner = owner(of: directory, among: projects) { return owner }
        let path = directory.standardizedFileURL.path
        var best: (members: [ID], depth: Int)?
        for group in groups where !group.members.isEmpty {
            let root = normalized(group.folder)
            guard holds(path, under: root), best == nil || root.count > best!.depth else { continue }
            best = (group.members, root.count)
        }
        guard let members = best?.members else { return nil }
        if let current, members.contains(current) { return current }
        return members.last
    }

    /// The folder's path with a trailing slash dropped (but for the root), as a plain string.
    private static func normalized(_ folder: URL) -> String {
        var root = folder.standardizedFileURL.path
        if root.count > 1, root.hasSuffix("/") { root.removeLast() }
        return root
    }

    /// Whether `path` is `root` or lies inside it.
    private static func holds(_ path: String, under root: String) -> Bool {
        path == root || (root == "/" ? path.hasPrefix("/") : path.hasPrefix(root + "/"))
    }
}
