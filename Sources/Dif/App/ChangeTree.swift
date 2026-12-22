import Foundation

/// One visible row of a change list: a repository or group header, a directory, or a file.
struct ChangeRow: Identifiable, Equatable {
    enum Kind: Equatable {
        /// A repository of a group, with its changes under it (#32).
        case repository(title: String, branch: String?, count: Int)
        case group(title: String, count: Int)
        case directory(name: String, count: Int)
        case file(FileChange)
    }

    var id: String
    var depth: Int
    var kind: Kind
    var isExpanded = true

    var file: FileChange? {
        if case .file(let change) = kind { return change }
        return nil
    }

    static func fileID(_ path: String) -> String { "f:" + path }

    /// A file's row: in the staging-area mode a file can be both staged and not (#35), a row in each list, so the
    /// staged one is told apart by a mark no path starts with.
    static func fileID(_ change: FileChange) -> String {
        change.stage == .staged ? "f:" + stagedMark + change.path : "f:" + change.path
    }

    private static let stagedMark = "\u{1}"

    static func isStaged(fileID id: String) -> Bool { id.hasPrefix("f:" + stagedMark) }

    /// The path of a file row's id.
    static func path(ofFileID id: String) -> String {
        let rest = id.dropFirst(2)
        return String(rest.hasPrefix(stagedMark) ? rest.dropFirst(stagedMark.count) : rest)
    }
}

/// Builds the flattened, collapsible tree shown in the Changes and commit-files lists.
enum ChangeTree {
    private final class Node {
        var children: [String: Node] = [:]
        var files: [FileChange] = []
        var total = 0
    }

    /// - Parameters:
    ///   - splitUnversioned: show untracked files under their own "Unversioned Files" header, as IntelliJ does.
    static func rows(changes: [FileChange], flat: Bool, collapsed: Set<String>, filter: String,
                     splitUnversioned: Bool) -> [ChangeRow] {
        let needle = filter.trimmingCharacters(in: .whitespaces).lowercased()
        let visible = needle.isEmpty ? changes : changes.filter { $0.path.lowercased().contains(needle) }

        guard splitUnversioned else {
            return build(visible, group: "c", depth: 0, flat: flat, collapsed: collapsed)
        }
        // The staging-area mode (#35) lists what is staged first, then what is not.
        let staging = changes.contains { $0.stage != nil }
        let groups: [(String, String)] = staging
            ? [("staged", L("Staged", "已暂存")), ("changes", L("Unstaged", "未暂存")), ("unversioned", L("Unversioned Files", "未跟踪文件"))]
            : [("changes", L("Changes", "变更")), ("unversioned", L("Unversioned Files", "未跟踪文件"))]
        return grouped(visible, groups, flat: flat, collapsed: collapsed, by: group(of:))
    }

    /// The rows of two folders compared (#146): what differs, then what only one of them has.
    static func sideRows(changes: [FileChange], flat: Bool, collapsed: Set<String>, filter: String) -> [ChangeRow] {
        let needle = filter.trimmingCharacters(in: .whitespaces).lowercased()
        let visible = needle.isEmpty ? changes : changes.filter { $0.path.lowercased().contains(needle) }
        let groups = [("differ", L("Different", "内容不同")), ("left", L("Only on the Left", "只在左侧")), ("right", L("Only on the Right", "只在右侧"))]
        return grouped(visible, groups, flat: flat, collapsed: collapsed) { $0.kind == .deleted ? "left" : $0.kind == .added ? "right" : "differ" }
    }

    private static func grouped(_ visible: [FileChange], _ groups: [(String, String)], flat: Bool, collapsed: Set<String>,
                                by group: (FileChange) -> String) -> [ChangeRow] {
        var rows: [ChangeRow] = []
        for (key, title) in groups {
            let list = visible.filter { group($0) == key }
            guard !list.isEmpty else { continue }
            let id = "g:" + key
            let expanded = !collapsed.contains(id)
            rows.append(ChangeRow(id: id, depth: 0, kind: .group(title: title, count: list.count), isExpanded: expanded))
            if expanded {
                rows += build(list, group: key, depth: 1, flat: flat, collapsed: collapsed)
            }
        }
        return rows
    }

