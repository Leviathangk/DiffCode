import AppKit
import SwiftUI

/// The projects' list folded while searching, all at once, and typed into (#132).
extension AppStore {
    /// The search's text without the spaces around it; empty while there is none.
    var projectSearchQuery: String { projectSearch?.trimmingCharacters(in: .whitespaces) ?? "" }

    /// Whether the list shows what a search found, folded as the search folds it.
    var isSearchingProjects: Bool { !hasProjectTabs && !projectSearchQuery.isEmpty }

    /// Whether the row of `key` (a project's or a group's) is folded, in the list as it is: during a search, as the
    /// search has folded it.
    func isProjectCollapsed(_ key: String) -> Bool {
        isSearchingProjects ? searchCollapsed.contains(key) : collapsedProjects.contains(key)
    }

    /// Every row that can fold in the list as it is (a project with others under it, a group), folded or not: during
    /// a search, those of what it found.
    var foldableProjectKeys: Set<String> {
        let found = isSearchingProjects ? projectMatches(projectSearchQuery) : nil
        let lines = found.map { projectLines(matching: $0, collapsed: []) }
            ?? ProjectTree.lines(rows: ProjectTree.rows(paths: projects.map(\.key), owners: projectOwners),
                                 paths: projects.map(\.key), groups: projectGroups)
        return ProjectTree.foldableKeys(lines, paths: projects.map(\.key), groups: projectGroups)
    }

    /// Whether anything in the list can fold, searched for or not: then its header has Expand All and Collapse All.
    var hasFoldingProjects: Bool {
        projectLines.contains { line in
            if case .project(let row) = line { return row.hasChildren }
            return true
        }
    }

    /// Whether Expand All, or Collapse All, would change anything.
    var canExpandAllProjects: Bool {
        let folded = isSearchingProjects ? searchCollapsed : collapsedProjects
        return !foldableProjectKeys.isDisjoint(with: folded)
    }

    var canCollapseAllProjects: Bool {
        let folded = isSearchingProjects ? searchCollapsed : collapsedProjects
        return !foldableProjectKeys.isSubset(of: folded)
    }

    /// Opens every row of the list; during a search, every row of what it found.
    func expandAllProjects() {
        let keys = foldableProjectKeys
        if isSearchingProjects {
            searchCollapsed.subtract(keys)
            return
        }
        guard !collapsedProjects.isDisjoint(with: keys) else { return }
        collapsedProjects.subtract(keys)
        updateDormancy()
        persistProjects()
    }

    /// Folds every row of the list, the ones inside others too; during a search, those of what it found. A project
    /// that goes out of sight with it gives the selection to the one at the top of it, as folding one row does.
    func collapseAllProjects() {
        let keys = foldableProjectKeys
        if let current = currentProject, let index = projects.firstIndex(where: { $0.id == current.id }),
           let top = ProjectTree.ancestors(of: index, parents: projectParents).last, keys.contains(projects[top].key) {
            select(projects[top])
        }
        if isSearchingProjects {
            searchCollapsed.formUnion(keys)
            return
        }
        guard !keys.isSubset(of: collapsedProjects) else { return }
        collapsedProjects.formUnion(keys)
        updateDormancy()
        persistProjects()
    }

    /// Each project's repository, for a work tree git lists (indices).
    var projectOwners: [Int?] {
        projects.map { project in project.worktreeOf.flatMap { id in projects.firstIndex { $0.id == id } } }
    }

    // MARK: Typing in the list

    /// Gives the projects' list the keyboard.
    func focusProjects() {
        projectsFocusToken += 1
        KeyCatcher.pending = (projectsFocusToken, CACurrentMediaTime())
    }

    /// Search Projects… (#155): the search over the list, with the keyboard in it. One already open keeps what was typed.
    /// Where the projects are tabs or pictures, it is the list of all of them that is searched.
    func searchProjects() {
        if hasProjectTabs {
            allProjectsShown = true
            return
        }
        // The terminals over the whole window would hide it.
        terminals.leaveMaximized()
        if !sidebarVisible { withAnimation(.snappy(duration: 0.2)) { sidebarVisible = true } }
        projectSearchFromList = false
        if projectSearch == nil { projectSearch = "" }
        projectSearchFocusToken += 1
    }

    /// A key pressed while the projects' list has the keyboard: Up and Down move through the rows, Return takes the
    /// keyboard to the list of changes, and a character to type opens the search with it in (#132), through the
    /// field itself so that an input method composes it as it would there.
    func handleProjectsKey(_ event: NSEvent) -> Bool {
        switch event.keyCode {
        case 125, 126: // ↓ ↑
            guard event.modifierFlags.intersection([.command, .control, .option]).isEmpty else { return false }
            stepProjectRow(event.keyCode == 125 ? 1 : -1)
            return true
        case 36, 76: // ↩
            if listVisible { focusList() }
            return true
        case 53: // Esc: back to one row picked
            guard !projectPicks.keys.isEmpty else { return false }
            projectPicks.clear()
            return true
        default:
            guard Self.opensProjectSearch(event.charactersIgnoringModifiers ?? "", flags: event.modifierFlags) else { return false }
            projectSearchKey = event
            projectSearchFromList = true
            if projectSearch == nil { projectSearch = "" }
            projectSearchFocusToken += 1
            return true
        }
    }

    /// Whether a key typed in the list starts a search: a character one could type in a name, with no ⌘, ⌃ or ⌥
    /// (⇧ is fine, for capitals), and none of the keys that already mean something there.
    nonisolated static func opensProjectSearch(_ characters: String, flags: NSEvent.ModifierFlags) -> Bool {
        guard flags.intersection([.command, .control, .option, .function]).isEmpty, !characters.isEmpty else { return false }
        return characters.unicodeScalars.allSatisfy { scalar in
            !CharacterSet.whitespacesAndNewlines.contains(scalar) && !CharacterSet.controlCharacters.contains(scalar)
                && !(0xF700...0xF8FF).contains(scalar.value) // arrows, F-keys, Home, End: AppKit's private-use keys
        }
    }

    /// Up or Down in the list: the project above or below the selected one among those shown (groups are passed
    /// over: they have their own view, opened by a click).
    func stepProjectRow(_ delta: Int) {
        let lines = isSearchingProjects ? projectLines(matching: projectMatches(projectSearchQuery)) : visibleProjectLines
        let shown = lines.compactMap { line -> Project? in
            if case .project(let row) = line { return projects[row.index] }
            return nil
        }
        guard !shown.isEmpty else { return }
        let next: Int
        if let at = shown.firstIndex(where: { $0.id == selectedProjectID }), groupInView == nil {
            next = min(max(at + delta, 0), shown.count - 1)
        } else {
            next = delta > 0 ? 0 : shown.count - 1
        }
        guard shown[next].id != selectedProjectID || groupInView != nil else { return }
        select(shown[next])
    }
}
