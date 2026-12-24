import Foundation

/// The projects as a tree: a repository inside another one listed sits under it, and so does a linked work tree
/// under its repository, wherever its folder is. Worked out from the paths and from what git says of work trees,
/// so the list stays a plain list of folders and nothing has to be kept in step.
enum ProjectTree {
    struct Row: Equatable {
        /// Where the project is in the list the rows were made from.
        var index: Int
        var depth: Int
        var hasChildren: Bool
        /// The project it sits under, if any (an index like `index`).
        var parent: Int?
    }

    /// For each path, the index of the nearest listed folder that contains it; a work tree's repository
    /// (`owners`, by index) comes before where its folder is.
    static func parents(_ paths: [String], owners: [Int?] = []) -> [Int?] {
        let indexByPath = Dictionary(zip(paths, paths.indices), uniquingKeysWith: { first, _ in first })
        return paths.indices.map { index in
            if index < owners.count, let owner = owners[index], owner != index { return owner }
            var prefix = paths[index][...]
            while let separator = prefix.lastIndex(of: "/") {
                prefix = prefix[..<separator]
                if let parent = indexByPath[String(prefix)] { return parent }
            }
            return nil
        }
    }

    /// The rows to show, top to bottom: each project followed by its work trees and then the repositories inside it.
    /// What is inside a collapsed project is left out. `order`: the indices in the order to list them at each level,
    /// instead of the list's own (#142).
    static func rows(paths: [String], owners: [Int?] = [], collapsed: Set<String> = [], order: [Int]? = nil) -> [Row] {
        rows(paths: paths, owners: owners, parents: parents(paths, owners: owners), collapsed: collapsed, order: order) { _ in true }
    }

    /// The rows of the projects `keep` leaves, each under the nearest of its parents, which must be kept too. A row has
    /// children when a kept project is inside it.
    private static func rows(paths: [String], owners: [Int?], parents: [Int?], collapsed: Set<String>, order: [Int]?,
                             keep: (Int) -> Bool) -> [Row] {
        var children: [Int?: [Int]] = [:]
        for index in order ?? Array(parents.indices) where keep(index) { children[parents[index], default: []].append(index) }
        // A repository's own work trees first, then the repositories inside it; each kind in the list's order.
        func isWorktree(_ index: Int) -> Bool { index < owners.count && owners[index] != nil }
        for (parent, inside) in children where parent != nil {
            children[parent] = inside.filter(isWorktree) + inside.filter { !isWorktree($0) }
        }
        var rows: [Row] = []
        func add(_ index: Int, depth: Int) {
            let inside = children[index] ?? []
            rows.append(Row(index: index, depth: depth, hasChildren: !inside.isEmpty, parent: parents[index]))
            guard !collapsed.contains(paths[index]) else { return }
            for child in inside { add(child, depth: depth + 1) }
        }
        for root in children[nil] ?? [] { add(root, depth: 0) }
        return rows
    }

    /// The rows a search leaves: the projects `matches` picks, each with the projects above it so that it shows in
    /// its place. What the list has folded is open meanwhile (#132): `collapsed` is what was folded during the search,
    /// and a row has an arrow when a project found, or one above a project found, is inside it.
    static func rows(paths: [String], owners: [Int?] = [], matching matches: (Int) -> Bool,
                     collapsed: Set<String> = [], order: [Int]? = nil) -> [Row] {
        let parents = parents(paths, owners: owners)
        var kept = Set<Int>()
        for index in paths.indices where matches(index) {
            kept.insert(index)
            kept.formUnion(ancestors(of: index, parents: parents))
        }
        return rows(paths: paths, owners: owners, parents: parents, collapsed: collapsed, order: order) { kept.contains($0) }
    }

    /// Where the words of `query` are in `name` (#132), to mark them: the first place of each, whatever the case and
    /// accents, joined where they overlap, in order.
    static func matchRanges(in name: String, query: String) -> [Range<String.Index>] {
        var ranges: [Range<String.Index>] = []
        for word in query.split(whereSeparator: \.isWhitespace) {
            if let range = name.range(of: word, options: [.caseInsensitive, .diacriticInsensitive, .widthInsensitive]) {
                ranges.append(range)
            }
        }
        ranges.sort { $0.lowerBound < $1.lowerBound }
        var joined: [Range<String.Index>] = []
        for range in ranges {
            if let last = joined.last, range.lowerBound <= last.upperBound {
                joined[joined.count - 1] = last.lowerBound..<max(last.upperBound, range.upperBound)
            } else {
                joined.append(range)
            }
        }
        return joined
    }

    /// Whether every word of `query` is in one of `names`, whatever the case and accents.
    static func matches(_ names: [String], query: String) -> Bool {
        query.split(whereSeparator: \.isWhitespace).allSatisfy { word in
            names.contains { $0.range(of: word, options: [.caseInsensitive, .diacriticInsensitive, .widthInsensitive]) != nil }
        }
    }

    // MARK: Groups

    /// What the key of a group of the user's own (#180) starts with. No folder's does.
    static let ownGroup = "own:"

    /// Whether a group is one of the user's own, by its key, and not a folder.
    static func isOwnGroup(_ key: String) -> Bool { key.hasPrefix(ownGroup) }