    private static func build(_ changes: [FileChange], group: String, depth: Int, flat: Bool, collapsed: Set<String>) -> [ChangeRow] {
        if flat {
            return changes
                .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
                .map { ChangeRow(id: ChangeRow.fileID($0), depth: depth, kind: .file($0)) }
        }
        let root = Node()
        for change in changes {
            var node = root
            node.total += 1
            let parts = change.path.split(separator: "/")
            for part in parts.dropLast() {
                let key = String(part)
                let child = node.children[key] ?? Node()
                node.children[key] = child
                child.total += 1
                node = child
            }
            node.files.append(change)
        }
        var rows: [ChangeRow] = []
        emit(root, path: "", group: group, depth: depth, collapsed: collapsed, into: &rows)
        return rows
    }

    private static func emit(_ node: Node, path: String, group: String, depth: Int, collapsed: Set<String>, into rows: inout [ChangeRow]) {
        let names = node.children.keys.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
        for name in names {
            guard var child = node.children[name] else { continue }
            // Compact chains of single-child directories into one row ("app/src/main").
            var label = name
            var childPath = path.isEmpty ? name : path + "/" + name
            while child.files.isEmpty, child.children.count == 1, let (onlyName, only) = child.children.first {
                label += "/" + onlyName
                childPath += "/" + onlyName
                child = only
            }
            let id = "d:\(group):\(childPath)"
            let expanded = !collapsed.contains(id)
            rows.append(ChangeRow(id: id, depth: depth, kind: .directory(name: label, count: child.total), isExpanded: expanded))
            if expanded {
                emit(child, path: childPath, group: group, depth: depth + 1, collapsed: collapsed, into: &rows)
            }
        }
        for file in node.files.sorted(by: { $0.name.localizedStandardCompare($1.name) == .orderedAscending }) {
            rows.append(ChangeRow(id: ChangeRow.fileID(file), depth: depth, kind: .file(file)))
        }
    }

    /// Files in display order, ignoring collapsed state.
    static func orderedFiles(changes: [FileChange], flat: Bool, filter: String, splitUnversioned: Bool) -> [FileChange] {
        rows(changes: changes, flat: flat, collapsed: [], filter: filter, splitUnversioned: splitUnversioned).compactMap(\.file)
    }

    /// Which group of the list a change is under: "staged" (#35), "unversioned" or "changes".
    static func group(of change: FileChange) -> String {
        if change.stage == .staged { return "staged" }
        return change.kind == .untracked ? "unversioned" : "changes"
    }

    /// The files a set of rows stands for: file rows themselves, and everything under folder and group rows.
    /// Returned in the order of `changes`, each file once.
    static func files(for ids: Set<String>, in changes: [FileChange]) -> [FileChange] {
        let rows = RowSet(ids)
        return changes.filter(rows.holds)
    }

    /// A set of rows, to ask of each file whether it is one of them or under one.
    struct RowSet {
        private var staged = Set<String>(), others = Set<String>()
        private var groups = Set<String>()
        private var folders: [(group: String, prefix: String)] = []

        init(_ ids: Set<String>) {
            for id in ids {
                if id.hasPrefix("f:") {
                    let path = ChangeRow.path(ofFileID: id)
                    if ChangeRow.isStaged(fileID: id) { staged.insert(path) } else { others.insert(path) }
                } else if id.hasPrefix("g:") {
                    groups.insert(String(id.dropFirst(2)))
                } else if let (group, folder) = ChangeTree.directory(ofID: id) {
                    folders.append((group, folder + "/"))
                }
            }
        }

        func holds(_ change: FileChange) -> Bool {
            if (change.stage == .staged ? staged : others).contains(change.path) { return true }
            // "c" is the single, unsplit group of a commit's file list.
            let group = group(of: change)
            if groups.contains(group) { return true }
            return folders.contains { ($0.group == group || $0.group == "c") && change.path.hasPrefix($0.prefix) }
        }
    }

    /// "d:<group>:<dir>" → (group, dir).
    static func directory(ofID id: String) -> (group: String, folder: String)? {
        let parts = id.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count == 3, parts[0] == "d" else { return nil }
        return (String(parts[1]), String(parts[2]))
    }

    /// Collapsed-row ids that hide `path`, so it can be revealed.
    static func ancestors(of path: String, in collapsed: Set<String>) -> [String] {
        collapsed.filter { id in
            if id.hasPrefix("g:") { return true }
            return directory(ofID: id).map { path.hasPrefix($0.folder + "/") } ?? false
        }
    }
}
