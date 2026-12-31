import Foundation

/// What `diffcode terminal` asks for (#226): a new terminal tab in a folder, and what it runs. The command leaves it in a
/// request file; the link names only the file (`diffcode://terminal/<id>`), never what to run.
struct TerminalRequest: Equatable {
    /// The folder the tab runs in, on this Mac.
    var directory: URL
    /// The tab's name; nil for what runs in it.
    var title: String?
    /// Close the tab once the command is over, instead of leaving the user's shell in it.
    var closesTab = false
    /// Open the tab without bringing anything forward: the window, the project and the tab on screen stay, and so does
    /// the keyboard.
    var inBackground = false
    /// One word: a command as typed at the prompt. Several: a program and its arguments, as they are.
    var words: [String]

    /// The longest title a tab takes.
    static let longestTitle = 200

    /// The request the command left: the folder, the title, whether the tab closes (`1`) and whether it opens in the
    /// background, then the words, each ended by a NUL. Nil when that is not what it says, or the folder is not there.
    init?(_ data: Data) {
        guard let said = String(data: data, encoding: .utf8), said.hasSuffix("\0") else { return nil }
        let fields = said.dropLast().split(separator: "\0", omittingEmptySubsequences: false).map(String.init)
        guard fields.count >= 5, fields[2...3].allSatisfy({ ["0", "1"].contains($0) }) else { return nil }
        let folder = fields[0], words = Array(fields[4...])
        guard folder.hasPrefix("/"), Self.isDirectory(folder), !words[0].allSatisfy(\.isWhitespace) else { return nil }
        directory = URL(fileURLWithPath: folder, isDirectory: true)
        title = Self.title(fields[1])
        closesTab = fields[2] == "1"
        inBackground = fields[3] == "1"
        self.words = words
    }

    init(directory: URL, title: String? = nil, closesTab: Bool = false, inBackground: Bool = false, words: [String]) {
        (self.directory, self.title, self.closesTab, self.inBackground, self.words) = (directory, title, closesTab, inBackground, words)
    }

    /// A tab's name out of what was given: one line, nothing a terminal would act on, not longer than a tab may take.
    static func title(_ text: String) -> String? {
        let shown = text.unicodeScalars.map { $0.properties.generalCategory == .control ? " " : String($0) }.joined()
        let title = String(shown.trimmingCharacters(in: .whitespaces).prefix(longestTitle))
        return title.isEmpty ? nil : title
    }

    /// What the tab says it runs, at its top. A command may hold line ends.
    var banner: String {
        "$ " + ScriptCommand.shown(words).unicodeScalars.map { scalar in
            scalar == "\n" ? "\r\n" : scalar.properties.generalCategory == .control ? " " : String(scalar)
        }.joined()
    }

    static func isDirectory(_ path: String) -> Bool {
        var isDirectory: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory) && isDirectory.boolValue
    }

    /// The project whose tab it is: the innermost that holds the folder. For one in a group's folder but in none of its
    /// projects, the group's project on screen, else its first. Nil when no project and no group holds it.
    static func owner<ID: Hashable>(of directory: URL, among projects: [(id: ID, folder: URL)],
                                    groups: [(folder: URL, members: [ID])] = [], current: ID? = nil) -> ID? {
        // The command names the folder without links, which the list may have.
        let paths = [directory.standardizedFileURL.path, directory.resolvingSymlinksInPath().path]
        func innermost<Item>(_ items: [Item], folder: (Item) -> URL) -> Item? {
            items.compactMap { item -> (item: Item, depth: Int)? in
                let url = folder(item)
                let root = holds(url.standardizedFileURL.path, paths[0]) ?? holds(url.resolvingSymlinksInPath().path, paths[1])
                return root.map { (item, $0) }
            }.max { $0.depth < $1.depth }?.item
        }
        if let project = innermost(projects, folder: \.folder) { return project.id }
        guard let members = innermost(groups, folder: \.folder)?.members else { return nil }
        return current.flatMap { members.contains($0) ? $0 : nil } ?? members.first
    }

    /// How deep `root` is, when `path` is it or in it.
    private static func holds(_ root: String, _ path: String) -> Int? {
        path == root || path.hasPrefix(root == "/" ? root : root + "/") ? root.count : nil
    }
}