    /// The groups of the list: folders that are no repositories themselves (#32), which hold the projects inside them, and
    /// the user's own (#180), which hold those put in them.
    struct Groups {
        var keys: [String]
        /// Where the user put projects, by their paths: in a group (its key), or in none (empty) for one inside a group's
        /// folder. The others are where their folder is.
        var chosen: [String: String]

        init(_ keys: [String] = [], chosen: [String: String] = [:]) {
            self.keys = keys
            self.chosen = chosen
        }

        /// The group a project at the top level is in (an index in `keys`).
        func of(_ path: String) -> Int? {
            guard let group = chosen[path] else { return folder(of: path) }
            if group.isEmpty { return nil }
            // Put in a group that is gone: as if it never had been.
            return keys.firstIndex(of: group) ?? folder(of: path)
        }

        /// The nearest group's folder that holds the project, wherever the user put it.
        func folder(of path: String) -> Int? {
            var best: Int?
            for (index, folder) in keys.enumerated() where path.hasPrefix(folder + "/") {
                if best.map({ folder.count > keys[$0].count }) ?? true { best = index }
            }
            return best
        }

        /// As `of`, by the group's key.
        func key(of path: String) -> String? { of(path).map { keys[$0] } }
    }

    /// A line of the projects' list: a group, or a project.
    enum Line: Equatable {
        /// `index` in the groups' list; `members`, the projects at the top level inside it (indices), in order.
        case group(index: Int, members: [Int])
        case project(Row)
    }

    /// Projects that can move past one another, in their order in the saved list.
    static func siblingGroups(paths: [String], parents: [Int?], groups: Groups) -> [[Int]] {
        struct Level: Hashable {
            let parent: Int?
            let group: Int?
        }
        let siblings = Dictionary(grouping: paths.indices) { index in
            let parent = parents[index]
            return Level(parent: parent, group: parent == nil ? groups.of(paths[index]) : nil)
        }
        return Array(siblings.values)
    }

    /// The rows with the groups among them: each group where the first of its projects is, with all its projects
    /// (and what is under them) after it, one level in; nothing of a collapsed group. A group with no project in
    /// it is not shown, and nor is one inside a repository listed: its repositories sit under that one.
    static func lines(rows: [Row], paths: [String], groups: Groups, collapsed: Set<String> = []) -> [Line] {
        // Each top-level row with what follows it until the next one.
        var blocks: [[Row]] = []
        for row in rows {
            if row.depth == 0 || blocks.isEmpty { blocks.append([row]) } else { blocks[blocks.count - 1].append(row) }
        }
        let owner = blocks.map { $0[0].depth == 0 ? groups.of(paths[$0[0].index]) : nil }
        var lines: [Line] = []
        var shown = Set<Int>()
        for (position, block) in blocks.enumerated() {
            guard let index = owner[position] else {
                lines += block.map { .project($0) }
                continue
            }
            guard shown.insert(index).inserted else { continue }
            let members = blocks.indices.filter { owner[$0] == index }
            lines.append(.group(index: index, members: members.map { blocks[$0][0].index }))
            guard !collapsed.contains(groups.keys[index]) else { continue }
            for member in members {
                lines += blocks[member].map { row in
                    var row = row
                    row.depth += 1
                    return .project(row)
                }
            }
        }
        return lines
    }

    /// The keys of the lines that can fold (#132): the groups, and the projects with others under them.
    static func foldableKeys(_ lines: [Line], paths: [String], groups: [String]) -> Set<String> {
        Set(lines.compactMap { line in
            switch line {
            case .group(let index, _): return groups[index]
            case .project(let row): return row.hasChildren ? paths[row.index] : nil
            }
        })
    }

    /// The lines in two parts (#64): the blocks (a top-level project or a group, with all that is under it) that are
    /// not set aside, then those that are, each part in the list's order.
    static func sections(_ lines: [Line], setAside: (Line) -> Bool) -> (kept: [Line], aside: [Line]) {
        var kept: [Line] = [], aside: [Line] = []
        var intoAside = false
        for line in lines {
            if isTopLevel(line) { intoAside = setAside(line) }
            if intoAside { aside.append(line) } else { kept.append(line) }
        }
        return (kept, aside)
    }

    /// Whether a line starts a block: a group, or a project at the top level.
    static func isTopLevel(_ line: Line) -> Bool {
        switch line {
        case .group: return true
        case .project(let row): return row.depth == 0
        }
    }

    /// Everything under a project, however deep (indices), given each one's parent.
    static func descendants(of index: Int, parents: [Int?]) -> [Int] {
        parents.indices.filter { candidate in
            var at = parents[candidate], steps = 0
            while let up = at, steps <= parents.count {
                if up == index { return true }
                at = parents[up]
                steps += 1
            }
            return false
        }
    }

    /// The projects above one, nearest first.
    static func ancestors(of index: Int, parents: [Int?]) -> [Int] {
        var found: [Int] = []
        var at = parents[index]
        while let up = at, found.count <= parents.count {
            found.append(up)
            at = parents[up]
        }
        return found
    }
}
