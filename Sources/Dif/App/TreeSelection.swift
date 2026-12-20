import AppKit

/// Several rows of the file tree picked at once (#124), and the two ways to copy a path.
extension FileTree {
    /// What a right-click on `row`, a drag of it or a key acts on: every picked row when it is one of several, in the
    /// order they are shown, else that row alone. A picked row that is not shown now (its folder was closed, the filter
    /// leaves it out) is not acted on.
    static func targets(_ row: TreeRow, picked: Set<String>, in rows: [TreeRow]) -> [TreeRow] {
        guard picked.count > 1, picked.contains(row.id) else { return [row] }
        let shown = rows.filter { picked.contains($0.id) }
        return shown.isEmpty ? [row] : shown
    }

    /// `rows` without those inside a folder that is also among them: moving or deleting the folder takes them along.
    static func outermost(_ rows: [TreeRow]) -> [TreeRow] {
        let folders = Set(rows.lazy.filter(\.isDirectory).map(\.path))
        return rows.filter { row in !ancestors(of: row.path).contains(where: folders.contains) }
    }
}

/// A file or folder of the tree going to another path in the same repository.
struct TreeMove: Equatable {
    var path: String
    var destination: String
    var isDirectory: Bool
}

extension AppStore {
    /// "Copy Path" and "Copy Relative Path", as VS Code has them, for files of the repository at `root`.
    func addCopyPathItems(to menu: NSMenu, paths: [String], in root: URL) {
        menu.addItem(ClosureMenuItem(L("Copy Path", "复制路径")) { [weak self] in self?.copyPaths(paths, in: root) })
        menu.addItem(ClosureMenuItem(L("Copy Relative Path", "复制相对路径")) { [weak self] in self?.copyPaths(paths) })
    }

    /// Copies paths, one on each line: the whole ones with `root` (`me@server:/srv/app/a.txt` for a file on another
    /// computer, as Copy Path on a project has it), else those from the repository's folder.
    func copyPaths(_ paths: [String], in root: URL? = nil, to pasteboard: NSPasteboard = .general) {
        guard !paths.isEmpty else { return }
        let texts = paths.map { path in root.map { $0.appendingPathComponent(path, isDirectory: false).displayPath } ?? path }
        pasteboard.clearContents()
        pasteboard.setString(texts.joined(separator: "\n"), forType: .string)
        showToast(texts.count == 1 ? L("Copied \(texts[0])", "已复制 \(texts[0])") : L("Copied \(texts.count) paths", "已复制 \(texts.count) 个路径"))
    }
}
